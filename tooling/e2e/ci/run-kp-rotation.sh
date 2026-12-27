#!/usr/bin/env bash
#
# KPR lane orchestrator — "does a ROTATED KeyPackage still work for somebody
# else?", proven on the wire against a hermetic relay.
#
# # What this lane proves that nothing else does
#
# `decide_kp_maintenance` re-mints a KeyPackage once it passes 0.75 of its own
# MLS `Lifetime`. The host suite covers that thoroughly — 21 unit tests on the
# lifetime reader, `haven-core/tests/kp_rotation_e2e.rs`, and FFI tests in
# `haven/rust_builder/src/api.rs` — but every one of them observes the rotation
# from the PUBLISHER's side: what the decision returned, and what the publisher
# published.
#
# The property a user actually depends on is the other half. RFC 9420 makes the
# INVITER validate `not_before`/`not_after` at Add time, so a rotation that
# publishes successfully while producing material an inviter rejects would pass
# every existing test and still leave the account uninvitable. This lane
# therefore asserts, off a real relay:
#
#   * a SECOND party fetches the rotated package through the production
#     discovery cascade, adds its owner to a circle, and
#   * the added party DECRYPTS a message in the resulting group — because a
#     Welcome that is accepted but yields an unusable group is exactly the
#     failure a "did the Add succeed" check would miss.
#
# # How a 63-day threshold is made testable in minutes
#
# By moving the device wall clock BACKWARDS by 70 days before the first mint,
# then restoring true time. Every part of the production path then runs for
# real: the mint, the `Lifetime` OpenMLS stamps on it, the lifetime reader, the
# 0.75 arithmetic, `now`, the publish, and the relay.
#
# The alternatives were each ruled out against the tree:
#
#   * A FORWARD clock jump cannot work. `tooling/e2e/strfry.conf` sets
#     `rejectEventsNewerThanSeconds = 900` — the B8 lane leans on that as its
#     own oracle — so a device 70 days ahead cannot publish anything at all.
#   * A short-lifetime package cannot be minted. The 84-day span is fixed three
#     layers below Haven: `cgka-engine` builds through
#     `MlsKeyPackage::builder()` and never calls `.key_package_lifetime(...)`,
#     so OpenMLS's `Lifetime::default()` applies, and the engine additionally
#     REJECTS a package whose range exceeds that same maximum. Hand-building a
#     package would take the material Bob validates OUT of the real mint path,
#     which is the one thing this lane must not do.
#   * A test-only rotation-threshold override was rejected on this repo's own
#     precedent (`scripts/ci/check_no_exporter_label_override.sh`).
#
# The mechanism CANNOT make the lane pass without the production code rotating.
# The pre-fix `decide_kp_maintenance` had no time awareness at all: with every
# responder already serving the slot it returned `NoOp`, so the tick reports
# `alreadyHealthy`, no new event reaches the relay, and the peer's re-fetch
# returns the byte-identical package it already had. The lane requires BOTH a
# `rotatedExpiringMaterial` verdict (read from the decision) AND a superseding
# event with different material in the same `d` (read from the relay), which
# are independent observations of the same claim.
#
# # The oracle is deliberately doubled
#
# The comparisons live in the drive target, because that is the only place the
# fetched packages exist. But `flutter drive` CAN EXIT 0 ON A FAILED SUITE, and
# also exits 0 when NOTHING ran (drive-log-lib.sh, run 30753193231). So the
# shell independently requires each `[kpr]` checkpoint, PARSES the counts
# rather than grepping for them (`healed=0` contains the marker), and reads its
# own servo record to confirm the clock actually moved — `date` on Android
# exits 0 in several situations where it changed nothing, the same lesson
# `pm grant` taught this repo.
#
# # Two relays, and why
#
# R2 exists only for the heal phase. Adding a relay that does not yet serve
# the account's slot is, to `decide_kp_maintenance`, indistinguishable from a
# relay that dropped the event: either way a responder does not serve the slot,
# so the tick republishes — and what it republishes is the signed event the
# account froze when it minted the package. Reading both copies back is direct
# wire evidence that a heal puts the SAME event on the second relay (same id,
# so the same material, `created_at` and `not_before`): no relay hiccup can
# re-sign the package, restamp it or restart its Lifetime. The host suite
# proves that in-process; proving it across a real relay is stronger.
#
# # After the Add: a consumed package is replaced
#
# The Welcome the peer builds CONSUMES the rotated package. The tick that
# follows must put new material in the same `d` slot, so the next inviter is
# not handed a package somebody already used. The tick's action cannot show
# that on its own (a heal reports the same one), so the verdict is read off the
# relay by the peer, exactly as the rotation's is. The heal phase runs BEFORE
# the Add for this reason: afterwards the tick owes a replacement, not a heal.
#
# # A ONE-NETWORK guest, and why this lane needs one more than any other
#
# The AVD normally boots two networks: Wi-Fi and the slirp NAT that Android
# presents as cellular. Both reach `10.0.2.2`, so either will do — until the
# wall clock moves. A discontinuity this large makes Android re-evaluate every
# connected network at once, whichever revalidates first takes the default, and
# the loser takes it back a moment later. Sockets already open survive the handover;
# sockets OPENED inside it fail instantly, before any SYN leaves the guest.
#
# That is not a hypothetical. In CI run 31868809387 the sequence was:
#
#   [kpr] CLOCK_RESTORED                                          40.324
#   ConnectivityService: Switching to new default network  (101 -> 100)  40.825
#   Bob's first socket -> "one own relay did not respond"          41.003
#   ConnectivityService: Switching to new default network  (100 -> 101)  41.387
#
# strfry logged no connection at all for that attempt. The maintenance tick
# then did the only correct thing — zero responders means it cannot confirm a
# drop, so it fails closed with `NoOp` — and the lane reported it as a
# KeyPackage defect. So phase 2 deletes the second network BEFORE the backdate,
# and fails closed if it cannot: a two-network guest re-arms a race whose red is
# misattributed to the product every time. Only when there IS a second one,
# though: Wi-Fi goes only once a route outside it covers the relay, because in
# CI run 41322563075 cellular never registered on a cold boot and Wi-Fi was the
# guest's only network — deleting it leaves none, and a guest left with Wi-Fi
# alone already has the one network this lane needs.
#
# Usage:
#   run-kp-rotation.sh [<apk> [<target.dart>]]
#   run-kp-rotation.sh --self-test      # hermetic; no device, no relay
#
# Required env (set by the calling job):
#   HAVEN_LIVE_SYNC   'true' | 'false'. Read here only to fail closed if the
#                     job forgot it; the value is baked into the APK by
#                     build-kp-rotation-apk.sh.
#
# Optional env:
#   KPR_DRIVE_TIMEOUT          per-drive bound. Default 24m.
#   KPR_BACKDATE_SECS          how far back the clock goes. Default 6048000 (70d).
#   KPR_SERVO_POLL_SECS        servo logcat re-read period. Default 1.
#   KPR_SERVO_MAX_ATTEMPTS     per-request servo retries. Default 3.
#   KPR_WIFI_OFF_TIMEOUT_SECS  budget for the cellular route and the Wi-Fi
#                              disable's read-back together. Default 20.

set -Eeuo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly SCRIPT_DIR="${script_dir}"

# shellcheck source=tooling/e2e/ci/drive-log-lib.sh
source "${SCRIPT_DIR}/drive-log-lib.sh"
# The shared fresh-install step: install_fresh and its broadcast barrier.
# shellcheck source=tooling/e2e/ci/app-install-lib.sh
source "${SCRIPT_DIR}/app-install-lib.sh"
# The log-privacy gate — the key-material floor AND the identifier scanner,
# one call, one verdict — over the captures after the drive and over the whole
# evidence directory at exit.
# shellcheck source=tooling/e2e/ci/logscan-gate.sh
source "${SCRIPT_DIR}/logscan-gate.sh"
# The guest-network predicates (guest_can_route_to, wifi_is_off), shared with
# run-single-avd-scenario.sh so the two Wi-Fi decisions read one parser.
# shellcheck source=tooling/e2e/ci/guest-net-lib.sh
source "${SCRIPT_DIR}/guest-net-lib.sh"

# ---------------------------------------------------------------------------
# VERBATIM markers. MUST match the `k*Marker` constants in
# haven/integration_test/kp_rotation_wire_test.dart — change both together or
# the lane silently stops finding its own evidence.
#
# Fixed literals matched with `grep -aF`: logcat is binary-tainted and these
# strings contain regex metacharacters.
#
# Every negative twin is a DISTINCT string rather than a prefix or suffix of
# its positive, so a substring match can never read one as the other
# (`[kpr] ROTATED` is not a substring of `[kpr] ROTATION_DECLINED`,
# `[kpr] HEALED` is not a substring of `[kpr] HEAL_MATERIAL_ROTATED` or of
# `[kpr] HEAL_EVENT_RESIGNED`, and `[kpr] CONSUMED_REPLACED` shares no more
# than its first word with `[kpr] CONSUMPTION_IGNORED`).
# ---------------------------------------------------------------------------
readonly MARK_REQ_CLOCK='[kpr] REQ_CLOCK'
readonly MARK_BASELINE_MINTED='[kpr] BASELINE_MINTED'
readonly MARK_BASELINE_MINT_FAILED='[kpr] BASELINE_MINT_FAILED'
readonly MARK_CLOCK_RESTORED='[kpr] CLOCK_RESTORED'
readonly MARK_CLOCK_RESTORE_TIMEOUT='[kpr] CLOCK_RESTORE_TIMEOUT'
readonly MARK_BASELINE_FETCHED='[kpr] BASELINE_FETCHED'
readonly MARK_BASELINE_UNFETCHABLE='[kpr] BASELINE_UNFETCHABLE'
readonly MARK_ROTATED='[kpr] ROTATED'
readonly MARK_ROTATION_DECLINED='[kpr] ROTATION_DECLINED'
readonly MARK_SUPERSEDED='[kpr] SUPERSEDED'
readonly MARK_SUPERSEDE_FAILED='[kpr] SUPERSEDE_FAILED'
readonly MARK_WELCOME_ACCEPTED='[kpr] WELCOME_ACCEPTED'
readonly MARK_WELCOME_FAILED='[kpr] WELCOME_FAILED'
readonly MARK_PEER_DECRYPT_MATCH='[kpr] PEER_DECRYPT_MATCH'
readonly MARK_PEER_DECRYPT_DEAD='[kpr] PEER_DECRYPT_DEAD'
readonly MARK_HEAL_TARGET_ADDED='[kpr] HEAL_TARGET_ADDED'
readonly MARK_HEALED='[kpr] HEALED'
readonly MARK_HEAL_DECLINED='[kpr] HEAL_DECLINED'
readonly MARK_HEAL_MATERIAL_STABLE='[kpr] HEAL_MATERIAL_STABLE'
readonly MARK_HEAL_MATERIAL_ROTATED='[kpr] HEAL_MATERIAL_ROTATED'
readonly MARK_HEAL_EVENT_RESIGNED='[kpr] HEAL_EVENT_RESIGNED'
readonly MARK_CONSUMED_REPLACED='[kpr] CONSUMED_REPLACED'
readonly MARK_CONSUMPTION_IGNORED='[kpr] CONSUMPTION_IGNORED'
readonly MARK_COMPLETE='[kpr] SEQUENCE_COMPLETE'

# The one action name that means "the 0.75 threshold fired on readable
# material". `rotatedUnreadableLifetime` is a DIFFERENT branch (the lifetime
# could not be parsed) and must not satisfy this lane.
readonly EXPECTED_ROTATE_ACTION='rotatedExpiringMaterial'
# The heal branch: the tracked event republished into the tracked slot.
readonly EXPECTED_HEAL_ACTION='republishedStableD'
# A consumed package replaced in its slot reports the SAME action as a heal —
# the slot is stable either way — which is why (12) reads the relay as well.
readonly EXPECTED_REPLACE_ACTION='republishedStableD'

# ---------------------------------------------------------------------------
# Protocol arithmetic, mirrored from outside bash. Pinned by --self-test so a
# future edit of KPR_BACKDATE_SECS cannot silently move the lane off the
# property it claims to test.
# ---------------------------------------------------------------------------

# `Lifetime::default()`: 84 days + a 1-hour `not_before` margin
# (openmls-0.8.1/src/key_packages/lifetime.rs). Also the maximum cgka-engine
# accepts on receive, so a package cannot be longer-lived than this.
readonly MLS_KP_LIFETIME_SPAN_SECS=7261200
# `KP_ROTATE_AT_LIFETIME_FRACTION = 0.75`
# (haven-core/src/relay/maintenance/kp_lifetime.rs), as integer arithmetic.
readonly MLS_KP_ROTATE_AT_SECS=5445900
# `not_after - not_before_margin`: the instant the package stops validating.
readonly MLS_KP_EXPIRES_AFTER_SECS=7257600

# How far back the clock goes before the first mint. 70 days sits ~7 days past
# the rotation point and ~14 days short of expiry, so neither boundary is
# anywhere near the emulator's own clock error.
readonly BACKDATE_SECS="${KPR_BACKDATE_SECS:-6048000}"

# Read-back tolerance for a clock write, in seconds. Wide enough to absorb the
# adb round trips, far narrower than any jump this lane makes.
readonly JUMP_DRIFT_TOLERANCE_SECS=60

# The servo record seq the PRE-DRIVE backdate is written under. The drive's own
# requests start at 1, so 0 can never collide with one.
readonly BACKDATE_SEQ=0

# ---------------------------------------------------------------------------
# Oracle predicates — pure text, no device. Everything the lane's verdict rests
# on lives here so `--self-test` can exercise it hermetically.
# ---------------------------------------------------------------------------

# kpr_has_marker <logfile> <marker> — 0 (true) when the marker appears.
#
# Substring match, not anchored: the same line reaches us either as raw
# `debugPrint` output in the drive log or wrapped by logcat's
# `I/flutter ( 1234): ` prefix, and both must count.
kpr_has_marker() {
  local logfile="${1:-}" marker="${2:-}"
  [[ -f "${logfile}" ]] || return 1
  grep -aqF -- "${marker}" "${logfile}"
}

# kpr_marker_number <logfile> <marker> <key> — echoes the LARGEST integer
# following `<key>=` on any line carrying <marker>, or nothing.
#
# PARSED, never grepped for presence. `healed=0` and `elapsedPct=3` both
# CONTAIN their marker, and both are failures; a presence check would call
# either a pass. Largest rather than first because a checkpoint may legitimately
# be re-emitted and a later, higher value is still the honest one.
kpr_marker_number() {
  local logfile="${1:-}" marker="${2:-}" key="${3:-}"
  [[ -f "${logfile}" ]] || return 0
  { grep -aF -- "${marker}" "${logfile}" 2>/dev/null \
      | grep -aoE "${key}=[0-9]+" \
      | grep -aoE '[0-9]+' | sort -n | tail -1; } || true
}

# kpr_marker_flag <logfile> <marker> <key> — echoes the LAST `<key>=<word>`
# value on any line carrying <marker>, or nothing.
#
# Used where the VALUE is the verdict (`action=`, `dSame=`) and the marker's
# presence means only that the drive reached that point.
kpr_marker_flag() {
  local logfile="${1:-}" marker="${2:-}" key="${3:-}"
  [[ -f "${logfile}" ]] || return 0
  { grep -aF -- "${marker}" "${logfile}" 2>/dev/null \
      | grep -aoE "${key}=[A-Za-z0-9_.-]+" \
      | sed "s/^${key}=//" | tail -1 | tr -d '\r'; } || true
}

# kpr_req_clock_seqs <logfile> — the seq of every `REQ_CLOCK`, deduplicated.
#
# Deduplicated because the drive deliberately RE-EMITS its request while
# waiting (a single line lost to a truncated logcat read would otherwise wedge
# the lane), and logcat can repeat a line on its own. A repeated request is not
# a second request; counting it as one would make the servo check below demand
# a record that was never supposed to exist.
kpr_req_clock_seqs() {
  local logfile="${1:-}"
  [[ -f "${logfile}" ]] || return 0
  { grep -aoE '\[kpr\] REQ_CLOCK [0-9]+ -?[0-9]+' "${logfile}" 2>/dev/null \
      | awk '{ print $3 }' | awk '!seen[$0]++'; } || true
}

# kpr_jump_ok_seqs <servo-log> — the seqs the servo recorded as APPLIED.
#
# The servo log is written by THIS script, one line per attempt:
#   seq=<n> offset=<o> expected=<e> device=<d> drift=<x> status=<ok|drift|error>
# `status=ok` is produced only by an in-tolerance adb READ-BACK, so this reads
# what happened on the device rather than trusting a command that exited 0.
kpr_jump_ok_seqs() {
  local jumpfile="${1:-}"
  [[ -f "${jumpfile}" ]] || return 0
  { grep -aoE 'seq=[0-9]+ .*status=ok' "${jumpfile}" 2>/dev/null \
      | awk '{ print $1 }' | sed 's/^seq=//' | awk '!seen[$0]++'; } || true
}

# kpr_jump_record <servo-log> <seq> — the full servo record for one seq.
kpr_jump_record() {
  local jumpfile="${1:-}" seq="${2:-}"
  [[ -f "${jumpfile}" ]] || return 0
  { grep -aE "^seq=${seq} " "${jumpfile}" 2>/dev/null | tail -1; } || true
}

# kpr_jump_attempts <servo-log> <seq> — how many attempts were RECORDED for
# one seq, whatever their status. The servo's retry bound reads this rather
# than an in-memory counter so the ledger and the bound cannot drift apart.
kpr_jump_attempts() {
  local jumpfile="${1:-}" seq="${2:-}" n
  [[ -f "${jumpfile}" ]] || { printf '0'; return 0; }
  n="$(grep -acE "^seq=${seq} " "${jumpfile}" 2>/dev/null || true)"
  printf '%s' "${n:-0}"
}

# kpr_servo_died <servo-log> — 0 (true) when the servo left an EPITAPH, i.e. it
# stopped before it was asked to. Distinguishes "the device refused the clock"
# from "nothing was left running to ask it" — the two look identical in a
# missing record, and only one of them is a device problem.
kpr_servo_died() {
  local jumpfile="${1:-}"
  [[ -f "${jumpfile}" ]] || return 1
  grep -aqE '^servo=died ' "${jumpfile}" 2>/dev/null
}

# kpr_default_network_handovers <logcat> — how many times the guest switched
# its DEFAULT NETWORK *after* the drive observed the clock restore.
#
# DIAGNOSTIC, never a verdict. A 70-day wall-clock discontinuity makes Android
# re-evaluate every connected network at once. With two of them up — the AVD
# boots Wi-Fi *and* the slirp NAT — whichever revalidates first takes the
# default and the loser takes it back a moment later, and a socket OPENED
# inside that window fails instantly while established sockets sail through it.
# That surfaces as "the relay did not respond", which reads exactly like a
# product defect (CI run 31868809387: two handovers, 178 ms before and 384 ms
# after the first post-jump connect). Phase 2 removes the second network so
# the window cannot exist; this counts handovers anyway, so a run where that
# removal silently stopped working says so in its own failure output instead of
# costing another triage.
#
# Counted only AFTER the restore marker: the guest legitimately settles its
# default network while the app is still starting, and counting that would make
# the diagnostic cry wolf on every healthy run. `LC_ALL=C` because logcat is
# binary-tainted and awk must not choke on it.
kpr_default_network_handovers() {
  local logfile="${1:-}" n
  if [[ ! -f "${logfile}" ]]; then
    echo 0
    return 0
  fi
  n="$(LC_ALL=C awk -v mark="${MARK_CLOCK_RESTORED}" '
    index($0, mark) { seen = 1; next }
    seen && index($0, "Switching to new default network") { n++ }
    END { print n + 0 }
  ' "${logfile}" 2>/dev/null)" || n=""
  echo "${n:-0}"
}

# The `settings put` commands that UNDO the phase-2 clock pin, one per line.
#
# A list rather than two inline `adb` calls so --self-test can assert that
# every global this script pins to 0 has a matching restore to 1, and that the
# EXIT trap actually issues them. The pin is the one mutation this lane makes
# that a clock restore does NOT cover, and the failure diagnostics read the
# device after this script exits.
auto_time_restore_cmds() {
  printf '%s\n' \
    'settings put global auto_time 1' \
    'settings put global auto_time_zone 1'
}

# ---------------------------------------------------------------------------
# The oracle itself, as a testable function over a capture file and a servo
# record.
#
# Findings ACCUMULATE rather than exiting on the first one: the lane's value is
# the whole picture (did anything get published, did the clock really move, did
# a peer see a supersession, did the group work), and stopping early would hide
# the rest. Returns 1 when any finding was recorded. NOTES (never failures) go
# to stdout as evidence.
# ---------------------------------------------------------------------------
KPR_FINDINGS=()

kpr_note() { printf '  NOTE: %s\n' "$*"; }
kpr_finding() { KPR_FINDINGS+=("$*"); }

kpr_run_oracle() {
  local log="${1:-}" servo="${2:-}"
  KPR_FINDINGS=()

  if [[ ! -f "${log}" ]]; then
    kpr_finding "no capture file at '${log}' — the lane recorded nothing."
    return 1
  fi

  # (1) The drive reached the end of its own sequence. Checked FIRST because
  #     every later "checkpoint absent" finding would otherwise be reported as
  #     a product defect when the true cause is a drive that died early.
  if ! kpr_has_marker "${log}" "${MARK_COMPLETE}"; then
    kpr_finding "the drive never printed '${MARK_COMPLETE}' — it did not \
reach the end of its sequence, so every absent checkpoint below may be a \
consequence of that rather than a product defect. Rule the drive out first."
  fi

  # (2) THE ANTI-VACUITY ROOT. If the pre-drive backdate never landed on the
  #     device, Alice's package is seconds old, no rotation is due, and every
  #     oracle below is about a transition that never happened. Read from the
  #     servo's own adb read-back, not from the exit code of `date`.
  local ok_seqs
  ok_seqs=" $(kpr_jump_ok_seqs "${servo}" | tr '\n' ' ')"
  if [[ "${ok_seqs}" != *" ${BACKDATE_SEQ} "* ]]; then
    kpr_finding "the PRE-DRIVE backdate (servo seq ${BACKDATE_SEQ}) was never \
recorded as applied: '$(kpr_jump_record "${servo}" "${BACKDATE_SEQ}")'. \
\`date\` on Android exits 0 when it changed nothing (no root, a re-enabled \
auto_time, a read-only clock), so without an in-tolerance read-back this run \
minted a BRAND-NEW KeyPackage and then asked whether it needed rotating. That \
is vacuous, not green."
  fi

  # (3) Every clock change the DRIVE asked for was fulfilled. Separate from
  #     (4) on purpose: a servo that set a clock nothing under test could see,
  #     and a drive that never asked, are different failures with different
  #     fixes.
  local seq
  while IFS= read -r seq; do
    [[ -n "${seq}" ]] || continue
    if [[ "${ok_seqs}" != *" ${seq} "* ]]; then
      kpr_finding "the drive requested clock change seq=${seq} and the servo \
did not record it as applied: '$(kpr_jump_record "${servo}" "${seq}")'."
    fi
  done < <(kpr_req_clock_seqs "${log}")

  # (3b) …and WHY, when the answer is "there was no servo left to ask". An
  #      unserved request and a dead servo are the same silence in the record,
  #      and only one of them is a device fault. The epitaph is written by the
  #      servo's own EXIT trap, so its presence is positive evidence rather
  #      than an inference from absence.
  if kpr_servo_died "${servo}"; then
    kpr_finding "the clock servo DIED before it was asked to stop \
('$(grep -aE '^servo=died ' "${servo}" 2>/dev/null | tail -1)'). Any clock \
change requested after that point was never served, and any change it had \
already made to the device went unrecorded — read every clock finding above as \
a HARNESS failure, not as a device that refused the clock."
  fi

  # (4) The app-visible clock really moved. The drive measures the
  #     discontinuity itself against a monotonic stopwatch.
  if kpr_has_marker "${log}" "${MARK_CLOCK_RESTORE_TIMEOUT}"; then
    kpr_finding "the wall clock the APP reads never jumped forward \
('${MARK_CLOCK_RESTORE_TIMEOUT}'). HARNESS failure: the servo did not fulfil \
the request inside the drive's window, so the package under test is still \
seconds old."
  elif ! kpr_has_marker "${log}" "${MARK_CLOCK_RESTORED}"; then
    kpr_finding "no '${MARK_CLOCK_RESTORED}' line — the drive never confirmed \
that the wall clock returned to true time."
  else
    kpr_note "clock restored: the app observed a \
$(kpr_marker_number "${log}" "${MARK_CLOCK_RESTORED}" 'jumpedSecs')s \
discontinuity."
  fi

  # (5) Something was published to supersede.
  if kpr_has_marker "${log}" "${MARK_BASELINE_MINT_FAILED}"; then
    kpr_finding "Alice's FIRST KeyPackage never reached the relay \
('${MARK_BASELINE_MINT_FAILED}'). There is nothing for a rotation to \
supersede, so every verdict below is VACUOUS — fix the harness before reading \
anything into it."
  else
    local minted
    minted="$(kpr_marker_number "${log}" "${MARK_BASELINE_MINTED}" 'onRelay')"
    if [[ -z "${minted}" ]]; then
      kpr_finding "no '${MARK_BASELINE_MINTED} onRelay=<N>' line — the drive \
never established that a baseline KeyPackage existed on the relay."
    elif (( minted < 1 )); then
      kpr_finding "the relay served ${minted} baseline KeyPackage(s) for \
Alice. Nothing was published, so the rotation below has nothing to replace."
    fi
  fi

  # (6) THE SECOND ANTI-VACUITY GATE, and the one that makes this a TRANSITION
  #     rather than a fresh account: a peer fetched the PRE-rotation package,
  #     and that material really was past the 0.75 point but not yet expired.
  if kpr_has_marker "${log}" "${MARK_BASELINE_UNFETCHABLE}"; then
    kpr_finding "the peer could not fetch Alice's PRE-rotation KeyPackage \
('${MARK_BASELINE_UNFETCHABLE}'). Without a baseline the lane cannot claim to \
have watched a transition."
  else
    local pct
    pct="$(kpr_marker_number "${log}" "${MARK_BASELINE_FETCHED}" 'elapsedPct')"
    if [[ -z "${pct}" ]]; then
      kpr_finding "no '${MARK_BASELINE_FETCHED} elapsedPct=<N>' line — the \
peer never read the pre-rotation package off the relay, so there is no \
baseline to measure the rotation against."
    elif (( pct <= 75 )); then
      kpr_finding "the baseline material was only ${pct}% through its MLS \
Lifetime — BELOW the 75% rotation point. A rotation observed here would be \
some other branch firing, not the threshold. Either KPR_BACKDATE_SECS is too \
small or the upstream default Lifetime changed."
    elif (( pct >= 100 )); then
      kpr_finding "the baseline material was ${pct}% through its MLS Lifetime, \
i.e. EXPIRED. The tick then re-mints because the lifetime reads as \
not-current, which is a DIFFERENT code path from the 0.75 threshold this lane \
exists to prove. Reduce KPR_BACKDATE_SECS."
    else
      kpr_note "baseline: a peer fetched material ${pct}% through its own MLS \
Lifetime — past the 75% rotation point, still inside its validity window."
    fi
  fi

  # (7) THE DECISION. Read from the production tick's own verdict.
  if kpr_has_marker "${log}" "${MARK_ROTATION_DECLINED}"; then
    kpr_finding "the production maintenance tick DECLINED to rotate \
(action=$(kpr_marker_flag "${log}" "${MARK_ROTATION_DECLINED}" 'action')) on \
material past 75% of its own Lifetime. \`alreadyHealthy\` here is the pre-fix \
behaviour exactly: every responder serves the slot, so a decision with no \
time awareness reports nothing to do while the account silently ages out of \
being invitable."
  elif ! kpr_has_marker "${log}" "${MARK_ROTATED}"; then
    kpr_finding "neither '${MARK_ROTATED}' nor '${MARK_ROTATION_DECLINED}' was \
recorded — the drive never reached the rotation decision."
  else
    local action healed
    action="$(kpr_marker_flag "${log}" "${MARK_ROTATED}" 'action')"
    healed="$(kpr_marker_number "${log}" "${MARK_ROTATED}" 'healed')"
    if [[ "${action}" != "${EXPECTED_ROTATE_ACTION}" ]]; then
      kpr_finding "the tick rotated for the WRONG reason \
(action=${action:-<absent>}, expected ${EXPECTED_ROTATE_ACTION}). \
\`rotatedUnreadableLifetime\` means the package's Lifetime could not be \
parsed at all, which is a fallback branch — it proves the reader broke, not \
that the 0.75 threshold works."
    fi
    if [[ -z "${healed}" ]]; then
      kpr_finding "no 'healed=<N>' on the '${MARK_ROTATED}' line — there is no \
evidence any relay accepted the rotated package."
    elif (( healed < 1 )); then
      kpr_finding "the tick rotated and ${healed} relay(s) acked the publish. \
The action names the branch that RAN and is chosen BEFORE the write is \
attempted, so a Rotated* action with zero heals is a rotation nobody \
received — the account is now holding material no peer can fetch."
    fi
  fi

  # (8) SUPERSESSION, from a FETCHER's point of view. Independent of (7): that
  #     reads the decision, this reads the relay.
  if kpr_has_marker "${log}" "${MARK_SUPERSEDE_FAILED}"; then
    local reason
    reason="$(kpr_marker_flag "${log}" "${MARK_SUPERSEDE_FAILED}" 'reason')"
    case "${reason}" in
      slot_changed)
        kpr_finding "the rotated package landed in a DIFFERENT addressable \
slot (${MARK_SUPERSEDE_FAILED} reason=${reason}). The transport binding makes \
reuse of the stable \`d\` a MUST: a new slot leaves the old, expiring package \
addressable and live ALONGSIDE the new one instead of replacing it."
        ;;
      material_reused)
        kpr_finding "the 'rotated' event carries byte-identical KeyPackage \
material (${MARK_SUPERSEDE_FAILED} reason=${reason}). That is the expiring \
package signed again, not a re-mint, so its Lifetime is unchanged and the \
account still ages out."
        ;;
      *)
        kpr_finding "a peer never saw the rotation supersede the old package \
(${MARK_SUPERSEDE_FAILED} reason=${reason:-<absent>}). Whatever the tick \
reported, from a peer's point of view nothing changed."
        ;;
    esac
  elif ! kpr_has_marker "${log}" "${MARK_SUPERSEDED}"; then
    kpr_finding "neither '${MARK_SUPERSEDED}' nor '${MARK_SUPERSEDE_FAILED}' \
was recorded — the drive never re-read the relay after the rotation."
  else
    local d_same material_changed id_changed
    d_same="$(kpr_marker_flag "${log}" "${MARK_SUPERSEDED}" 'dSame')"
    material_changed="$(kpr_marker_flag "${log}" "${MARK_SUPERSEDED}" \
      'materialChanged')"
    id_changed="$(kpr_marker_flag "${log}" "${MARK_SUPERSEDED}" 'idChanged')"
    if [[ "${d_same}" != "true" || "${material_changed}" != "true" \
          || "${id_changed}" != "true" ]]; then
      kpr_finding "the supersession reading is incomplete \
(dSame=${d_same:-<absent>}, materialChanged=${material_changed:-<absent>}, \
idChanged=${id_changed:-<absent>}). All three must hold: same slot, new event, \
new material."
    else
      kpr_note "supersession: new material in the same \`d\`, \
$(kpr_marker_number "${log}" "${MARK_SUPERSEDED}" 'dCreatedAt')s newer than \
the package it replaced."
    fi
  fi

  # (9) THE HEADLINE, part 1 — the Add. This is the RFC 9420 validation point.
  if kpr_has_marker "${log}" "${MARK_WELCOME_FAILED}"; then
    kpr_finding "a peer could not build a working circle from the ROTATED \
KeyPackage ('${MARK_WELCOME_FAILED}'). This is the defect the whole lane \
exists to catch: the rotation published successfully and produced material an \
inviter rejects at Add time, or a Welcome the rotated identity cannot apply."
  elif ! kpr_has_marker "${log}" "${MARK_WELCOME_ACCEPTED}"; then
    kpr_finding "no '${MARK_WELCOME_ACCEPTED}' line — the drive never \
confirmed that the rotated package produced a joinable group."
  fi

  # (10) THE HEADLINE, part 2 — the group actually WORKS. An accepted Welcome
  #      that yields an unusable group is exactly what a "did the Add succeed"
  #      check would miss, so this is a separate gate rather than a detail of
  #      the one above.
  if kpr_has_marker "${log}" "${MARK_PEER_DECRYPT_DEAD}"; then
    kpr_finding "the rotated identity joined the circle and then decrypted \
NOTHING ('${MARK_PEER_DECRYPT_DEAD}'). The Welcome was accepted, so an \
Add-succeeded check would have passed — and the group is unusable."
  elif ! kpr_has_marker "${log}" "${MARK_PEER_DECRYPT_MATCH}"; then
    kpr_finding "neither '${MARK_PEER_DECRYPT_MATCH}' nor \
'${MARK_PEER_DECRYPT_DEAD}' was recorded — the drive never reached the \
message-decrypt proof, which is this lane's deliverable."
  fi

  # (11) THE HEAL. A relay that does not serve the slot must be served the
  #      SAME EVENT the others hold — same material, same id. A heal that
  #      re-minted would restart the Lifetime on every relay hiccup; one that
  #      re-signed would leave two events for one package on the wire.
  if kpr_has_marker "${log}" "${MARK_HEAL_MATERIAL_ROTATED}"; then
    kpr_finding "the heal published DIFFERENT material \
('${MARK_HEAL_MATERIAL_ROTATED}'). A heal must republish the package it \
already has; re-minting on an under-served relay would restart the Lifetime \
on every relay hiccup, which is precisely the reset this phase exists to rule \
out."
  elif kpr_has_marker "${log}" "${MARK_HEAL_EVENT_RESIGNED}"; then
    kpr_finding "the heal published the same material under a DIFFERENT \
event ('${MARK_HEAL_EVENT_RESIGNED}'). A heal republishes the one signed event \
the account froze at mint time; a second signature over the same package \
leaves two relays serving two events for one slot."
  elif kpr_has_marker "${log}" "${MARK_HEAL_DECLINED}"; then
    kpr_finding "the tick did not heal the under-served relay \
(action=$(kpr_marker_flag "${log}" "${MARK_HEAL_DECLINED}" 'action')). The \
freshly rotated material is nowhere near its rotation point and nobody has \
used it, so the heal branch is the only correct answer."
  elif ! kpr_has_marker "${log}" "${MARK_HEAL_TARGET_ADDED}"; then
    kpr_finding "no '${MARK_HEAL_TARGET_ADDED}' line — the second relay was \
never added, so the heal phase never armed."
  else
    local healed_n heal_action heal_material heal_event heal_slot
    healed_n="$(kpr_marker_number "${log}" "${MARK_HEALED}" 'healed')"
    heal_action="$(kpr_marker_flag "${log}" "${MARK_HEALED}" 'action')"
    heal_material="$(kpr_marker_flag "${log}" "${MARK_HEAL_MATERIAL_STABLE}" \
      'materialSame')"
    heal_event="$(kpr_marker_flag "${log}" "${MARK_HEAL_MATERIAL_STABLE}" \
      'eventSame')"
    heal_slot="$(kpr_marker_flag "${log}" "${MARK_HEAL_MATERIAL_STABLE}" \
      'dSame')"
    if [[ -z "${healed_n}" ]]; then
      kpr_finding "no '${MARK_HEALED} ... healed=<N>' line — the under-served \
relay was added but no heal was recorded."
    elif (( healed_n < 1 )); then
      kpr_finding "the tick chose to heal and ${healed_n} relay(s) acked it."
    fi
    if [[ -n "${healed_n}" && "${heal_action}" != "${EXPECTED_HEAL_ACTION}" ]]; then
      kpr_finding "the heal was recorded under the wrong action \
(action=${heal_action:-<absent>}, expected ${EXPECTED_HEAL_ACTION})."
    fi
    if [[ "${heal_material}" != "true" || "${heal_event}" != "true" \
          || "${heal_slot}" != "true" ]]; then
      kpr_finding "the heal reading is incomplete \
(materialSame=${heal_material:-<absent>}, eventSame=${heal_event:-<absent>}, \
dSame=${heal_slot:-<absent>}). All three must hold, and 'the same event' is \
the whole point: it is the direct wire evidence that a heal republishes what \
the account already signed instead of signing, stamping or minting anew."
    else
      kpr_note "heal: the second relay was served the very event the first \
one holds — nothing re-signed, nothing re-minted."
    fi
  fi

  # (12) CONSUMED => REPLACED. The Add in (9) used the rotated package up. The
  #      next tick must put NEW material in the SAME slot; read from the relay
  #      by the peer, because the action is the one a heal reports too.
  if kpr_has_marker "${log}" "${MARK_CONSUMPTION_IGNORED}"; then
    local ignored
    ignored="$(kpr_marker_flag "${log}" "${MARK_CONSUMPTION_IGNORED}" 'reason')"
    case "${ignored}" in
      slot_changed)
        kpr_finding "the package that replaced the consumed one landed in a \
DIFFERENT addressable slot (${MARK_CONSUMPTION_IGNORED} reason=${ignored}), \
which leaves the consumed package addressable beside it."
        ;;
      declined)
        kpr_finding "a Welcome consumed the published KeyPackage and the next \
tick did not replace it (${MARK_CONSUMPTION_IGNORED} reason=${ignored}, \
action=$(kpr_marker_flag "${log}" "${MARK_CONSUMPTION_IGNORED}" 'action')). \
The next inviter is handed a package somebody has already used."
        ;;
      *)
        kpr_finding "a Welcome consumed the published KeyPackage and a peer \
still fetches it afterwards (${MARK_CONSUMPTION_IGNORED} \
reason=${ignored:-<absent>}). Whatever the tick reported, the consumed \
package is still the one on offer."
        ;;
    esac
  elif ! kpr_has_marker "${log}" "${MARK_CONSUMED_REPLACED}"; then
    kpr_finding "neither '${MARK_CONSUMED_REPLACED}' nor \
'${MARK_CONSUMPTION_IGNORED}' was recorded — the drive never checked what \
became of the package the Welcome consumed."
  else
    local replaced_n replace_action replace_slot replace_material
    replaced_n="$(kpr_marker_number "${log}" "${MARK_CONSUMED_REPLACED}" \
      'healed')"
    replace_action="$(kpr_marker_flag "${log}" "${MARK_CONSUMED_REPLACED}" \
      'action')"
    replace_slot="$(kpr_marker_flag "${log}" "${MARK_CONSUMED_REPLACED}" \
      'dSame')"
    replace_material="$(kpr_marker_flag "${log}" "${MARK_CONSUMED_REPLACED}" \
      'materialChanged')"
    if [[ "${replace_action}" != "${EXPECTED_REPLACE_ACTION}" ]]; then
      kpr_finding "the consumed package was replaced under the wrong action \
(action=${replace_action:-<absent>}, expected ${EXPECTED_REPLACE_ACTION})."
    fi
    if [[ -z "${replaced_n}" ]]; then
      kpr_finding "no 'healed=<N>' on the '${MARK_CONSUMED_REPLACED}' line — \
there is no evidence any relay accepted the replacement."
    elif (( replaced_n < 1 )); then
      kpr_finding "the tick replaced the consumed package and ${replaced_n} \
relay(s) acked the publish — a replacement nobody received."
    fi
    if [[ "${replace_slot}" != "true" || "${replace_material}" != "true" ]]; then
      kpr_finding "the replacement reading is incomplete \
(dSame=${replace_slot:-<absent>}, \
materialChanged=${replace_material:-<absent>}). Both must hold: new material, \
in the slot the consumed package occupied."
    else
      kpr_note "consumption: the package the Welcome used was replaced in the \
same \`d\`, \
$(kpr_marker_number "${log}" "${MARK_CONSUMED_REPLACED}" 'dCreatedAt')s after \
the event it superseded."
    fi
  fi

  (( ${#KPR_FINDINGS[@]} == 0 ))
}

# ---------------------------------------------------------------------------
# Clock control.
#
# Defined ABOVE run_self_test() rather than beside the phase that uses them,
# because the self-test EXERCISES them: the servo is the one part of this
# harness that can silently stop doing its job, and a shape-scan would not
# have caught run 32622119290 (a read-back that aborted the servo between
# changing the device clock and recording that it had). They read DEVICE,
# JUMP_LOG, LOGCAT_FILE, SERVO_STOP, SERVO_PID and the servo tunables at CALL
# time, so their position in the file is free.
# ---------------------------------------------------------------------------

# Sets the device wall clock to `host_now + <offset seconds>` and records what
# the device reported back.
#
# The read-back is the whole point. `date` on Android exits 0 in situations
# where it changed nothing (no root, a re-enabled auto_time, a read-only
# clock), and this repo has been bitten before by trusting an exit code over an
# authoritative read (`pm grant`). So the servo records `expected`, `device`
# and `drift`, and the oracle keys on `status=ok`, which only an in-tolerance
# read-back produces.
apply_clock_offset() {
  local seq="$1" offset="$2"
  local host_now expected stamp device drift status read_rc

  host_now="$(date -u +%s)"
  expected=$(( host_now + offset ))
  # toybox `date` takes the SET value positionally as MMDDhhmm[[CC]YY][.ss];
  # it has no coreutils `-s`. Rendered on the host so the format is produced by
  # a parser this script can reason about.
  stamp="$(date -u -d "@${expected}" +%m%d%H%M%Y.%S)"

  status="ok"
  if ! adb -s "${DEVICE}" shell "date -u ${stamp}" >/dev/null 2>&1; then
    status="error"
  fi
  # No `am broadcast … TIME_SET` here. The platform broadcasts TIME_SET itself
  # the instant the clock moves (logcat shows it delivered before a shell
  # broadcast is even enqueued), while a shell `am broadcast` is ORDERED and
  # blocks until every receiver has run: 0.4-3 s on green runs, 15 s in CI run
  # 34488512808 — long enough that the drive finished while this function
  # still owed the record for a clock change the app had already observed.

  # The read-back must not be able to ABORT this function. Under
  # `set -Eeuo pipefail` a plain `device="$(adb … | tr …)"` assignment inherits
  # the pipeline's status, so one transient adb failure kills the caller —
  # which, in the background servo, means the whole servo — *after* the clock
  # was already changed and *before* any of it was recorded. CI run
  # 32622119290 is exactly that: the guest clock jumped the full 6048000s (the
  # app printed CLOCK_RESTORED and Android broadcast TIME_SET), the servo
  # produced no seq=1 record and no step-log line, and the oracle correctly but
  # unhelpfully reported "the servo did not record it as applied: ''". A
  # command whose failure this function already handles (`status=error`, three
  # lines below) must not be able to skip that handling, so the substitution is
  # made failure-tolerant and the status captured instead.
  device=""
  read_rc=0
  device="$(adb -s "${DEVICE}" shell date -u +%s 2>/dev/null | tr -dc '0-9')" \
    || read_rc=$?
  if [[ -z "${device}" ]] || (( read_rc != 0 )); then
    device=0
    status="error"
  fi
  # Recompute `expected` against a FRESH host reading: the adb round trips
  # above take real time, and comparing against the pre-command host clock
  # would charge that latency to the drift budget.
  expected=$(( $(date -u +%s) + offset ))
  drift=$(( device - expected ))
  # `if`, not `(( … )) && …`: under `set -e` a false arithmetic test is a
  # non-zero status, and this function also runs inside the background servo —
  # the short-circuit form would silently kill the servo on every healthy jump.
  if (( drift < 0 )); then
    drift=$(( -drift ))
  fi
  if [[ "${status}" == "ok" ]] && (( drift > JUMP_DRIFT_TOLERANCE_SECS )); then
    status="drift"
  fi

  echo "seq=${seq} offset=${offset} expected=${expected} device=${device}" \
       "drift=${drift} status=${status}" >> "${JUMP_LOG}"
  echo "  [servo] seq=${seq} offset=${offset}s -> status=${status} (drift ${drift}s)"
}

# Records that the servo stopped without being asked to. Runs from the servo
# subshell's own EXIT trap, so it fires whether the loop returned, errexit
# tripped, or a signal landed. Silent on the ORDERED stop (`${SERVO_STOP}`
# present) — that is the healthy path and a line there would be noise on every
# green run.
servo_epitaph() {
  local rc=$?
  if [[ -f "${SERVO_STOP}" ]]; then
    return 0
  fi
  echo "servo=died rc=${rc} — the clock servo stopped before it was asked to;" \
       "any REQ_CLOCK after this point went unserved." >> "${JUMP_LOG}"
  echo "  [servo] DIED rc=${rc} (no stop was requested)" >&2
  return 0
}

# Background servo: fulfils `REQ_CLOCK` requests as the drive emits them.
#
# Polls the growing logcat capture rather than consuming a pipe, so a servo
# restart or a slow reader can never lose a request, and the same file the
# oracle later reads is the one the servo acted on.
clock_servo() {
  local handled=" " seq
  local -a pending
  while [[ ! -f "${SERVO_STOP}" ]]; do
    # Snapshot into an ARRAY rather than iterating a `read` loop fed by a
    # process substitution. `apply_clock_offset` shells out to `adb shell`,
    # which reads stdin — inside a read loop it would swallow the rest of the
    # request list and the servo would silently fulfil only the first request.
    pending=()
    mapfile -t pending < <(kpr_req_clock_seqs "${LOGCAT_FILE}")
    for seq in "${pending[@]}"; do
      [[ -z "${seq}" ]] && continue
      [[ "${handled}" == *" ${seq} "* ]] && continue
      # The drive only ever asks for offset 0 — "put the clock back to host
      # time" — so the offset is NOT read out of the log. A request that could
      # name an arbitrary offset would let a corrupted logcat line move the
      # device clock anywhere.
      apply_clock_offset "${seq}" 0 </dev/null
      # Retire the request only once the servo's OWN read-back vouched for it,
      # using the same predicate the oracle reads. A `status=error` or
      # `status=drift` attempt is a transient adb hiccup far more often than a
      # device that refuses the clock, and marking it handled on the first try
      # turned one hiccup into a lane failure with the clock already moved.
      # Bounded, because a device that genuinely cannot be set must still reach
      # the oracle as a recorded failure rather than spin here forever.
      # The attempt LEDGER is the record file itself, not an in-memory
      # counter: the two can never disagree about how many times this seq was
      # tried, and the bound stays correct across a servo that was restarted.
      if [[ " $(kpr_jump_ok_seqs "${JUMP_LOG}" | tr '\n' ' ') " == *" ${seq} "* ]] \
         || (( $(kpr_jump_attempts "${JUMP_LOG}" "${seq}") >= SERVO_MAX_ATTEMPTS )); then
        handled+="${seq} "
      fi
    done
    sleep "${SERVO_POLL_SECS}"
  done
}

# Stops the servo and WAITS for it to exit, so the record the oracle reads can
# no longer change underneath it.
#
# The stop file alone is not a stop: the servo checks it once per poll, never
# mid-attempt. In CI run 34488512808 the drive finished while an attempt was
# still inside its adb calls with the device clock already moved; the oracle
# read the record first and reported the change as never applied (''), and
# cleanup's kill then ended the servo under an ordered stop, which by design
# leaves no epitaph. Unbounded, like every adb call in this script: the step
# deadline bounds it.
stop_servo() {
  touch "${SERVO_STOP}"
  wait "${SERVO_PID}" || true
}


# ---------------------------------------------------------------------------
# Self-test — hermetic fixtures, no device, no relay.
#
# Chosen so a predicate that has rotted into always-passing cannot survive.
# (20) is the HEALTHY app and must PASS — without it an oracle hard-coded to
# red would look correct everywhere else. (21)-(24) are the near-misses the
# brief named: not rotated, rotated into a different `d`, published but acked
# by nobody, and an Add that succeeded while decryption failed. (25)-(29) are
# the vacuity routes, each of which would otherwise let the headline pass or
# fail for a reason that is not about rotation at all.
# ---------------------------------------------------------------------------
run_self_test() {
  # Pinned by EQUALITY, never printed as prose: this used to end with a
  # hard-coded "all 50 fixture groups passed" that no counter backed, so a
  # deleted assertion changed neither the message nor the exit code. Every
  # assertion helper below counts itself.
  local -r SELF_TEST_ASSERTIONS=108
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  _case() { # _case <label> <expected-rc> <actual-rc>
    local label="$1" want="$2" got="$3"
    checked=$(( checked + 1 ))
    if [[ "${got}" -eq "${want}" ]]; then
      printf '  \033[1;32mPASS\033[0m %s\n' "${label}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%s, got rc=%s)\n' \
        "${label}" "${want}" "${got}" >&2
      fails=1
    fi
  }

  _eq_case() { # _eq_case <label> <expected> <actual>
    local label="$1" want="$2" got="$3"
    checked=$(( checked + 1 ))
    if [[ "${got}" == "${want}" ]]; then
      printf '  \033[1;32mPASS\033[0m %s\n' "${label}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want "%s", got "%s")\n' \
        "${label}" "${want}" "${got}" >&2
      fails=1
    fi
  }

  _names_case() { # _names_case <label> <needle>
    local label="$1" needle="$2"
    checked=$(( checked + 1 ))
    if [[ "${KPR_FINDINGS[*]}" == *"${needle}"* ]]; then
      printf '  \033[1;32mPASS\033[0m %s\n' "${label}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (no finding mentioning "%s")\n' \
        "${label}" "${needle}" >&2
      fails=1
    fi
  }

  # Applies each sed expression and FAILS if the file came out unchanged.
  #
  # This exists because the first draft of these fixtures silently did nothing:
  # the marker literals start `[kpr]`, which sed reads as a character class, so
  # every "negative" fixture was a byte-identical copy of the healthy one and
  # every negative case passed vacuously. A mutation that changes nothing is a
  # fixture that proves nothing, and it is invisible without this check.
  _mutate() { # _mutate <file> <sed-expr ...>
    local out="$1"; shift
    (( $# == 0 )) && return 0
    local before expr
    before="$(mktemp)"
    cp "${out}" "${before}"
    for expr in "$@"; do
      sed -i "${expr}" "${out}"
    done
    if cmp -s "${before}" "${out}"; then
      printf '  \033[1;31mFAIL\033[0m fixture mutation changed NOTHING (%s) — this negative fixture is a copy of the healthy one\n' \
        "$*" >&2
      fails=1
    fi
    rm -f "${before}"
  }

  # A complete, PASSING capture. Written as a function so each negative fixture
  # mutates exactly one line and nothing else — the difference between the
  # fixtures IS the property under test.
  _fixture_full() { # _fixture_full <outfile> [sed-expr ...]
    local out="$1"; shift
    printf '%s\n' \
      "I/flutter ( 40): ${MARK_BASELINE_MINTED} onRelay=1" \
      "I/flutter ( 40): ${MARK_REQ_CLOCK} 1 0" \
      "I/flutter ( 40): ${MARK_REQ_CLOCK} 1 0" \
      "I/flutter ( 40): ${MARK_CLOCK_RESTORED} jumpedSecs=6047998" \
      "I/flutter ( 40): ${MARK_BASELINE_FETCHED} elapsedPct=83 ageDays=70 slotStable=true" \
      "I/flutter ( 40): ${MARK_ROTATED} action=${EXPECTED_ROTATE_ACTION} healed=1 probed=1" \
      "I/flutter ( 40): ${MARK_SUPERSEDED} dSame=true idChanged=true materialChanged=true dCreatedAt=6047999" \
      "I/flutter ( 40): ${MARK_HEAL_TARGET_ADDED}" \
      "I/flutter ( 40): ${MARK_HEALED} action=${EXPECTED_HEAL_ACTION} healed=1" \
      "I/flutter ( 40): ${MARK_HEAL_MATERIAL_STABLE} materialSame=true eventSame=true dSame=true" \
      "I/flutter ( 40): ${MARK_WELCOME_ACCEPTED}" \
      "I/flutter ( 40): ${MARK_PEER_DECRYPT_MATCH} withinTolerance=true" \
      "I/flutter ( 40): ${MARK_CONSUMED_REPLACED} action=${EXPECTED_REPLACE_ACTION} healed=2 dSame=true materialChanged=true dCreatedAt=41" \
      "I/flutter ( 40): ${MARK_COMPLETE}" \
      > "${out}"
    _mutate "${out}" "$@"
  }

  # The matching healthy servo record: the pre-drive backdate plus the one
  # restore the drive asked for.
  _fixture_servo() { # _fixture_servo <outfile> [sed-expr ...]
    local out="$1"; shift
    printf '%s\n' \
      "seq=${BACKDATE_SEQ} offset=-${BACKDATE_SECS} expected=1748000000 device=1748000000 drift=0 status=ok" \
      'seq=1 offset=0 expected=1754048000 device=1754048000 drift=0 status=ok' \
      > "${out}"
    _mutate "${out}" "$@"
  }

  echo "run-kp-rotation.sh --self-test"

  # --- The protocol arithmetic this lane's whole premise rests on -----------
  # (1) The backdate must sit strictly between the rotation point and expiry.
  #     A future edit of KPR_BACKDATE_SECS that fell outside would make every
  #     run either test nothing (below the threshold) or test the WRONG branch
  #     (past not_after), and both would still look like an ordinary red.
  local rc=0
  (( BACKDATE_SECS > MLS_KP_ROTATE_AT_SECS )) || rc=1
  _case "backdate is past the 0.75 rotation point" 0 "${rc}"
  rc=0; (( BACKDATE_SECS < MLS_KP_EXPIRES_AFTER_SECS )) || rc=1
  _case "backdate is short of the package's expiry" 0 "${rc}"
  # (2) 0.75 of the span, recomputed. Pins the two constants against each
  #     other so one cannot be edited without the other.
  _eq_case "rotate-at is 0.75 of the lifetime span" "${MLS_KP_ROTATE_AT_SECS}" \
    "$(( MLS_KP_LIFETIME_SPAN_SECS * 3 / 4 ))"

  # --- kpr_has_marker ------------------------------------------------------
  # (3) A raw drive-log line.
  printf '%s\n' "${MARK_ROTATED} action=x healed=1" > "${tmp}/raw.log"
  rc=0; kpr_has_marker "${tmp}/raw.log" "${MARK_ROTATED}" || rc=1
  _case "marker found in a raw drive log" 0 "${rc}"

  # (4) THE SHAPE THAT ACTUALLY SHIPS — the same line via logcat, prefixed.
  #     An anchored match would pass (3) and silently fail every real run.
  printf '%s\n' "I/flutter ( 4021): ${MARK_COMPLETE}" > "${tmp}/lc.log"
  rc=0; kpr_has_marker "${tmp}/lc.log" "${MARK_COMPLETE}" || rc=1
  _case "marker found behind a logcat prefix" 0 "${rc}"

  # (5) A missing file is not evidence of success.
  rc=0; kpr_has_marker "${tmp}/nope.log" "${MARK_ROTATED}" || rc=1
  _case "missing log reports absent" 1 "${rc}"

  # (6) THE NEGATIVE-TWIN TRAP. `ROTATION_DECLINED` must never satisfy a search
  #     for `ROTATED`, or a run in which nothing rotated would read as one that
  #     did — the single most dangerous false green available here.
  printf '%s\n' \
    "I/flutter ( 40): ${MARK_ROTATION_DECLINED} action=alreadyHealthy" \
    > "${tmp}/twin.log"
  rc=0; kpr_has_marker "${tmp}/twin.log" "${MARK_ROTATED}" || rc=1
  _case "ROTATION_DECLINED does not satisfy ROTATED" 1 "${rc}"

  # (7) The same trap on the heal pair, where the twin CONTAINS the word.
  printf '%s\n' "I/flutter ( 40): ${MARK_HEAL_MATERIAL_ROTATED}" \
    > "${tmp}/twin2.log"
  rc=0; kpr_has_marker "${tmp}/twin2.log" "${MARK_ROTATED}" || rc=1
  _case "HEAL_MATERIAL_ROTATED does not satisfy ROTATED" 1 "${rc}"
  rc=0; kpr_has_marker "${tmp}/twin2.log" "${MARK_HEALED}" || rc=1
  _case "HEAL_MATERIAL_ROTATED does not satisfy HEALED" 1 "${rc}"
  printf '%s\n' "I/flutter ( 40): ${MARK_HEAL_EVENT_RESIGNED}" \
    > "${tmp}/twin2b.log"
  rc=0; kpr_has_marker "${tmp}/twin2b.log" "${MARK_HEALED}" || rc=1
  _case "HEAL_EVENT_RESIGNED does not satisfy HEALED" 1 "${rc}"
  rc=0
  kpr_has_marker "${tmp}/twin2b.log" "${MARK_HEAL_MATERIAL_STABLE}" || rc=1
  _case "HEAL_EVENT_RESIGNED does not satisfy HEAL_MATERIAL_STABLE" 1 "${rc}"
  # …and on the consumption pair.
  printf '%s\n' \
    "I/flutter ( 40): ${MARK_CONSUMPTION_IGNORED} reason=unchanged" \
    > "${tmp}/twin2c.log"
  rc=0
  kpr_has_marker "${tmp}/twin2c.log" "${MARK_CONSUMED_REPLACED}" || rc=1
  _case "CONSUMPTION_IGNORED does not satisfy CONSUMED_REPLACED" 1 "${rc}"

  # (8) …and on the two `BASELINE_` pairs, whose positives are prefixes of
  #     nothing but whose twins are near-anagrams.
  printf '%s\n' "I/flutter ( 40): ${MARK_BASELINE_MINT_FAILED}" \
    > "${tmp}/twin3.log"
  rc=0; kpr_has_marker "${tmp}/twin3.log" "${MARK_BASELINE_MINTED}" || rc=1
  _case "BASELINE_MINT_FAILED does not satisfy BASELINE_MINTED" 1 "${rc}"
  printf '%s\n' "I/flutter ( 40): ${MARK_CLOCK_RESTORE_TIMEOUT}" \
    > "${tmp}/twin4.log"
  rc=0; kpr_has_marker "${tmp}/twin4.log" "${MARK_CLOCK_RESTORED}" || rc=1
  _case "CLOCK_RESTORE_TIMEOUT does not satisfy CLOCK_RESTORED" 1 "${rc}"

  # --- kpr_marker_number ---------------------------------------------------
  # (9) Double digits must not lose to a lexical sort ('9' > '12').
  printf '%s\n' \
    "I/flutter ( 40): ${MARK_ROTATED} action=x healed=9" \
    "I/flutter ( 40): ${MARK_ROTATED} action=x healed=12" \
    > "${tmp}/wide.log"
  _eq_case "numeric (not lexical) max" "12" \
    "$(kpr_marker_number "${tmp}/wide.log" "${MARK_ROTATED}" 'healed')"

  # (10) THE CRITICAL PARSE. `healed=0` is a rotation nobody received, and it
  #      CONTAINS the marker — a presence grep would call it a pass.
  printf '%s\n' \
    "I/flutter ( 40): ${MARK_ROTATED} action=x healed=0 probed=1" \
    > "${tmp}/zero.log"
  _eq_case "zero heal count parsed as 0 (not as presence)" "0" \
    "$(kpr_marker_number "${tmp}/zero.log" "${MARK_ROTATED}" 'healed')"

  # (11) A key on an UNRELATED marker must not answer for ours — both ROTATED
  #      and HEALED carry `healed=`.
  printf '%s\n' \
    "I/flutter ( 40): ${MARK_ROTATED} action=x healed=1" \
    "I/flutter ( 40): ${MARK_HEALED} action=y healed=7" \
    > "${tmp}/mixed.log"
  _eq_case "key scoped to its own marker" "1" \
    "$(kpr_marker_number "${tmp}/mixed.log" "${MARK_ROTATED}" 'healed')"

  # (12) Absent marker -> empty, which is DISTINCT from "0".
  printf '%s\n' 'I/flutter ( 40): nothing here' > "${tmp}/none.log"
  _eq_case "absent marker yields empty (not 0)" "" \
    "$(kpr_marker_number "${tmp}/none.log" "${MARK_ROTATED}" 'healed')"

  # --- kpr_marker_flag -----------------------------------------------------
  # (13) The verdict reading, with the CRLF adb actually emits.
  printf "I/flutter ( 40): ${MARK_ROTATED} action=${EXPECTED_ROTATE_ACTION} healed=1\r\n" \
    > "${tmp}/flag.log"
  _eq_case "action flag parsed (CRLF)" "${EXPECTED_ROTATE_ACTION}" \
    "$(kpr_marker_flag "${tmp}/flag.log" "${MARK_ROTATED}" 'action')"

  # --- kpr_req_clock_seqs / kpr_jump_ok_seqs -------------------------------
  # (14) The drive RE-EMITS its request; a repeat is not a second request.
  _fixture_full "${tmp}/dedup.log"
  _eq_case "repeated REQ_CLOCK deduplicated to one seq" "1" \
    "$(kpr_req_clock_seqs "${tmp}/dedup.log" | tr '\n' ' ' | tr -d ' ')"

  # (15) An empty / absent servo log must yield NO applied seqs. A grep that
  #      matches nothing is how a guard becomes a silent no-op.
  : > "${tmp}/servo-empty.log"
  _eq_case "empty servo log reports no applied jumps" "" \
    "$(kpr_jump_ok_seqs "${tmp}/servo-empty.log")"
  _eq_case "missing servo log reports no applied jumps" "" \
    "$(kpr_jump_ok_seqs "${tmp}/servo-absent.log")"

  # (16) THE B8 FIXTURE, inherited: a record whose read-back drift is the FULL
  #      requested magnitude means `date` exited 0 and the clock never moved.
  #      It must never count as applied.
  printf '%s\n' \
    "seq=0 offset=-${BACKDATE_SECS} expected=1748000000 device=1754048000 drift=${BACKDATE_SECS} status=drift" \
    > "${tmp}/servo-drift.log"
  _eq_case "a full-magnitude drift is NOT an applied jump" "" \
    "$(kpr_jump_ok_seqs "${tmp}/servo-drift.log")"

  # --- kpr_run_oracle: THE HEALTHY APP -------------------------------------
  # (17) Must PASS. Without this, an oracle hard-coded to red would look
  #      correct on every negative fixture below.
  _fixture_full "${tmp}/ok.log"
  _fixture_servo "${tmp}/ok.servo"
  rc=0; kpr_run_oracle "${tmp}/ok.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "a fully-healthy capture PASSES" 0 "${rc}"

  # --- kpr_run_oracle: THE NEAR-MISSES -------------------------------------
  # (18) THE PRE-FIX CONDITION. Everything else is identical; the tick simply
  #      reported `alreadyHealthy` and the peer's re-fetch was unchanged. This
  #      is the state the repo shipped in, and the lane MUST go red on it.
  _fixture_full "${tmp}/notrotated.log" \
    "s/ROTATED action=${EXPECTED_ROTATE_ACTION} healed=1 probed=1/ROTATION_DECLINED action=alreadyHealthy/" \
    "s/SUPERSEDED .*/SUPERSEDE_FAILED reason=unchanged/"
  rc=0
  kpr_run_oracle "${tmp}/notrotated.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "a run in which NOTHING rotated is REPORTED" 1 "${rc}"
  _names_case "not-rotated finding names the pre-fix behaviour" "pre-fix"

  # (19) Rotated into a DIFFERENT `d`. The tick is happy, a peer sees new
  #      material — and the old, expiring package stays addressable next to it.
  _fixture_full "${tmp}/slot.log" \
    "s/SUPERSEDED .*/SUPERSEDE_FAILED reason=slot_changed/"
  rc=0; kpr_run_oracle "${tmp}/slot.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "rotation into a DIFFERENT d slot fails the lane" 1 "${rc}"
  _names_case "different-slot finding names the reuse MUST" "MUST"

  # (20) Published, acked by NOBODY. The action names the branch that RAN and
  #      is chosen before the write is attempted, so this is the shape in which
  #      a completed-looking rotation reaches no peer at all.
  _fixture_full "${tmp}/unacked.log" \
    "s/ROTATED action=${EXPECTED_ROTATE_ACTION} healed=1 probed=1/ROTATED action=${EXPECTED_ROTATE_ACTION} healed=0 probed=1/"
  rc=0; kpr_run_oracle "${tmp}/unacked.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "a rotation no relay acked fails the lane" 1 "${rc}"
  _names_case "unacked finding names the zero-heal shape" "zero heals"

  # (21) THE ADD SUCCEEDED AND DECRYPTION FAILED. The Welcome was accepted, so
  #      an "Add succeeded" check passes — and the group is unusable. This is
  #      the exact failure mode the brief singles out.
  _fixture_full "${tmp}/deadgroup.log" \
    "s/PEER_DECRYPT_MATCH .*/PEER_DECRYPT_DEAD/"
  rc=0
  kpr_run_oracle "${tmp}/deadgroup.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "an accepted Welcome with a dead group fails the lane" 1 "${rc}"
  _names_case "dead-group finding names the Add-succeeded blind spot" \
    "Add-succeeded"

  # (22) The heal RE-MINTED instead of republishing — the rotation clock would
  #      restart on every relay hiccup.
  _fixture_full "${tmp}/healrotated.log" \
    "s/HEAL_MATERIAL_STABLE .*/HEAL_MATERIAL_ROTATED/"
  rc=0
  kpr_run_oracle "${tmp}/healrotated.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "a heal that re-minted fails the lane" 1 "${rc}"

  # (22b) The heal RE-SIGNED the same package: a second event for one slot.
  _fixture_full "${tmp}/healresigned.log" \
    "s/HEAL_MATERIAL_STABLE .*/HEAL_EVENT_RESIGNED/"
  rc=0
  kpr_run_oracle "${tmp}/healresigned.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "a heal that re-signed the package fails the lane" 1 "${rc}"
  _names_case "re-signed finding names the second event" "two events"

  # (22c) THE PRE-CHANGE HEAL, which this oracle used to REQUIRE: identical
  #       material under a newer `created_at`. The drive now reports that
  #       shape as a re-sign, and a capture that still carries the old flag
  #       set — no `eventSame` — must not read as a heal either.
  _fixture_full "${tmp}/healoldshape.log" \
    "s/materialSame=true eventSame=true dSame=true/materialSame=true createdAtAdvanced=true dSame=true dCreatedAt=4/"
  rc=0
  kpr_run_oracle "${tmp}/healoldshape.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "a heal reported without eventSame fails the lane" 1 "${rc}"
  _names_case "old-shape heal finding names the missing flag" \
    "eventSame=<absent>"

  # (22d) The Welcome consumed the package and the tick left it up.
  _fixture_full "${tmp}/consumedkept.log" \
    "s/CONSUMED_REPLACED .*/CONSUMPTION_IGNORED reason=declined action=alreadyHealthy/"
  rc=0
  kpr_run_oracle "${tmp}/consumedkept.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "a consumed package the tick left published fails the lane" 1 "${rc}"
  _names_case "kept-consumed finding names the next inviter" "next inviter"

  # (22e) The tick published, and a peer still fetches the consumed package.
  _fixture_full "${tmp}/consumedsame.log" \
    "s/CONSUMED_REPLACED .*/CONSUMPTION_IGNORED reason=material_reused/"
  rc=0
  kpr_run_oracle "${tmp}/consumedsame.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "a consumed package still on offer fails the lane" 1 "${rc}"
  _names_case "still-on-offer finding says so" "still the one on offer"

  # (22f) Replaced into a DIFFERENT slot: the consumed one stays addressable.
  _fixture_full "${tmp}/consumedslot.log" \
    "s/CONSUMED_REPLACED .*/CONSUMPTION_IGNORED reason=slot_changed/"
  rc=0
  kpr_run_oracle "${tmp}/consumedslot.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "a replacement in a different d slot fails the lane" 1 "${rc}"

  # (22g) Replaced, acked by NOBODY — parsed, because `healed=0` carries
  #       the marker.
  _fixture_full "${tmp}/consumedunacked.log" \
    "s/CONSUMED_REPLACED action=${EXPECTED_REPLACE_ACTION} healed=2/CONSUMED_REPLACED action=${EXPECTED_REPLACE_ACTION} healed=0/"
  rc=0
  kpr_run_oracle "${tmp}/consumedunacked.log" "${tmp}/ok.servo" >/dev/null \
    || rc=1
  _case "a replacement no relay acked fails the lane" 1 "${rc}"
  _names_case "unacked-replacement finding says nobody received it" \
    "nobody received"

  # (22h) The drive never reached the consumption check at all.
  _fixture_full "${tmp}/noconsumption.log" "/CONSUMED_REPLACED/d"
  rc=0
  kpr_run_oracle "${tmp}/noconsumption.log" "${tmp}/ok.servo" >/dev/null \
    || rc=1
  _case "a capture with no consumption verdict fails the lane" 1 "${rc}"
  _names_case "missing-verdict finding says the drive never checked" \
    "never checked what"

  # (23) The Add itself was rejected — the headline defect.
  _fixture_full "${tmp}/addfail.log" \
    "s/WELCOME_ACCEPTED/WELCOME_FAILED/" \
    "s/PEER_DECRYPT_MATCH .*/PEER_DECRYPT_DEAD/"
  rc=0; kpr_run_oracle "${tmp}/addfail.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "an Add the inviter rejected fails the lane" 1 "${rc}"

  # --- kpr_run_oracle: THE VACUITY ROUTES ----------------------------------
  # (24) THE ROOT VACUITY. The pre-drive backdate never landed, so the package
  #      was minted seconds before it was asked whether it needed rotating.
  #      Every other marker is present and healthy.
  _fixture_servo "${tmp}/nobackdate.servo" \
    "s/^seq=${BACKDATE_SEQ} .*status=ok/seq=${BACKDATE_SEQ} offset=-${BACKDATE_SECS} expected=1748000000 device=1754048000 drift=${BACKDATE_SECS} status=drift/"
  rc=0
  kpr_run_oracle "${tmp}/ok.log" "${tmp}/nobackdate.servo" >/dev/null || rc=1
  _case "a backdate that never applied fails as vacuous" 1 "${rc}"
  _names_case "unapplied-backdate finding says vacuous" "vacuous"

  # (25) The drive asked for a clock change the servo never fulfilled.
  _fixture_servo "${tmp}/norestore.servo" "/^seq=1 /d"
  rc=0
  kpr_run_oracle "${tmp}/ok.log" "${tmp}/norestore.servo" >/dev/null || rc=1
  _case "an unfulfilled REQ_CLOCK fails the lane" 1 "${rc}"

  # (26) Nothing was ever published, so there is nothing to supersede.
  _fixture_full "${tmp}/nobaseline.log" \
    "s/BASELINE_MINTED onRelay=1/BASELINE_MINT_FAILED/"
  rc=0
  kpr_run_oracle "${tmp}/nobaseline.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "no baseline package fails as vacuous" 1 "${rc}"

  # (27) A peer never read the PRE-rotation package, so the lane cannot claim
  #      to have watched a transition rather than a fresh account.
  _fixture_full "${tmp}/nofetch.log" \
    "s/BASELINE_FETCHED .*/BASELINE_UNFETCHABLE/"
  rc=0; kpr_run_oracle "${tmp}/nofetch.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "no pre-rotation fetch fails the lane" 1 "${rc}"

  # (28) THE SILENT-VACUITY FIXTURE. Every marker present, every count right —
  #      but the material was only 12% through its lifetime, so whatever the
  #      tick did was not the 0.75 threshold firing. This is what a lane with a
  #      too-small backdate looks like, and it must NOT be green.
  _fixture_full "${tmp}/tooyoung.log" \
    "s/elapsedPct=83 ageDays=70/elapsedPct=12 ageDays=10/"
  rc=0
  kpr_run_oracle "${tmp}/tooyoung.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "material below the 75% point fails the lane" 1 "${rc}"

  # (29) …and its twin at the other boundary: EXPIRED material re-mints through
  #      the not-current branch, not the threshold branch.
  _fixture_full "${tmp}/expired.log" \
    "s/elapsedPct=83 ageDays=70/elapsedPct=118 ageDays=99/"
  rc=0; kpr_run_oracle "${tmp}/expired.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "EXPIRED material fails the lane" 1 "${rc}"

  # (30) The wrong rotate branch: `rotatedUnreadableLifetime` proves the reader
  #      broke, not that the threshold works.
  _fixture_full "${tmp}/unreadable.log" \
    "s/action=${EXPECTED_ROTATE_ACTION} healed=1 probed=1/action=rotatedUnreadableLifetime healed=1 probed=1/"
  rc=0
  kpr_run_oracle "${tmp}/unreadable.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "rotation via the unreadable-lifetime branch fails the lane" 1 "${rc}"

  # (31) A truncated capture (the drive died) must say so FIRST, so its
  #      downstream absences are not misread as product defects.
  printf '%s\n' \
    "I/flutter ( 40): ${MARK_BASELINE_MINTED} onRelay=1" \
    "I/flutter ( 40): ${MARK_REQ_CLOCK} 1 0" \
    > "${tmp}/truncated.log"
  rc=0
  kpr_run_oracle "${tmp}/truncated.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "truncated capture fails the lane" 1 "${rc}"
  rc=0; [[ "${KPR_FINDINGS[0]:-}" == *"${MARK_COMPLETE}"* ]] || rc=1
  _case "truncated capture reports the drive FIRST" 0 "${rc}"

  # (32) An EMPTY log proves nothing. It must read as "every checkpoint
  #      missing", never as "nothing wrong here".
  : > "${tmp}/empty.log"
  rc=0; kpr_run_oracle "${tmp}/empty.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "empty capture fails the lane" 1 "${rc}"

  # (33) A missing capture likewise.
  rc=0; kpr_run_oracle "${tmp}/absent.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "missing capture fails the lane" 1 "${rc}"

  # --- state restoration ---------------------------------------------------
  # (34) THE STATE-RESTORE FIXTURE. Phase 2 pins `auto_time`/`auto_time_zone`
  #      to 0 so NITZ/NTP cannot undo the backdate. Restoring the clock VALUE
  #      does not undo that pin, and a leaked pin leaves the device the
  #      failure diagnostics read with a clock that can never re-synchronise.
  local self restore_list restore_rc=0 g
  self="${BASH_SOURCE[0]}"
  restore_list="$(auto_time_restore_cmds)"
  for g in auto_time auto_time_zone; do
    grep -qE "^adb -s .*settings put global ${g} 0" "${self}" || restore_rc=1
    [[ "${restore_list}" == *"settings put global ${g} 1"* ]] || restore_rc=1
  done
  # Matched against captures, here and in (38)/(48), never piped: a `grep -q`
  # that stops early SIGPIPEs a writer with text left to send, and pipefail
  # reads that 141 as a miss once the text outgrows one pipe write.
  grep -qE '^[[:space:]]+restore_auto_time_pin$' \
    <<<"$(sed -n '/^cleanup()/,/^}/p' "${self}")" || restore_rc=1
  _case "every pinned clock global is applied AND restored by cleanup()" 0 \
    "${restore_rc}"

  # (35) THE MIRROR. Every marker above must exist VERBATIM in the drive
  #      target, and every marker the drive target declares must exist above.
  #
  #      This is the one invariant nothing else can catch. Sibling lanes carry
  #      it as a comment ("change both together"), and a rename on one side
  #      alone does not fail anything: the drive still passes, the shell still
  #      finds no marker, and the oracle reports a product defect that is
  #      really a typo. Checking BOTH directions matters — a marker added to
  #      the target and not here is evidence the oracle silently ignores.
  local target_file mirror_rc=0 m
  target_file="${SCRIPT_DIR}/../../../haven/integration_test/kp_rotation_wire_test.dart"
  local -a all_marks=(
    "${MARK_REQ_CLOCK}" "${MARK_BASELINE_MINTED}"
    "${MARK_BASELINE_MINT_FAILED}" "${MARK_CLOCK_RESTORED}"
    "${MARK_CLOCK_RESTORE_TIMEOUT}" "${MARK_BASELINE_FETCHED}"
    "${MARK_BASELINE_UNFETCHABLE}" "${MARK_ROTATED}"
    "${MARK_ROTATION_DECLINED}" "${MARK_SUPERSEDED}"
    "${MARK_SUPERSEDE_FAILED}" "${MARK_WELCOME_ACCEPTED}"
    "${MARK_WELCOME_FAILED}" "${MARK_PEER_DECRYPT_MATCH}"
    "${MARK_PEER_DECRYPT_DEAD}" "${MARK_HEAL_TARGET_ADDED}"
    "${MARK_HEALED}" "${MARK_HEAL_DECLINED}"
    "${MARK_HEAL_MATERIAL_STABLE}" "${MARK_HEAL_MATERIAL_ROTATED}"
    "${MARK_HEAL_EVENT_RESIGNED}" "${MARK_CONSUMED_REPLACED}"
    "${MARK_CONSUMPTION_IGNORED}" "${MARK_COMPLETE}"
  )
  if [[ ! -f "${target_file}" ]]; then
    printf '  \033[1;31mFAIL\033[0m drive target not found at %s\n' \
      "${target_file}" >&2
    mirror_rc=1
  else
    for m in "${all_marks[@]}"; do
      if ! grep -qF -- "'${m}'" "${target_file}"; then
        printf '  \033[1;31mFAIL\033[0m the shell matches "%s" but the drive target never declares it\n' \
          "${m}" >&2
        mirror_rc=1
      fi
    done
    while IFS= read -r m; do
      [[ -n "${m}" ]] || continue
      if [[ " ${all_marks[*]} " != *" ${m} "* ]]; then
        printf '  \033[1;31mFAIL\033[0m the drive target declares "%s" and this oracle never reads it\n' \
          "${m}" >&2
        mirror_rc=1
      fi
    done < <(grep -oE "'\[kpr\] [A-Z_]+'" "${target_file}" | tr -d "'" \
               | sort -u)
  fi
  _case "markers mirror the drive target in BOTH directions" 0 "${mirror_rc}"

  # (36) The drive-log failure predicate this lane leans on is exercised by its
  #      own self-test; assert only that sourcing worked, so a refactor that
  #      drops the `source` fails here rather than at 3am.
  rc=0; declare -F drive_log_reports_test_failure >/dev/null || rc=1
  _case "drive-log failure predicate is in scope" 0 "${rc}"

  # --- the one-network guest -----------------------------------------------
  # (37) THE WI-FI READ-BACK. `svc wifi disable` exits 0 whether or not it took
  #      effect, so this predicate is the only thing between a real disable and
  #      a silent no-op. `null` (the platform holds no opinion) and adb noise
  #      must NEVER read as off: those are exactly the cases where the second
  #      network is still up and the clock restore can still flip the default.
  local wifi_pred_rc=0
  wifi_is_off '0' || wifi_pred_rc=1
  wifi_is_off "$(printf '0\r\n')" || wifi_pred_rc=1
  ! wifi_is_off '1' || wifi_pred_rc=1
  ! wifi_is_off 'null' || wifi_pred_rc=1
  ! wifi_is_off '' || wifi_pred_rc=1
  ! wifi_is_off 'adb: device offline' || wifi_pred_rc=1
  _case "only an unambiguous 0 reads as Wi-Fi OFF" 0 "${wifi_pred_rc}"

  # (37b) THE CELLULAR QUESTION phase 2 asks before the disable, on the shared
  #       predicate. CI run 41322563075's table — cellular never registered,
  #       wlan0 the only route — covers the relay but is NOT a route outside
  #       Wi-Fi, so disabling would leave no network; the settled eth0
  #       10.0.0.0/8 table is one.
  local rt_hdr=$'Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT'
  local rt_wlan=$'wlan0\t0002000A\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0'
  local rt_eth=$'eth0\t0000000A\t00000000\t0001\t0\t0\t0\t000000FF\t0\t0\t0'
  rc=0; guest_can_route_to "${rt_hdr}"$'\n'"${rt_wlan}" 10.0.2.2 'wlan*' || rc=$?
  _case "a wlan0-only table (run 41322563075) is NOT a route outside Wi-Fi" 1 "${rc}"
  rc=0
  guest_can_route_to "${rt_hdr}"$'\n'"${rt_eth}"$'\n'"${rt_wlan}" 10.0.2.2 'wlan*' || rc=$?
  _case "an eth0 10.0.0.0/8 route IS a route outside Wi-Fi" 0 "${rc}"

  # (38) THE WI-FI STATE-RESTORE FIXTURE, twin of (34). Phase 2 may turn the
  #      radio off, and the failure diagnostics read the device after it, so
  #      the disable needs a matching re-enable that cleanup() actually issues.
  #      Checked against the script's own text because nothing else fails when
  #      one half of the pair is deleted. And the disable is the one run
  #      41322563075 made unconditionally: read through the install library's
  #      lexer, so a comment or message naming it is not a call, it runs once,
  #      directly behind the cellular check that excludes Wi-Fi.
  local wifi_rc=0 disable_line wifi_disables cell_line
  disable_line='      adb -s "${DEVICE}" shell svc wifi disable >/dev/null 2>&1 || true'
  grep -qE 'svc wifi enable' \
    <<<"$(sed -n '/^restore_wifi_radio()/,/^}/p' "${self}")" || wifi_rc=1
  grep -qE '^[[:space:]]+restore_wifi_radio$' \
    <<<"$(sed -n '/^cleanup()/,/^}/p' "${self}")" || wifi_rc=1
  _case "the Wi-Fi radio is restored by cleanup()" 0 "${wifi_rc}"
  wifi_rc=0
  wifi_disables="$(_app_install_code "${self}" | cut -f2 \
                     | grep -cE 'svc[[:space:]]+wifi[[:space:]]+disable' || true)"
  cell_line="$(grep -B2 -xF "${disable_line}" "${self}" | sed -n 1p)"
  (( wifi_disables == 1 )) || wifi_rc=1
  [[ "$(grep -A1 -xF '      cellular=1' "${self}" | sed -n 2p)" == "${disable_line}" ]] \
    || wifi_rc=1
  [[ "${cell_line}" == "    if guest_can_route_to \"\$(guest_route_table)\" \"\${RELAY_HOST_IP}\" 'wlan*'; then" ]] \
    || wifi_rc=1
  _case "Wi-Fi is disabled once, only behind a route outside Wi-Fi" 0 "${wifi_rc}"

  # (39) THE HANDOVER COUNTER. Counts default-network switches only AFTER the
  #      restore marker: the guest legitimately settles its default while the
  #      app is still starting, and counting that would make the diagnostic cry
  #      wolf on every healthy run. A counter that silently returns 0 would let
  #      the next occurrence of run 31868809387's failure be misread as a
  #      KeyPackage defect all over again.
  printf '%s\n' \
    'D ConnectivityService: Switching to new default network for: uid 0' \
    "I/flutter ( 40): ${MARK_CLOCK_RESTORED} jumpedSecs=6047999" \
    'D ConnectivityService: Switching to new default network for: uid 1' \
    'I netd    : networkSetDefault(100)' \
    'D ConnectivityService: Switching to new default network for: uid 2' \
    > "${tmp}/handover.log"
  _eq_case "handovers counted only AFTER the clock restore" "2" \
    "$(kpr_default_network_handovers "${tmp}/handover.log")"
  printf '%s\n' \
    'D ConnectivityService: Switching to new default network for: uid 0' \
    > "${tmp}/handover-preonly.log"
  _eq_case "a handover BEFORE the restore is not counted" "0" \
    "$(kpr_default_network_handovers "${tmp}/handover-preonly.log")"
  _eq_case "a missing capture reports no handovers" "0" \
    "$(kpr_default_network_handovers "${tmp}/handover-absent.log")"
  _eq_case "a healthy capture reports no handovers" "0" \
    "$(kpr_default_network_handovers "${tmp}/ok.log")"

  # --- THE CLOCK SERVO ITSELF ----------------------------------------------
  #
  # CI run 32622119290 is why these exist. The servo set the guest clock (the
  # app printed CLOCK_RESTORED, Android broadcast TIME_SET), then its adb
  # READ-BACK failed; under `set -Eeuo pipefail` that killed the servo subshell
  # between the change and the record, and the lane died reporting an empty
  # servo record for a jump that had actually happened. Every fixture below
  # fails on the pre-fix code.

  # (40) A failed read-back is RECORDED as `status=error`, not fatal. The whole
  #      point: `apply_clock_offset` already has a branch for an unreadable
  #      device clock, and nothing may skip it.
  local jump="${tmp}/servo-unit.log"
  local DEVICE='emulator-selftest'
  local JUMP_LOG="${jump}"
  local SERVO_MAX_ATTEMPTS=3
  local SERVO_POLL_SECS=0
  # Stub for the two `adb` calls the function makes, keyed on the last
  # argument so the SET and the READ-BACK can differ. Shadows the binary by
  # name; the self-test exits before any real device work.
  #
  # The two shapes are distinguishable BY ARGUMENT and every other call lands
  # in a LEDGER that (43b) asserts is empty — a file, not a stderr line,
  # because `apply_clock_offset` discards the output of its device calls, so a
  # "loud" catch-all would be heard by nobody.
  local stub_readback_rc=0 stub_readback_out='' stub_set_rc=0
  local adb_ledger="${tmp}/adb-unexpected.log"
  : > "${adb_ledger}"
  adb() {
    local last="${*: -1}"
    case "${last}" in
      '+%s')      printf '%s\n' "${stub_readback_out}"; return "${stub_readback_rc}" ;;
      'date -u '*) return "${stub_set_rc}" ;;
      *)          echo "adb $*" >> "${adb_ledger}"; return 127 ;;
    esac
  }

  # Invoked exactly as the SERVO invokes it: a background job, waited on.
  # That detail is the fixture, not decoration. Bash suppresses errexit for the
  # whole body of a function called in an exempt context (`f || rc=$?`,
  # `if ! f`), so a fixture written that way cannot observe an abort AT ALL and
  # would pass against the very code that broke this lane. A background job is
  # not an exempt context, and the servo is a background job.
  local _apply_rc=0
  _apply_bg() { # _apply_bg <seq>
    ( apply_clock_offset "$1" 0 ) >/dev/null &
    local pid=$!
    _apply_rc=0
    wait "${pid}" || _apply_rc=$?
  }

  : > "${jump}"
  stub_readback_rc=1; stub_readback_out=''; stub_set_rc=0
  _apply_bg 7
  _case "a failed read-back does NOT abort apply_clock_offset" 0 "${_apply_rc}"
  _eq_case "…and the attempt is recorded as status=error" "1" \
    "$(grep -acE '^seq=7 .*status=error' "${jump}" || true)"

  # (41) A read-back that succeeds but returns nothing is the same case. `adb`
  #      exiting 0 with empty output is what a half-open transport looks like.
  : > "${jump}"
  stub_readback_rc=0; stub_readback_out=''
  _apply_bg 8
  _case "an EMPTY read-back does not abort either" 0 "${_apply_rc}"
  _eq_case "…and is recorded as status=error" "1" \
    "$(grep -acE '^seq=8 .*status=error' "${jump}" || true)"

  # (42) The healthy path still produces exactly the record the oracle keys on.
  #      Without this the two above could be satisfied by a function that
  #      always writes `status=error`.
  : > "${jump}"
  stub_readback_rc=0; stub_readback_out="$(date -u +%s)"
  _apply_bg 9
  _case "a healthy read-back returns cleanly" 0 "${_apply_rc}"
  _eq_case "…and records status=ok" " 9 " \
    " $(kpr_jump_ok_seqs "${jump}" | tr '\n' ' ')"

  # (43) A `date` SET that the device refuses is recorded too — the pre-existing
  #      promise, re-pinned because the read-back rework touches the same
  #      status variable.
  : > "${jump}"
  stub_set_rc=1; stub_readback_rc=0; stub_readback_out="$(date -u +%s)"
  _apply_bg 10
  _case 'a refused date-set does not abort' 0 "${_apply_rc}"
  _eq_case "…and is recorded as status=error" "1" \
    "$(grep -acE '^seq=10 .*status=error' "${jump}" || true)"
  stub_set_rc=0

  # (43b) Across (40)-(43), the function made NO device call but the set and
  #       its read-back. CI run 34488512808: a TIME_SET `am broadcast` between
  #       the two blocked for 15 s while every receiver ran, and the drive
  #       finished before the record was written. Placed after the record
  #       instead, the same call would hold the servo — and so `stop_servo` and
  #       the oracle behind it — just as long, which is why this pins the whole
  #       function, not one ordering.
  _eq_case "apply_clock_offset makes no device call beyond the set and its read-back" \
    "" "$(cat "${adb_ledger}")"
  unset -f adb

  # (44) The attempt LEDGER the retry bound reads.
  printf '%s\n' \
    'seq=4 offset=0 expected=1 device=0 drift=1 status=error' \
    'seq=4 offset=0 expected=1 device=1 drift=0 status=ok' \
    'seq=5 offset=0 expected=1 device=1 drift=0 status=ok' \
    > "${tmp}/ledger.log"
  _eq_case "attempts are counted per seq" "2" \
    "$(kpr_jump_attempts "${tmp}/ledger.log" 4)"
  _eq_case "a seq with one attempt counts 1" "1" \
    "$(kpr_jump_attempts "${tmp}/ledger.log" 5)"
  _eq_case "an unseen seq counts 0" "0" \
    "$(kpr_jump_attempts "${tmp}/ledger.log" 6)"
  _eq_case "a missing ledger counts 0" "0" \
    "$(kpr_jump_attempts "${tmp}/ledger-absent.log" 4)"

  # (45) THE RETRY. A first attempt that failed is tried AGAIN, and the servo
  #      stops asking as soon as one attempt is vouched for. On the pre-fix
  #      code the request was retired on the first attempt, so this reads 1.
  #
  #      Driven entirely by stubs in a SUBSHELL: `kpr_req_clock_seqs` decides
  #      how many polls the loop gets and then stops it, so the fixture has no
  #      sleep, no wall-clock dependence and no way to hang.
  _servo_fixture() { # _servo_fixture <name> <outcome> <poll-budget> -> calls
    local name="$1" outcome="$2" budget="$3"
    local dir="${tmp}/servo-${name}"
    mkdir -p "${dir}"
    (
      SERVO_STOP="${dir}/.stop"
      JUMP_LOG="${dir}/jumps.log"
      LOGCAT_FILE="${dir}/logcat.log"
      SERVO_POLL_SECS=0
      SERVO_MAX_ATTEMPTS=3
      : > "${JUMP_LOG}"
      : > "${dir}/polls"
      : > "${dir}/calls"
      # The poll counter is FILE-backed on purpose: `clock_servo` reads this
      # through `mapfile < <(…)`, i.e. inside a process substitution, so a
      # shell variable incremented here would be discarded in the child and
      # the fixture would loop forever.
      kpr_req_clock_seqs() {
        echo p >> "${dir}/polls"
        if (( $(wc -l < "${dir}/polls") > budget )); then
          touch "${SERVO_STOP}"
          return 0
        fi
        echo 1
      }
      apply_clock_offset() {
        local n
        n="$(kpr_jump_attempts "${JUMP_LOG}" "$1")"
        echo c >> "${dir}/calls"
        # `ok` on the attempt the caller named; `error` on every other.
        if [[ "${outcome}" == "ok-on-$(( n + 1 ))" ]]; then
          echo "seq=$1 offset=0 expected=1 device=1 drift=0 status=ok" >> "${JUMP_LOG}"
        else
          echo "seq=$1 offset=0 expected=1 device=0 drift=9 status=error" >> "${JUMP_LOG}"
        fi
      }
      clock_servo
    )
    wc -l < "${dir}/calls" | tr -d ' '
  }

  _eq_case "a failed attempt is RETRIED and stops once one is ok" "2" \
    "$(_servo_fixture retry ok-on-2 10)"

  # (46) …and the retry is BOUNDED. Ten polls, every attempt failing: the servo
  #      must give up at SERVO_MAX_ATTEMPTS and let the recorded failure reach
  #      the oracle, rather than reset the device clock ten times.
  _eq_case "retries stop at SERVO_MAX_ATTEMPTS" "3" \
    "$(_servo_fixture bounded never 10)"

  # (47) A servo that stops WITHOUT being asked leaves an epitaph, and one that
  #      was asked leaves none. Without the first, a dead servo is indis-
  #      tinguishable from a device that refused the clock — which is exactly
  #      how run 32622119290 read.
  local epi="${tmp}/epitaph"
  mkdir -p "${epi}"
  (
    SERVO_STOP="${epi}/.stop"
    JUMP_LOG="${epi}/jumps.log"
    : > "${JUMP_LOG}"
    servo_epitaph
  ) 2>/dev/null
  rc=0; kpr_servo_died "${epi}/jumps.log" || rc=1
  _case "an unrequested servo stop leaves an epitaph" 0 "${rc}"
  (
    SERVO_STOP="${epi}/.stop"
    JUMP_LOG="${epi}/ordered.log"
    : > "${JUMP_LOG}"
    touch "${SERVO_STOP}"
    servo_epitaph
  ) 2>/dev/null
  rc=0; kpr_servo_died "${epi}/ordered.log" || rc=1
  _case "an ORDERED servo stop leaves none" 1 "${rc}"

  # (48) THE WIRING, twin of (34)/(38). Nothing above fails if the servo is
  #      launched WITHOUT its epitaph trap — `servo_epitaph` would simply never
  #      run, and the lane would be back to the silence run 32622119290 died
  #      on. Checked against the script's own text, comments excluded, because
  #      the launch happens once in the real run and never in a fixture.
  local epitaph_rc=0
  grep -qE "^\( *trap - EXIT; *trap 'servo_epitaph' EXIT; *clock_servo *\) *&\$" \
    <<<"$(grep -vE '^[[:space:]]*#' "${self}")" || epitaph_rc=1
  _case "the servo is launched under its epitaph trap" 0 "${epitaph_rc}"

  # (49) The epitaph is INERT to both servo-log parsers: it must add no applied
  #      seq and answer no `kpr_jump_record` query, or it would silently
  #      satisfy the very checks it exists to explain.
  _fixture_servo "${tmp}/withepitaph.servo"
  cat "${epi}/jumps.log" >> "${tmp}/withepitaph.servo"
  _eq_case "an epitaph adds no applied seq" \
    "$(kpr_jump_ok_seqs "${tmp}/ok.servo" | tr '\n' ' ')" \
    "$(kpr_jump_ok_seqs "${tmp}/withepitaph.servo" | tr '\n' ' ')"

  # (50) …and the ORACLE names it, so the next occurrence reads as a harness
  #      failure instead of a device that refused the clock.
  _fixture_servo "${tmp}/died.servo" "/^seq=1 /d"
  cat "${epi}/jumps.log" >> "${tmp}/died.servo"
  rc=0; kpr_run_oracle "${tmp}/ok.log" "${tmp}/died.servo" >/dev/null || rc=1
  _case "a dead servo fails the lane" 1 "${rc}"
  _names_case "dead-servo finding says HARNESS" "HARNESS"
  # …and does NOT cry wolf on a healthy run.
  rc=0; kpr_run_oracle "${tmp}/ok.log" "${tmp}/ok.servo" >/dev/null || rc=1
  _case "a healthy run reports no dead servo" 0 "${rc}"

  # --- THE STOP --------------------------------------------------------------
  #
  # CI run 34488512808 is why these exist. The drive finished while the servo
  # was still inside an attempt whose clock change the app had already seen;
  # the orchestrator touched the stop file and read the record at once, so the
  # change read as never applied (''), and cleanup's kill ended the servo under
  # an ordered stop, which leaves no epitaph.

  # (51) BOTH DIRECTIONS, one scenario. The attempt is held open on a FIFO —
  #      the stand-in for the adb call the real one was stuck in — and is
  #      released only by a `wait` on the SERVO's own PID; any other `wait`
  #      (bare, or on the wrong job) is refused, as it would be useless in the
  #      real flow. So the outcome is decided by the stop alone, with no sleep
  #      and no race: a stop that merely SIGNALS reads the record while the
  #      attempt is provably still open (the failure, reproduced), and
  #      `stop_servo` cannot return before the servo has written it and exited.
  #
  #      Legitimately the servo polls exactly ONCE — it is blocked from then
  #      until the stop file already exists — so a poll budget converts a stop
  #      that waits WITHOUT signalling (which in the real flow would wait for a
  #      servo that never exits) into a marked failure instead of a hang.
  _signal_only_stop() { touch "${SERVO_STOP}"; }
  _stop_fixture() { # _stop_fixture <stop-fn> -> the seqs the oracle would read
    local dir="${tmp}/stop$1"
    mkdir -p "${dir}"
    (
      SERVO_STOP="${dir}/.stop"
      JUMP_LOG="${dir}/jumps.log"
      LOGCAT_FILE="${dir}/logcat.log"
      SERVO_POLL_SECS=0
      : > "${JUMP_LOG}"
      : > "${dir}/polls"
      mkfifo "${dir}/entered" "${dir}/gate"
      # File-backed for the reason `_servo_fixture` gives: this runs inside a
      # process substitution, so a shell counter would never advance.
      kpr_req_clock_seqs() {
        echo p >> "${dir}/polls"
        if (( $(wc -l < "${dir}/polls") > 3 )); then
          touch "${SERVO_STOP}" "${dir}/never-stopped"
          return 0
        fi
        echo 1
      }
      apply_clock_offset() {
        printf 'in\n' > "${dir}/entered"
        read -r _ < "${dir}/gate"
        echo "seq=$1 offset=0 expected=1 device=1 drift=0 status=ok" >> "${JUMP_LOG}"
      }
      ( trap - EXIT; trap 'servo_epitaph' EXIT; clock_servo ) >/dev/null &
      SERVO_PID=$!
      read -r _ < "${dir}/entered"
      # Defined only now, after the fork, so the servo itself never sees it.
      wait() {
        [[ "$*" == "${SERVO_PID}" ]] || return 127
        printf 'go\n' > "${dir}/gate"
        builtin wait "$@"
      }
      "$1"
      kpr_jump_ok_seqs "${JUMP_LOG}" | tr '\n' ' '
      # A stop that did not wait left the servo blocked; end it as cleanup()
      # does, so the fixture leaves nothing running.
      if kill -0 "${SERVO_PID}" 2>/dev/null; then
        kill "${SERVO_PID}" 2>/dev/null || true
        builtin wait "${SERVO_PID}" 2>/dev/null || true
      fi
      if [[ -f "${dir}/never-stopped" ]]; then
        printf 'never-stopped'
      fi
    )
  }
  _eq_case "a stop that only SIGNALS reads an in-flight change as never applied" \
    "" "$(_stop_fixture _signal_only_stop)"
  _eq_case "stop_servo waits, so the in-flight change is recorded first" \
    "1 " "$(_stop_fixture stop_servo)"

  # (52) THE WIRING, twin of (48). Nothing in (51) fails if the orchestrator
  #      goes back to touching the stop file and reading the record at once,
  #      which is exactly the sequence run 34488512808 died on — nor if the
  #      launch stops recording the servo's PID, which turns `stop_servo`'s
  #      `wait ""` into a swallowed error and the lane back into that race.
  local stop_at oracle_at launch_at stop_wiring_rc=0
  stop_at="$(grep -m1 -nE '^stop_servo$' "${self}" | cut -d: -f1 || true)"
  oracle_at="$(grep -m1 -nE '^if ! kpr_run_oracle ' "${self}" | cut -d: -f1 || true)"
  if [[ -z "${stop_at}" || -z "${oracle_at}" ]] || (( stop_at > oracle_at )); then
    stop_wiring_rc=1
  fi
  if grep -qE '^touch "\$\{SERVO_STOP\}"' "${self}"; then
    stop_wiring_rc=1
  fi
  launch_at="$(grep -m1 -nE "^\( *trap - EXIT; *trap 'servo_epitaph' EXIT; *clock_servo *\) *&\$" \
    "${self}" | cut -d: -f1 || true)"
  if [[ -z "${launch_at}" ]] \
     || [[ "$(sed -n "$(( launch_at + 1 ))p" "${self}")" != 'SERVO_PID=$!' ]]; then
    stop_wiring_rc=1
  fi
  _case "the servo is stopped AND waited for before the oracle reads its record" \
    0 "${stop_wiring_rc}"

  # (53) THE FAILURE DUMP SHOWS WHAT IT DUMPS. Redirections bind left to right,
  #      so `2>/dev/null >&2` points stdout at /dev/null as well: in run
  #      34488512808 `fail()` printed an EMPTY "clock servo records" section
  #      over a record that held the seq=0 line, and an empty device clock —
  #      hiding the one file this triage needed. Comments excluded; counted
  #      rather than `grep -q`'d, so no early exit can SIGPIPE the pipeline.
  _eq_case "no dump sends its own output to /dev/null (redirect order)" "0" \
    "$(grep -vE '^[[:space:]]*#' "${self}" \
         | grep -cE '2>[[:space:]]*/dev/null[[:space:]]*1?>&2' || true)"


  # --- log-privacy gate wiring ---------------------------------------------
  # Source pins in the shape of run-single-avd-scenario.sh's (9b): the gate
  # is what stands between a captured log and the job log, so its position is
  # read from this file's own lines, never trusted. Continuation lines are
  # joined and comments dropped, so a call that spans lines is one line here;
  # literals are counted at column 0 (`index == 1`) or inside the function
  # that holds them, where the real call sits and a fixture's own text does
  # not.
  local self="${BASH_SOURCE[0]}" joined gate_at cat_at
  joined="$(sed -e ':a' -e '/\\$/N; s/\\\n//; ta' "${self}" | grep -vE '^[[:space:]]*#')"
  gate_at="$(grep -nE '^logscan_gate host /tmp/haven-soak/needles' <<<"${joined}" \
    | cut -d: -f1 | head -n 1 || true)"
  cat_at="$(grep -nE '^[[:space:]]*cat "\$\{(DRIVE_LOG|LOGCAT_FILE)\}"' <<<"${joined}" | cut -d: -f1 | head -n 1 || true)"
  rc=0
  [[ -n "${gate_at}" && -n "${cat_at}" ]] && (( gate_at < cat_at )) || rc=1
  _case "the drive log is echoed only after the log-privacy gate" 0 "${rc}"
  _eq_case "…and exactly once" "1" "$(grep -cE '^[[:space:]]*cat "\$\{(DRIVE_LOG|LOGCAT_FILE)\}"' <<<"${joined}" || true)"
  local gate_lit='logscan_gate host /tmp/haven-soak/needles --   --sink "logcat=${LOGCAT_FILE}" --sink "drive=${DRIVE_LOG}"   --report "${LOGSCAN_REPORTS}/gate.ndjson" || LOGSCAN_GATE_RC=$?'
  _eq_case "the gate names the logcat, the drive log" "1" \
    "$(awk -v lit="${gate_lit}" \
         'index($0, lit) == 1 { n++ } END { print n + 0 }' <<<"${joined}")"
  local trap_body dump_at scan_at exit_at
  trap_body="$(sed -n '/^cleanup() {/,/^}/p' <<<"${joined}")"
  dump_at="$(grep -nF 'docker logs "${R2_CONTAINER}" > "${LOG_DIR}/strfry2.final.log"' <<<"${trap_body}" | cut -d: -f1 | head -n 1 || true)"
  scan_at="$(grep -nF 'logscan_gate_dir host /tmp/haven-soak/needles "${LOG_DIR}" "${LOGSCAN_REPORTS}/exit.ndjson"     || scan_rc=$?' <<<"${trap_body}" \
    | cut -d: -f1 | head -n 1 || true)"
  exit_at="$(grep -nF 'exit "${rc}"' <<<"${trap_body}" | cut -d: -f1 | head -n 1 || true)"
  rc=0
  [[ -n "${dump_at}" && -n "${scan_at}" && -n "${exit_at}" ]] \
    && (( dump_at < scan_at && scan_at < exit_at )) || rc=1
  _case "the EXIT trap gates the whole log directory after the relay dump" 0 "${rc}"
  local floor='scan-logs-for-'
  floor+='secrets.sh'
  _eq_case "no soft scanner gate" "0" \
    "$(grep -cE 'if[[:space:]]+\[\[[[:space:]]+-x[[:space:]]' <<<"${joined}" || true)"
  _eq_case "no bare key-material floor call" "0" "$(grep -cF "${floor}" <<<"${joined}" || true)"
  rc=0; declare -f logscan_gate | grep -q 'HAVEN_LOGSCAN' || rc=1
  _case "the HAVEN_LOGSCAN arm exists in the sourced gate" 0 "${rc}"
  # The lane's floors reach the manifest only if the pre-seal runs before any
  # gate does: the host profile reuses whatever manifest is at the out path, so
  # a pre-seal moved below the EXIT trap would leave the policy defaults sealed
  # and the floors silently inoperative.
  local seal_at trap_at
  seal_at="$(grep -n -m1 '^logscan_seal host /tmp/haven-soak/needles "${SEAL_EXTRA\[@\]}" || seal_rc=$?$' "${self}" \
    | cut -d: -f1 || true)"
  trap_at="$(grep -n -m1 '^trap cleanup EXIT$' "${self}" | cut -d: -f1 || true)"
  rc=0
  [[ -n "${seal_at}" && -n "${trap_at}" ]] && (( seal_at < trap_at )) || rc=1
  _case "the manifest is sealed once before the EXIT trap is armed" 0 "${rc}"
  _eq_case "…with this lane's drive and relay floors" "1" \
    "$(grep -cE '^readonly -a SEAL_EXTRA=\(--floor drive=8 --floor relay=7\)$' "${self}" || true)"
  # …and that drive floor stays derived from what `flutter drive` prints on the
  # HOST rather than from a transcript's length. The fixture is this lane's
  # host-printed skeleton interleaved with forwarded device chatter, exactly as
  # a real capture is: the floor may not exceed the skeleton, and a number
  # measured from a whole transcript (43 was half of one) must be rejected by
  # the same check. Without this, the next red lane gets re-pinned from a
  # length again — which is how a COMPLETE capture was reddened in CI run
  # 35464818348.
  local host_printed_re printed drive_floor
  host_printed_re='^(Installing |VMServiceFlutterDriver: |All tests passed\.|Failure Details:)'
  printf '%s\n' \
    'Installing /tmp/integration-apks/kp_rotation_wire_test.apk...      4.7s' \
    'I/Choreographer( 4866): Skipped 165 frames!' \
    'VMServiceFlutterDriver: Connecting to Flutter application at <endpoint>' \
    'VMServiceFlutterDriver: Isolate found with number: <n>' \
    'VMServiceFlutterDriver: Isolate <n> is runnable.' \
    'VMServiceFlutterDriver: Isolate is paused at start.' \
    'VMServiceFlutterDriver: Attempting to resume isolate' \
    'VMServiceFlutterDriver: Connected to Flutter application.' \
    'I/flutter ( 4866): 00:00 +0: KPR: a rotated KeyPackage is usable' \
    'I/flutter ( 4866): 00:10 +2: All tests passed!' \
    'All tests passed.' > "${tmp}/host-printed.drive.log"
  printed="$(grep -cE "${host_printed_re}" "${tmp}/host-printed.drive.log" || true)"
  _eq_case "the fixture carries this lane's 8-line host-printed skeleton" "8" \
    "${printed}"
  drive_floor="$(sed -n -E 's/^readonly -a SEAL_EXTRA=\(.*--floor drive=([0-9]+).*/\1/p' "${self}")"
  rc=1
  [[ -n "${drive_floor}" ]] && (( drive_floor >= 1 && drive_floor <= printed )) && rc=0
  _case "…and the sealed drive floor stays within it" 0 "${rc}"

  if (( checked != SELF_TEST_ASSERTIONS )); then
    printf '  \033[1;31mFAIL\033[0m ran %s assertion(s), expected exactly %s — an assertion was added or deleted without updating SELF_TEST_ASSERTIONS\n' \
      "${checked}" "${SELF_TEST_ASSERTIONS}" >&2
    fails=1
  fi
  if (( fails )); then
    echo "run-kp-rotation.sh --self-test: FAILURES (see above)" >&2
    return 1
  fi
  echo "run-kp-rotation.sh --self-test: ${checked} assertions passed"
  return 0
}

if [[ "${1:-}" == "--self-test" ]]; then
  run_self_test
  exit $?
fi

# ---------------------------------------------------------------------------
# Config
# ---------------------------------------------------------------------------
readonly DEVICE="emulator-5554"
readonly DRIVER_FILE="test_driver/integration_test.dart"
readonly LOG_DIR="/tmp/kpr-logs"
readonly APK="${1:-/tmp/integration-apks/kp_rotation_wire_test.apk}"
readonly TARGET="${2:-integration_test/kp_rotation_wire_test.dart}"

# Bounds the drive only. The step's `run-with-deadline.sh` wrapper bounds
# install + the clock pin + the oracle on top; see
# scripts/ci/check_e2e_step_timeout_ordering.sh for the ordering invariant.
#
# Sizing: the drive's own budget is bootstrap + first mint (~60s) + the clock
# rendezvous (bounded at 180s inside the drive) + a peer bootstrap and two
# discovery-cascade fetches (~60s) + circle creation and the Welcome round trip
# (~90s) + up to 120s for the peer decrypt + the heal phase (~60s) + the
# replacement of the consumed package and its re-fetch (~75s) — roughly
# 11 min worst case against a 20-minute in-test `Timeout`. 24m stays ABOVE that
# Timeout so a genuine overrun fails with a named test rather than an anonymous
# kill, and BELOW the step deadline so the attributable message is reachable.
readonly DRIVE_TIMEOUT="${KPR_DRIVE_TIMEOUT:-24m}"

# How long SIGKILL follows the drive's SIGTERM at DRIVE_TIMEOUT: a term in
# this lane's worst case, which its workflow derives at the drive step.
readonly DRIVE_KILL_AFTER_SECS=30

# How often the servo re-reads logcat for a new request.
readonly SERVO_POLL_SECS="${KPR_SERVO_POLL_SECS:-1}"

# How many times the servo will re-attempt ONE request before giving up and
# letting the recorded failure reach the oracle. The clock set is idempotent
# (always "host time + offset"), so a retry cannot compound; what it buys is
# survival of a transient `adb` failure across a 70-day wall-clock
# discontinuity, which is when adb is least healthy.
#
# Sized against the two windows it sits between. One attempt costs two adb
# round trips plus SERVO_POLL_SECS, so eight of them is ~13-24 s — comfortably
# longer than the transient observed in CI run 32622119290 (the read-back that
# failed at 06:29:07 was healthy again by 06:29:22) and at least seven times
# inside the drive's own 180 s clock rendezvous, which is the deadline that
# actually matters: exhausting these attempts must still leave the drive time
# to fail with its own attributable message.
readonly SERVO_MAX_ATTEMPTS="${KPR_SERVO_MAX_ATTEMPTS:-8}"

# How long phase 2 waits for a cellular route and then for `wifi_on` to READ
# BACK as 0, together: one bound, so the lane's deadline is what it was.
# Generous because the radio teardown is asynchronous and this runs once, before
# the drive — by which time both relay starts and the install's barrier have
# given cellular its chance to register.
readonly WIFI_OFF_TIMEOUT_SECS="${KPR_WIFI_OFF_TIMEOUT_SECS:-20}"

# Fail closed on an undeclared receive path. `liveSyncEnabled` is
# `bool.fromEnvironment('HAVEN_LIVE_SYNC', defaultValue: true)`, so an omitted
# flag does not produce an "unset" build — it produces a LIVE build nobody
# chose (CI_HARDENING_BACKLOG.md A7). The value is baked into the APK by
# build-kp-rotation-apk.sh; this check is here so a job that forgot it fails
# with a name rather than in an unrelated assertion 20 minutes later.
if [[ -z "${HAVEN_LIVE_SYNC:-}" ]]; then
  echo "ERROR: HAVEN_LIVE_SYNC is not set. Set it to 'true' or 'false' in" >&2
  echo "       the calling job's env — it decides which receive path the" >&2
  echo "       APK this script drives was compiled with." >&2
  exit 2
fi
if [[ ! "${HAVEN_LIVE_SYNC}" =~ ^(true|false)$ ]]; then
  echo "ERROR: HAVEN_LIVE_SYNC must be exactly 'true' or 'false'" \
       "(got '${HAVEN_LIVE_SYNC}')." >&2
  exit 2
fi

# The backdate is interpolated into an arithmetic expansion and a `date -d`
# argument; validate it rather than trust it, and re-assert the two protocol
# bounds --self-test pins so an env override cannot quietly de-fang the lane.
if [[ ! "${BACKDATE_SECS}" =~ ^[0-9]+$ ]]; then
  echo "ERROR: KPR_BACKDATE_SECS='${BACKDATE_SECS}' is not a whole number" \
       "of seconds." >&2
  exit 2
fi
if (( BACKDATE_SECS <= MLS_KP_ROTATE_AT_SECS )); then
  echo "ERROR: KPR_BACKDATE_SECS=${BACKDATE_SECS} does not reach the 0.75" \
       "rotation point (${MLS_KP_ROTATE_AT_SECS}s). No rotation would be due," \
       "so the lane would prove nothing." >&2
  exit 2
fi
if (( BACKDATE_SECS >= MLS_KP_EXPIRES_AFTER_SECS )); then
  echo "ERROR: KPR_BACKDATE_SECS=${BACKDATE_SECS} is past the package's own" \
       "expiry (${MLS_KP_EXPIRES_AFTER_SECS}s). The tick would re-mint through" \
       "the not-current branch, which is NOT the 0.75 threshold this lane" \
       "exists to prove." >&2
  exit 2
fi

readonly REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
readonly HAVEN_DIR="${REPO_ROOT}/haven"
readonly START_STRFRY="${SCRIPT_DIR}/start-strfry.sh"
readonly STOP_STRFRY="${SCRIPT_DIR}/stop-strfry.sh"

# R2's distinct identity. start-strfry.sh manages exactly ONE relay keyed by
# these three variables and `docker rm -f`s its own container name on start, so
# R2 must differ in all three or starting it would destroy R1.
readonly R2_CONTAINER="strfry2"
readonly R2_PORT="7778"
readonly R2_DATA_DIR="/tmp/strfry2-data"

LOGCAT_PID=""
SERVO_PID=""

mkdir -p "${LOG_DIR}"
readonly LOGCAT_FILE="${LOG_DIR}/logcat.kpr.log"
readonly DRIVE_LOG="${LOG_DIR}/flutter-drive.log"
# `.log` (not `.txt`) so the EXIT trap's directory walk scans it too.
readonly JUMP_LOG="${LOG_DIR}/clock-jumps.log"
readonly SERVO_STOP="${LOG_DIR}/.servo-stop"

# The post-drive gate's verdict, folded into the EXIT trap's: a leak the gate
# contained has deleted its sinks, so the trap's rescan alone would read clean.
LOGSCAN_GATE_RC=0
# The scanner's findings reports (sink:line, class, rule — never a value) live
# BESIDE the uploaded directory, not in it: the workflow uploads LOG_DIR whole.
readonly LOGSCAN_REPORTS="/tmp/kpr-logscan"
mkdir -p "${LOGSCAN_REPORTS}"

# ---------------------------------------------------------------------------
# Device restore (the clock servo itself lives above run_self_test()).
# ---------------------------------------------------------------------------

# Re-enables the automatic time sync phase 2 pinned off.
#
# Best-effort by design (`|| true`): this runs from the EXIT trap, which is also
# reached when the device was never ready, and a restore that killed the trap
# would skip the secret scan below it (Security Rule 6). Idempotent — 1 is the
# stock value on every AVD this repo boots — so it is safe on the paths where
# no pin was ever applied.
restore_auto_time_pin() {
  local cmd
  while IFS= read -r cmd; do
    [[ -n "${cmd}" ]] || continue
    adb -s "${DEVICE}" shell "${cmd}" >/dev/null 2>&1 || true
  done < <(auto_time_restore_cmds)
}

# The address both relays listen on from inside the guest (the host alias
# build-kp-rotation-apk.sh bakes into the APK, and the workflow keeps).
readonly RELAY_HOST_IP="10.0.2.2"

# The guest's /proc/net/route, verbatim (for [`guest_can_route_to`]). `|| true`
# because adb fails while the device settles; an unreadable table is no route.
guest_route_table() {
  adb -s "${DEVICE}" shell cat /proc/net/route 2>&1 | tr -d '\r' || true
}

# The guest's current `wifi_on` setting, verbatim (for [`wifi_is_off`]).
wifi_state() {
  adb -s "${DEVICE}" shell settings get global wifi_on 2>/dev/null \
    | tr -d '\r' | head -n 1
}

# Re-enables the Wi-Fi radio phase 2 may have turned off.
#
# Best-effort for the same reason `restore_auto_time_pin` is: it runs from the
# EXIT trap, which is also reached when the device was never ready, and a
# restore that killed the trap would skip the secret scan below it (Security
# Rule 6). Idempotent; a radio left off would mislead the failure diagnostics
# that read the device next.
restore_wifi_radio() {
  adb -s "${DEVICE}" shell svc wifi enable >/dev/null 2>&1 || true
}

# ---------------------------------------------------------------------------
# Cleanup (EXIT trap): stop the helpers, RESTORE the device clock AND the
# automatic-time pin, run the MANDATORY secret scan over every captured log
# (Security Rule 6 — must run even on a phase failure), snapshot + tear down
# both relays. Escalates on a leak; never masks a phase rc. Mirrors
# run-b8-clock-skew.sh's containment posture, including the deliberate
# asymmetry between rc 1 (leak -> the wrapper has destroyed the sinks) and
# rc 2/3/4 (nothing proven leaked -> keep, because the truncated artefacts ARE
# the evidence).
# ---------------------------------------------------------------------------
cleanup() {
  local rc=$?
  local scan_rc=0
  trap - EXIT
  touch "${SERVO_STOP}" 2>/dev/null || true
  if [[ -n "${SERVO_PID}" ]] && kill -0 "${SERVO_PID}" 2>/dev/null; then
    kill "${SERVO_PID}" 2>/dev/null || true
  fi
  # Put the clock back before anything else runs against this device. The
  # workflow's `if: failure()` diagnostics, the artifact upload and any later
  # lane on the same runner all assume a sane clock; leaving it 70 days behind
  # would turn this lane's failure into someone else's mystery.
  apply_clock_offset "restore" 0 >/dev/null 2>&1 || true
  # …and un-pin the automatic sync. NOT gated on the servo: the pin is applied
  # in phase 2, long before the servo exists.
  restore_auto_time_pin
  restore_wifi_radio
  if [[ -n "${LOGCAT_PID}" ]] && kill -0 "${LOGCAT_PID}" 2>/dev/null; then
    kill "${LOGCAT_PID}" 2>/dev/null || true
  fi
  docker logs strfry > "${LOG_DIR}/strfry.final.log" 2>&1 || true
  docker logs "${R2_CONTAINER}" > "${LOG_DIR}/strfry2.final.log" 2>&1 || true
  # RED DRILL (never merged): both relay captures truncated. The class's line
  # floor sums its files, so one of the two cut short would pass.
  sed -i '2,$d' "${LOG_DIR}/strfry.final.log" || true
  sed -i '2,$d' "${LOG_DIR}/strfry2.final.log" || true
  echo "== Log-privacy scan over ${LOG_DIR} (Security Rules 6 and 15) =="
  logscan_gate_dir host /tmp/haven-soak/needles "${LOG_DIR}" "${LOGSCAN_REPORTS}/exit.ndjson" \
    || scan_rc=$?
  if (( scan_rc == 1 || LOGSCAN_GATE_RC == 1 )); then
    {
      echo "Logs withheld: the log-privacy gate tripped (Security Rules 6 and 15)."
      echo "See the LEAK line(s) in the step log for file/label/line numbers."
    } > "${LOG_DIR}/LEAK_DETECTED.txt"
    echo "ERROR: log-privacy gate tripped on KPR logs — logs deleted," \
         "not uploaded." >&2
    rc=1
  elif (( scan_rc != 0 || LOGSCAN_GATE_RC != 0 )); then
    echo "ERROR: the log-privacy gate could not certify the KPR logs" \
         "(rc=${scan_rc}, post-drive rc=${LOGSCAN_GATE_RC}) — see the lines" \
         "above. Logs kept for triage." >&2
    rc=1
  fi
  bash "${STOP_STRFRY}" >/dev/null 2>&1 || true
  STRFRY_CONTAINER="${R2_CONTAINER}" STRFRY_DATA_DIR="${R2_DATA_DIR}" \
    bash "${STOP_STRFRY}" >/dev/null 2>&1 || true
  exit "${rc}"
}

# The line floors this lane seals with. A floor is what turns "the scan read an
# empty or truncated file and found nothing" into rc 4 instead of a green, so
# each is calibrated to the part of a capture its PRODUCER always writes —
# never to what would make this lane pass, and never to a length the device
# can change.
#
# drive=8, and it is deliberately NOT half a transcript's length, which is what
# the previous 43 was. A `flutter drive` transcript is the tool's own output
# INTERLEAVED with whatever logcat furniture the device happened to print
# (`Choreographer: Skipped N frames`, `ProfileInstaller`), so its length is not
# a property of the run: this lane's COMPLETE transcript measured 88, 91, 92
# and 93 lines across four green runs (35311161479, 35376588206, 35397118356,
# 35524002720) with nothing but chatter between them. Chasing that number is
# how a complete capture was reddened in CI run 35464818348.
#
# "A test actually ran" is proven by the scanner instead, from the test
# reporter's own progress line (`proof_of_run` on the `drive` class in
# tooling/logscan/policy.toml). What is left for this floor is the other
# failure — an empty or truncated file — so it is derived from what `flutter
# drive` prints on the HOST, which no device chatter can change: `Installing …`
# (flutter_tools installs unconditionally on every launch), the six
# `VMServiceFlutterDriver:` connect lines (four unconditional; `Isolate is
# paused at start.` and `Attempting to resume isolate` are the `kPauseStart`
# branch of flutter_driver's vmservice_driver.dart, which `flutter drive`
# guarantees by defaulting `--start-paused` to true — nothing in drive mode
# resumes the root isolate, so another branch would mean a foreign debugger),
# and the driver script's verdict
# (`All tests passed.`, or `Failure Details:` when it is not). That is 8 in
# every complete transcript of this lane — 9 for a lane that keeps the app
# running — and the --self-test reds if this floor ever exceeds it.
#
# relay=7. The policy's 1 is sized for the hermetic host relay, which prints a
# single listen line; this lane's relays are strfry, whose `docker logs` dump
# OPENS with a fixed 9-line startup block and grows from there only with
# traffic (9-49 lines across the fleet's green runs; exactly 9 for a target
# whose relay serves nothing it logs). 7 sits under the block every LIVE
# container prints, while one torn down before the dump yields ONE line of
# docker error text — so this floor tells those two apart without depending on
# how much traffic the target happened to generate, and it holds whether the
# EXIT trap captured one relay or both.
#
# Sealed ONCE, before the first gate: every later gate reuses the manifest at
# the out path, so without this the post-drive gate would seal the lane's
# manifest with the policy defaults instead.
readonly -a SEAL_EXTRA=(--floor drive=8 --floor relay=7)
seal_rc=0
logscan_seal host /tmp/haven-soak/needles "${SEAL_EXTRA[@]}" || seal_rc=$?
if (( seal_rc != 0 )); then
  echo "ERROR: could not seal this lane's needle manifest (rc ${seal_rc}) — see the" \
       "line(s) above; every gate would fail the same way, so nothing this run" \
       "captures can be proven clean." >&2
  exit 1
fi

trap cleanup EXIT

fail() {
  echo "KPR-LANE-FAIL: $*" >&2
  echo "---- [kpr] checkpoints seen ----" >&2
  grep -aF '[kpr] ' "${DRIVE_LOG}" "${LOGCAT_FILE}" 2>/dev/null | tail -40 >&2 \
    || echo "(none — the drive target reached no checkpoint at all)" >&2
  echo "---- clock servo records ----" >&2
  cat "${JUMP_LOG}" >&2 2>/dev/null || echo "(no servo records)" >&2
  echo "---- guest default-network handovers after the clock restore ----" >&2
  local handovers
  handovers="$(kpr_default_network_handovers "${LOGCAT_FILE}")"
  echo "  ${handovers} recorded after '${MARK_CLOCK_RESTORED}'." >&2
  if (( handovers > 0 )); then
    echo "  The guest changed its DEFAULT NETWORK while the drive was running." \
         "Phase 2 leaves one network precisely so this cannot happen, so a" \
         "nonzero count means a second one came up after it: cellular" \
         "registering late beside the Wi-Fi it kept, or Wi-Fi coming back." \
         "Any socket the app OPENED in" \
         "that window failed before a SYN left the guest — read every" \
         "'relay did not respond' below as the handover, not as a defect." >&2
  fi
  echo "---- device clock now ----" >&2
  adb -s "${DEVICE}" shell date -u >&2 2>/dev/null || true
  exit 1
}

# ---------------------------------------------------------------------------
# Phase 0 — two hermetic relays + device readiness.
#
# R1 carries the whole scenario. R2 exists only for the heal phase: it is a
# responder that does not serve Alice's slot, which is what makes the tick take
# the heal branch.
# ---------------------------------------------------------------------------
echo "Phase 0/4 — starting hermetic relays R1 and R2..."
bash "${START_STRFRY}"
STRFRY_CONTAINER="${R2_CONTAINER}" \
  STRFRY_PORT="${R2_PORT}" \
  STRFRY_DATA_DIR="${R2_DATA_DIR}" \
  bash "${START_STRFRY}"
adb -s "${DEVICE}" wait-for-device
echo "Phase 0/4 — relays up, device ready."

# ---------------------------------------------------------------------------
# Phase 1 — clean install. Force-stop + uninstall FIRST so no sticky state from
# a prior target survives into this run — a stale SQLCipher DB would carry a
# tracked KeyPackage row minted at true time and the backdate would prove
# nothing. The fresh install's broadcasts are flushed before anything launches
# the app (app-install-lib.sh).
# ---------------------------------------------------------------------------
echo "Phase 1/4 — installing ${APK}..."
[[ -f "${APK}" ]] || fail "APK not found: ${APK} (was the build step skipped?)"
install_fresh "${DEVICE}" "${APK}" \
  || fail "the fresh install of ${APK} did not complete (see the ERROR above)."

# ---------------------------------------------------------------------------
# Phase 2 — a WRITABLE clock, pinned, then BACKDATED before the first mint.
#
# `adb root` is required to set the clock and is available on the `google_apis`
# (userdebug) AVD every Android lane in this repo uses; it is NOT available on
# `google_apis_playstore` (user build). Failing here rather than limping on is
# deliberate: without a writable clock the KeyPackage is minted seconds before
# it is asked whether it needs rotating, and a vacuous green is the outcome
# this whole lane exists to prevent.
# ---------------------------------------------------------------------------
echo "Phase 2/4 — acquiring root and disabling automatic time..."
adb -s "${DEVICE}" root >/dev/null 2>&1 || true
# `adb root` restarts adbd; without this the next command races the restart.
adb -s "${DEVICE}" wait-for-device
if ! adb -s "${DEVICE}" shell id 2>/dev/null | grep -q 'uid=0'; then
  fail "adb shell is not running as root, so the device clock cannot be set. \
This lane needs a userdebug image (target: google_apis). Without a writable \
clock the KeyPackage under test is seconds old, no rotation is due, and a \
GREEN result would prove nothing."
fi

# Delete the SECOND network before the clock moves. See the header: with Wi-Fi
# and the slirp NAT both up, the backdate's restore makes Android re-evaluate
# both and hand the default back and forth, and every socket the app opens in
# that window dies before it reaches the relay.
#
# ONLY BEHIND A ROUTE THAT DOES NOT RIDE WI-FI. In CI run 41322563075 cellular
# never registered and Wi-Fi was the guest's one network, so an unconditional
# disable leaves none; a guest with no such route within the bound keeps Wi-Fi,
# which is then the one network this lane needs. The route wait and the
# read-back share WIFI_OFF_TIMEOUT_SECS, so the lane's deadline is unchanged.
#
# READ BACK, NEVER ASSUMED: `svc wifi disable` exits 0 whether or not it took
# effect. Unlike run-single-avd-scenario.sh — which only PREFERS one network and
# therefore warns — this lane fails closed once it has disabled Wi-Fi, because
# it is the lane that creates the discontinuity, and a two-network guest here
# re-arms a race whose red is attributed to the KeyPackage code every time.
echo "Phase 2/4 — waiting for a non-Wi-Fi route to ${RELAY_HOST_IP}, to disable guest Wi-Fi behind it..."
cellular=0
wifi_on=""
wifi_waited=0
while (( wifi_waited < WIFI_OFF_TIMEOUT_SECS )); do
  if (( cellular == 0 )); then
    if guest_can_route_to "$(guest_route_table)" "${RELAY_HOST_IP}" 'wlan*'; then
      cellular=1
      adb -s "${DEVICE}" shell svc wifi disable >/dev/null 2>&1 || true
    fi
  fi
  if (( cellular == 1 )); then
    wifi_on="$(wifi_state)"
    if wifi_is_off "${wifi_on}"; then
      break
    fi
  fi
  sleep 2
  wifi_waited=$(( wifi_waited + 2 ))
done
# The last pass slept after its read, so one more read costs no bound.
if (( cellular == 1 )) && ! wifi_is_off "${wifi_on}"; then
  wifi_on="$(wifi_state)"
fi
if (( cellular == 0 )); then
  echo "WARN: no route outside Wi-Fi covered ${RELAY_HOST_IP} within" \
       "${WIFI_OFF_TIMEOUT_SECS}s — the emulator's cellular network never came" \
       "up (CI run 41322563075), an infrastructure fault. Keeping Wi-Fi: it is" \
       "the guest's one network." >&2
elif ! wifi_is_off "${wifi_on}"; then
  fail "guest Wi-Fi did not report off within the ${WIFI_OFF_TIMEOUT_SECS}s \
phase 2 allows (wifi_on='${wifi_on:-<unreadable>}'), beside a cellular route. \
Two live networks turn this lane's own 70-day clock restore into a \
default-network handover, and the app sockets opened inside it fail instantly \
— which this lane would report as a KeyPackage rotation defect. Refusing to \
run rather than produce that verdict."
else
  echo "Phase 2/4 — Wi-Fi off after ${wifi_waited}s (wifi_on=${wifi_on}); cellular is the one network."
fi

# NITZ / NTP would silently undo the backdate. Turn both off BEFORE applying
# it, and verify: `settings put` exits 0 whether or not it took effect.
adb -s "${DEVICE}" shell settings put global auto_time 0 >/dev/null 2>&1 || true
adb -s "${DEVICE}" shell settings put global auto_time_zone 0 >/dev/null 2>&1 || true
auto_time="$(adb -s "${DEVICE}" shell settings get global auto_time 2>/dev/null | tr -dc '0-9')"
if [[ "${auto_time}" != "0" ]]; then
  fail "could not disable global auto_time (reads '${auto_time:-<empty>}'). \
Android would re-synchronise the clock mid-run and silently undo the backdate, \
which turns the whole lane vacuous."
fi

: > "${JUMP_LOG}"
echo "Phase 2/4 — backdating the device clock by ${BACKDATE_SECS}s" \
     "($(( BACKDATE_SECS / 86400 )) days)..."
apply_clock_offset "${BACKDATE_SEQ}" "-${BACKDATE_SECS}"
if [[ " $(kpr_jump_ok_seqs "${JUMP_LOG}" | tr '\n' ' ') " \
      != *" ${BACKDATE_SEQ} "* ]]; then
  fail "the backdate did not take: \
'$(kpr_jump_record "${JUMP_LOG}" "${BACKDATE_SEQ}")'. \`date\` exits 0 on \
Android in several situations where it changes nothing, so this read-back is \
the only place a silent refusal is visible at all."
fi
echo "Phase 2/4 — device clock is $(( BACKDATE_SECS / 86400 )) days in the past."

# ---------------------------------------------------------------------------
# Phase 3 — capture, arm the servo, drive.
#
# The servo must be running BEFORE the drive, or the request could be emitted
# into a log nobody is watching and the drive would time out waiting for a jump
# that was never going to come.
# ---------------------------------------------------------------------------
echo "Phase 3/4 — capturing logcat and arming the clock servo..."
adb -s "${DEVICE}" logcat -c || true
adb -s "${DEVICE}" logcat -v threadtime > "${LOGCAT_FILE}" 2>&1 &
LOGCAT_PID=$!
rm -f "${SERVO_STOP}"
# `trap - EXIT` inside the subshell: a background job inherits the EXIT trap,
# and this one exits normally when the drive finishes. Without the disarm the
# servo's own exit would run `cleanup` — tearing down the relays and the clock
# underneath a live drive.
#
# It then installs its OWN exit trap so that a servo which dies for any other
# reason leaves an EPITAPH instead of silence. Under `set -Eeuo pipefail` a
# background subshell that trips errexit vanishes without a word, and the only
# downstream evidence is a record the oracle expected and did not find — which
# reads as "the device refused the clock" when the truth was "the servo is no
# longer running". The epitaph is inert to both servo-log parsers (neither
# `seq=<n> …status=ok` nor `^seq=<n> ` matches it) and is turned into a named
# finding by the oracle.
( trap - EXIT; trap 'servo_epitaph' EXIT; clock_servo ) &
SERVO_PID=$!

echo "Phase 3/4 — driving ${TARGET}..."
drc=0
( cd "${HAVEN_DIR}" && timeout --kill-after="${DRIVE_KILL_AFTER_SECS}s" "${DRIVE_TIMEOUT}" flutter drive \
    --no-pub \
    --device-id "${DEVICE}" \
    --use-application-binary "${APK}" \
    --driver "${DRIVER_FILE}" \
    --target "${TARGET}" ) > "${DRIVE_LOG}" 2>&1 || drc=$?

stop_servo

# Scan BEFORE echoing. The EXIT trap's scan runs far too late to protect the
# STEP log, which has no retention control and cannot be redacted after the
# fact — a wider, more permanent sink than the artifact upload. The gate is
# the key-material floor AND the identifier scanner, sealed from the host
# needles; a leak deletes both captures.
logscan_gate host /tmp/haven-soak/needles -- \
  --sink "logcat=${LOGCAT_FILE}" --sink "drive=${DRIVE_LOG}" \
  --report "${LOGSCAN_REPORTS}/gate.ndjson" || LOGSCAN_GATE_RC=$?
if (( LOGSCAN_GATE_RC == 0 )); then
  cat "${DRIVE_LOG}" || true
else
  echo "drive log withheld from the step log — log-privacy gate rc ${LOGSCAN_GATE_RC}." >&2
fi

# ---------------------------------------------------------------------------
# Phase 4 — the oracle.
# ---------------------------------------------------------------------------
echo "Phase 4/4 — asserting the rotation chain..."

# Step 1: the drive itself. `drc == 0` is NOT sufficient — `flutter drive`
# exits 0 when the on-device suite failed outside a testWidgets body, and when
# nothing ran at all (drive-log-lib.sh).
if (( drc != 0 )); then
  fail "flutter drive exited ${drc} for ${TARGET}."
fi
if drive_log_reports_test_failure "${DRIVE_LOG}"; then
  echo "---- app-side failure evidence ----" >&2
  drive_log_failure_evidence "${DRIVE_LOG}" >&2
  fail "flutter drive exited 0 but the ON-DEVICE suite reported a failure (or \
ran nothing). The package comparisons live in the drive target, so this is \
where a mismatch surfaces."
fi

# Step 2: the checkpoint oracle. Run over the drive log first, then over
# logcat, and require only that ONE of them yields a clean verdict: both carry
# the same `debugPrint` output, but a drive killed mid-write truncates its own
# log while the logcat capture keeps going. A marker present in either is a
# marker the app really printed. The servo record is the same file for both, so
# the clock checks cannot differ between the two runs.
oracle_rc=0
if ! kpr_run_oracle "${DRIVE_LOG}" "${JUMP_LOG}"; then
  if kpr_run_oracle "${LOGCAT_FILE}" "${JUMP_LOG}"; then
    echo "  (the drive log was incomplete; the logcat capture carries the" \
         "full sequence)"
  else
    oracle_rc=1
  fi
fi

if (( oracle_rc != 0 )); then
  echo >&2
  echo "==== KPR FINDINGS ====" >&2
  for f in ${KPR_FINDINGS[@]+"${KPR_FINDINGS[@]}"}; do
    echo "  - ${f}" >&2
  done
  fail "the KeyPackage-rotation chain did not hold end to end (see the \
findings above)."
fi

echo
echo "KPR lane PASSED — a KeyPackage minted 70 days ago rotated through the"
echo "production maintenance decision, superseded itself in the same \`d\` slot"
echo "from a fetcher's point of view, was used by a SEPARATE participant to add"
echo "its owner to a circle, and that owner then DECRYPTED a message in the"
echo "resulting group. A heal served a second relay the very same event, and"
echo "the package that Welcome consumed was then replaced in the same slot."
