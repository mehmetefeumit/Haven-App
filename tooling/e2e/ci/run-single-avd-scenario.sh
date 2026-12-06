#!/usr/bin/env bash
#
# Runs a single-AVD Haven E2E scenario on the action-booted
# emulator-5554.
#
# The consolidated `e2e_combined.dart` test is designed for this
# harness: Alice runs through the production UI on the AVD; Bob and
# Carol participate as in-process `SyntheticUser` instances driven
# directly via the Rust FFI. There is no multi-AVD coordination,
# no swap tuning, and no parallel `flutter drive` orchestration.
#
# Phase 1 — obtain the test APK (use the workflow's pre-built
#                                /tmp/scenario.apk if present, else
#                                `flutter build apk` for local runs)
# Phase 2 — `adb install`           (install_fresh: install on the device,
#                                   then flush its broadcasts — see
#                                   app-install-lib.sh)
# Phase 3 — `adb shell pm grant`    (pre-grant runtime permissions)
# Phase 4 — `flutter drive --use-application-binary`
#                                   (no Gradle, runs the test)
#
# In CI the APK is built in an EARLIER workflow step, before the
# emulator boots, so the heavy Rust-NDK + Gradle compile never runs
# while the emulator is resident. See docs/E2E_TROUBLESHOOTING.md.
#
# # Why this is more than `flutter test`
#
# `flutter test integration_test/foo.dart` builds + installs +
# drives in a single command, but it gives no opportunity to
# pre-grant runtime permissions before the production UI requests
# them. Android 12+ shows the location permission dialog modally
# on top of Haven; the integration_test runner cannot dismiss it,
# and any test that interacts with the UI after that point fails
# because all taps land on the dialog instead of Haven. Splitting
# the lifecycle lets `adb shell pm grant` slot between `adb
# install` and the first frame, which suppresses the dialog
# entirely. The same trick is the canonical pattern for Flutter
# integration tests on Firebase Test Lab and similar CI harnesses.
#
# # Why a checked-in script
#
# The `reactivecircus/android-emulator-runner@v2` action executes
# inline `script:` blocks line-by-line under `sh -c`, breaking any
# script that relies on persisted shell state (cd, vars, background
# PIDs). Wrapping the entire flow in a single `bash <path>`
# invocation avoids that.
#
# Usage:
#   bash tooling/e2e/ci/run-single-avd-scenario.sh <scenario-file>
#
# Required env (set by the workflow before invoking this script):
#   HAVEN_E2E_RELAY  WebSocket URL of the strfry relay (e.g.
#                    ws://10.0.2.2:7777 — host loopback alias from
#                    inside the emulator).
# Optional env:
#   HAVEN_E2E_LOCATION_RELAY  ws:// URL of the hermetic location relay pool's
#                    one entry (e2e_combined's UI create is placed there).
#                    Compiled into a locally built APK only when set; the
#                    workflows bake it into their pre-built one.
#   HAVEN_E2E_DISCOVERY_RELAY  ws:// URL of the discovery override's one
#                    entry; read here only as a log-scan exempt endpoint (the
#                    workflows bake the define into their pre-built APK).
#   HAVEN_LOGSCAN    `true` on a lane that runs the recording wire proxy:
#                    after the drive the captured logs are sealed against
#                    the run's declared identifiers and scanned by
#                    haven-logscan as well as by the key-material floor
#                    (see log_privacy_gate). The proxy must have been started
#                    AFTER `/tmp/haven-soak/needles/` was rotated, exactly as
#                    e2e-android.yml does — a stale sidecar there is the
#                    proxy's, not this script's, to refuse.
#   HAVEN_LOGSCAN_BIN  the scanner binary (default: tooling/logscan's release build).
#
# Side effects:
#   - Writes /tmp/adb-logcat.log (uploaded as a CI failure artifact).
#   - Writes /tmp/scenario.apk (the per-scenario debug APK).
#   - Writes /tmp/flutter-drive.final-attempt.log, and with HAVEN_LOGSCAN=true
#     the sealed manifest under /tmp/haven-soak/needles/ (never uploaded) and
#     /tmp/logscan-report.ndjson (sink:line and class only).
#   - Spawns a logcat tee process; cleanup trap kills it on exit.

set -euo pipefail

# Shared app-side failure predicate. Sourced BEFORE the --self-test dispatch
# below so `run-single-avd-scenario.sh --self-test` exercises a runner that is
# wired exactly like the real one.
# shellcheck source=tooling/e2e/ci/drive-log-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/drive-log-lib.sh"
# The shared fresh-install step: install_fresh and its broadcast barrier.
# shellcheck source=tooling/e2e/ci/app-install-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/app-install-lib.sh"
# The log-privacy gate (logscan_gate, scan_logs_or_contain): one implementation
# for every runner, so the shape the (9) fixtures pin here is the fleet's.
# shellcheck source=tooling/e2e/ci/logscan-gate.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/logscan-gate.sh"
# The guest-network predicates (guest_can_route_to, wifi_is_off), shared with
# run-kp-rotation.sh so the two Wi-Fi decisions read one parser.
# shellcheck source=tooling/e2e/ci/guest-net-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/guest-net-lib.sh"

# attempt_slice_after <accumulated-log> <byte-offset> — emit only the bytes
# appended after <byte-offset>, i.e. the LAST drive attempt's slice.
#
# The accumulated drive log keeps every retried attempt's output on purpose
# (evidence), which makes it the wrong input for a pass/fail decision about the
# attempt that actually succeeded. Split out so the slicing is unit-testable
# without a device — the wiring, not the predicate, is where the false-positive
# lived.
attempt_slice_after() {
  local log="$1" offset="$2"
  [[ -f "${log}" ]] || return 0
  tail -c "+$(( offset + 1 ))" "${log}" 2>/dev/null || true
}

# relay_host_ipv4 <ws-url> — the dotted-quad host of <ws-url>, or empty when the
# URL names a host that is not a literal IPv4. The gate can only reason about
# addresses (a name would need the guest's resolver, which is a different
# readiness question), so a non-literal host means "cannot evaluate" and the
# caller skips the wait rather than inventing a verdict.
relay_host_ipv4() {
  local url="$1" hostport host
  hostport="${url#*://}"
  hostport="${hostport%%/*}"
  host="${hostport%%:*}"
  _ipv4_to_u32 "${host}" >/dev/null 2>&1 || return 0
  printf '%s' "${host}"
}

# is_connect_flake <drive-log> — exit 0 (retryable) iff the drive died in
# the flutter_driver CONNECT phase with NO on-device test having run; exit 1
# otherwise. Pure text inspection: takes no device and is safe to unit-test.
#
# flutter_driver's `VMServiceFlutterDriver.connect()` prints
# "Connected to Flutter application." as its LAST action on success —
# strictly BEFORE `integrationDriver()` calls `driver.requestData()`, the
# call that actually runs/awaits the on-device test body. So the ABSENCE of
# that line proves no assertion ever executed, and anchoring on it (rather
# than a specific stack-frame string) is robust across Flutter SDK versions
# and generalizes to EVERY pre-connect "Collected"-sentinel variant (isolate
# resume / GetVM / GetIsolate / GetHealth). A DriverError raised AFTER connect
# (mid-test) is therefore NEVER treated as a flake — the first check short-
# circuits — so a real assertion/RPC failure always surfaces and test quality
# is never lowered.
#
# Observed instance (CI run 29218745757, smoke_test on the cold first target):
#   "DriverError: Failed to fulfill GetHealth ... [Sentinel kind: Collected]"
#   from VMServiceFlutterDriver.connect — the app isolate was GC'd while
#   checkHealth's single (non-retried) RPC was in flight, because Android
#   relaunched MainActivity mid-handshake (`ClassLoader referenced unknown
#   path:`, then a fresh FlutterActivityAndFragmentDelegate in the same pid) —
#   the relaunch install_fresh's barrier exists for, though that run's
#   surviving logs cannot show which broadcast set it off. Not an app bug, and
#   `connect()` health-checks exactly once with no retry surface.
#
# Caveat: a RARE intermittent app crash DURING startup (pre-connect) is
# indistinguishable from this race and would also be retried. A DETERMINISTIC
# startup crash still surfaces — every attempt fails, the true rc is returned —
# so this only ever masks a genuinely transient pre-connect fault, the accepted
# tradeoff inherent to any connect-phase retry.
is_connect_flake() {
  local log="$1"
  [[ -f "${log}" ]] || return 1

  # Success marker present -> the driver connected; any later failure is a
  # genuine test/RPC failure, never a connect flake.
  if grep -qF 'Connected to Flutter application.' "${log}"; then
    return 1
  fi
  # Any flutter_test compact-reporter progress ("MM:SS +N...") or summary line
  # means the app was actually driving tests -> not a connect flake.
  if grep -qE 'Some tests failed\.|All tests (passed!|skipped\.)|^[0-9]{2}:[0-9]{2} \+[0-9]+' "${log}"; then
    return 1
  fi
  # Require POSITIVE evidence this was a connect ATTEMPT that threw (not a
  # build / install / pub-get failure that never reached `flutter drive`, and
  # not an empty/truncated log).
  if ! grep -qF 'VMServiceFlutterDriver: Connecting to Flutter application' "${log}"; then
    return 1
  fi
  if ! grep -qE 'DriverError|Unhandled exception' "${log}"; then
    return 1
  fi
  return 0
}

# log_privacy_gate <needle-dir> <logcat> <drive-final> <drive-full> — the gate
# every captured log passes BEFORE anything echoes or uploads it: one call into
# logscan-gate.sh over the logcat, the final-attempt drive slice and the full
# drive log, plants reconciled against the slice.
#
# The profile is HAVEN_LOGSCAN_PROFILE when the workflow states it; otherwise
# `proxy` when the workflow exported the recorder's upstream (e2e-android.yml,
# the one caller that runs the recording proxy — WIRE_UPSTREAM is what the
# seal already exempts), else `host`. A proxy lane keeps e2e_combined.dart's
# declaration floors: three roles, the three role fakes plus the canary
# coordinate, one circle name, one petname, at least one circle, and the three
# deterministic event carriers. Every other endpoint a caller configures
# (HAVEN_E2E_RELAY_2, the profile-plane pool, the blossom server) is exempted
# for the same reason the gate exempts RELAY_URL: infrastructure the harness
# names is not a value the run minted.
#
# Under both profiles the drive floor is 18: what `flutter drive` prints on the
# HOST, 9 per gated slice (the attempt banner, `Installing …`, the six
# `VMServiceFlutterDriver:` connect lines, the driver's verdict) and the floor
# sums the pair — never a transcript's length, which device chatter sets. The
# policy's 100 was that proxy: in CI run 41322563075 a drive that died in
# setUpAll printed 96 lines, and the floor's rc 4 exited before the drive log or
# its failure was shown. "A test ran" is the scanner's proof_of_run. A
# multi-target orchestrator seals first, and its manifest is the one reused.
log_privacy_gate() {
  local needle_dir="$1" logcat="$2" drive_final="$3" drive_full="$4"
  local profile="${HAVEN_LOGSCAN_PROFILE:-}" endpoint
  if [[ -z "${profile}" ]]; then
    if [[ -n "${WIRE_UPSTREAM:-}" ]]; then profile=proxy; else profile=host; fi
  fi
  local -a extra=(--floor drive=18) endpoints=()
  if [[ "${profile}" == proxy ]]; then
    extra+=(--expect pubkey=3 --expect coordinate=4 --expect circle_name=1
            --expect petname=1 --expect nostr_group_id=1 --expect mls_group_id=1
            --expect event_id=3)
  fi
  IFS=',' read -r -a endpoints <<<"${HAVEN_E2E_RELAY_2:-},${HAVEN_E2E_BLOSSOM_URLS:-},${HAVEN_E2E_PROFILE_RELAYS:-},${HAVEN_E2E_LOCATION_RELAY:-},${HAVEN_E2E_GATED_INBOX_RELAY:-},${HAVEN_E2E_GATED_STORE_PROBE:-},${HAVEN_E2E_DISCOVERY_RELAY:-}"
  for endpoint in "${endpoints[@]}"; do
    [[ -z "${endpoint}" ]] || extra+=(--exempt-endpoint "${endpoint}")
  done
  # The recorder's log, scanned before upload, names every route it binds as
  # `ws://127.0.0.1:<port>` and every upstream it forwards to, and the location
  # relay, the gated inbox relay's two routes and the discovery relay are
  # routes of their own.
  if [[ -n "${WIRE_UPSTREAM:-}" ]]; then
    for endpoint in "${HAVEN_E2E_LOCATION_RELAY:-}" "${HAVEN_E2E_GATED_INBOX_RELAY:-}" \
                    "${HAVEN_E2E_GATED_STORE_PROBE:-}" "${HAVEN_E2E_DISCOVERY_RELAY:-}"; do
      [[ -z "${endpoint}" ]] || extra+=(--exempt-endpoint "ws://127.0.0.1:${endpoint##*:}")
    done
    [[ -z "${WIRE_GATED_UPSTREAM:-}" ]] || extra+=(--exempt-endpoint "${WIRE_GATED_UPSTREAM}")
  fi
  logscan_gate "${profile}" "${needle_dir}" ${extra[@]+"${extra[@]}"} -- \
    --sink "logcat=${logcat}" \
    --sink "drive=${drive_final},${drive_full}" \
    --plants-in "drive=${drive_final}" \
    --report /tmp/logscan-report.ndjson
}

# default_network_switches <logcat> <from-line> — how many times the guest
# switched its DEFAULT network in the capture after line <from-line>.
#
# DIAGNOSTIC, never a verdict (run-kp-rotation.sh's precedent). A socket the
# old default network carried keeps reading open until a ping goes unanswered,
# so a wait that times out right after a switch reads exactly like a product
# defect; the failure summary prints this count so a red M11 says whether a
# switch happened under it. Counted from where the drive began: the Wi-Fi
# disable before it is a switch this script made on purpose. `LC_ALL=C`
# because logcat is binary-tainted.
default_network_switches() {
  local logfile="${1:-}" from="${2:-0}" n
  if [[ ! -f "${logfile}" ]]; then
    echo 0
    return 0
  fi
  n="$(LC_ALL=C awk -v from="${from}" '
    NR > from && index($0, "Switching to new default network") { n++ }
    END { print n + 0 }
  ' "${logfile}" 2>/dev/null)" || n=""
  echo "${n:-0}"
}

# --self-test — validate is_connect_flake against synthetic drive logs WITHOUT
# a device/emulator (mirrors scan-logs-for-secrets.sh --self-test). CI gates
# the predicate through this in a fast, hermetic job so it can never silently
# rot. The critical fixture (#3) proves a real post-connect failure is NOT
# retried, i.e. the retry can never mask a bug.
run_self_test() {
  local tmp fail=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  # (1) TRUE POSITIVE — the observed connect-phase flake: driver connected to
  #     an isolate, health-checked it, and the isolate was Collected. No test
  #     ran. MUST be flagged retryable.
  printf '%s\n' \
    'VMServiceFlutterDriver: Connecting to Flutter application at http://127.0.0.1:35467/xyz=/' \
    'VMServiceFlutterDriver: Isolate found with number: 4631700024078619' \
    'VMServiceFlutterDriver: Isolate is paused at start.' \
    'VMServiceFlutterDriver: Attempting to resume isolate' \
    'Unhandled exception:' \
    'DriverError: Failed to fulfill GetHealth due to remote error' \
    'Original error: [Sentinel kind: Collected, valueAsString: <collected>] from ext.flutter.driver()' \
    '#6      VMServiceFlutterDriver.connect (package:flutter_driver/src/driver/vmservice_driver.dart:248:40)' \
    > "${tmp}/flake.log"
  if ! is_connect_flake "${tmp}/flake.log"; then
    echo "SELF-TEST FAIL: a genuine connect-phase flake was NOT detected" >&2
    fail=1
  fi

  # (2) TRUE NEGATIVE — a clean full pass. The driver connected and every test
  #     passed. MUST NOT be retried.
  printf '%s\n' \
    'VMServiceFlutterDriver: Connecting to Flutter application at http://127.0.0.1:40001/abc=/' \
    'VMServiceFlutterDriver: Connected to Flutter application.' \
    '00:03 +1: Phase 0 E2E infrastructure smoke test' \
    '00:07 +5: All tests passed!' \
    > "${tmp}/pass.log"
  if is_connect_flake "${tmp}/pass.log"; then
    echo "SELF-TEST FAIL: a clean passing run was misclassified as a flake" >&2
    fail=1
  fi

  # (3) TRUE NEGATIVE (the critical one) — a GENUINE test failure AFTER a
  #     successful connect. A later RPC can raise the same DriverError shape;
  #     retrying it would MASK a real bug, so it MUST NOT be flagged.
  printf '%s\n' \
    'VMServiceFlutterDriver: Connecting to Flutter application at http://127.0.0.1:40002/def=/' \
    'VMServiceFlutterDriver: Connected to Flutter application.' \
    '00:04 +0 -1: some scenario [E]' \
    'Expected: true  Actual: <false>' \
    'DriverError: Failed to fulfill WaitFor due to remote error' \
    'Some tests failed.' \
    > "${tmp}/realfail.log"
  if is_connect_flake "${tmp}/realfail.log"; then
    echo "SELF-TEST FAIL: a real post-connect test failure was misclassified as a flake (would mask a bug)" >&2
    fail=1
  fi

  # (4) TRUE NEGATIVE — a failure that never reached the driver connect attempt
  #     (no "Connecting to Flutter application", no DriverError). MUST NOT be
  #     retried as a connect flake.
  printf '%s\n' \
    'Phase 4/4 — Driving test on emulator-5554 ...' \
    'Gradle task assembleDebug failed with exit code 1' \
    > "${tmp}/build-fail.log"
  if is_connect_flake "${tmp}/build-fail.log"; then
    echo "SELF-TEST FAIL: a non-connect failure was misclassified as a flake" >&2
    fail=1
  fi

  # ---------------------------------------------------------------------
  # (5) THE WIRING, not just the predicate.
  #
  # The app-side failure check must read ONLY the final attempt's slice of the
  # accumulated drive log. A retried attempt's reporter output stays in that
  # file forever, so reading the whole thing fails a genuinely green run on an
  # earlier attempt's ghost evidence. The library's own --self-test cannot
  # catch this: the predicate is correct in isolation and the bug lives in
  # WHICH bytes it is handed.
  # ---------------------------------------------------------------------
  local accumulated="${tmp}/accumulated.log" offset slice
  {
    echo "===== flutter drive attempt 1/3 (rc=1, preconnect_stall=1) ====="
    echo 'I/flutter ( 111): 00:01 +0: (setUpAll) [E]'
    echo 'I/flutter ( 111): 00:01 +1 -1: Some tests failed.'
  } > "${accumulated}"
  offset="$(wc -c < "${accumulated}")"
  {
    echo "===== flutter drive attempt 2/3 (rc=0, preconnect_stall=0) ====="
    echo 'I/flutter ( 222): 00:31 +12: All tests passed!'
  } >> "${accumulated}"

  # (5a) The naive read — the whole accumulated log — MUST look like a failure.
  #      If this stops holding, fixture (5b) proves nothing.
  if ! drive_log_reports_test_failure "${accumulated}"; then
    echo "SELF-TEST FAIL (5a): the accumulated log should carry attempt 1's failure" >&2
    fail=1
  fi

  # (5b) The scoped read — the final attempt only — MUST be clean.
  slice="${tmp}/slice.log"
  attempt_slice_after "${accumulated}" "${offset}" > "${slice}"
  if drive_log_reports_test_failure "${slice}"; then
    echo "SELF-TEST FAIL (5b): a retried attempt's ghost evidence leaked into" \
         "the final-attempt slice — a green run would be failed" >&2
    fail=1
  fi
  if ! grep -q 'All tests passed!' "${slice}"; then
    echo "SELF-TEST FAIL (5b): the slice lost the final attempt's own output" >&2
    fail=1
  fi

  # (5c) Offset 0 (single attempt, never retried) must return the whole log.
  attempt_slice_after "${accumulated}" 0 > "${slice}"
  if ! drive_log_reports_test_failure "${slice}"; then
    echo "SELF-TEST FAIL (5c): offset 0 must yield the whole log" >&2
    fail=1
  fi

  # ---------------------------------------------------------------
  # (6) guest_can_route_to — the cold-boot network gate.
  #
  # Every fixture targets 10.0.2.2, the host-loopback alias the relay listens
  # on, because that address — not "a default route" — is what the gate exists
  # to prove reachable.
  # ---------------------------------------------------------------
  local hdr='Iface	Destination	Gateway 	Flags	RefCnt	Use	Metric	Mask		MTU	Window	IRTT'

  # (6a) THE READY SHAPE: wlan0 default route via a real gateway.
  if ! guest_can_route_to "${hdr}
wlan0	00000000	0202000A	0003	0	0	0	00000000	0	0	0
wlan0	0002000A	00000000	0001	0	0	0	00FFFFFF	0	0	0" 10.0.2.2; then
    echo "SELF-TEST FAIL (6a): a wlan0 default route must read as ready" >&2
    fail=1
  fi

  # (6b) THE MUST-NOT-BLOCK FIXTURE — the settled api-34 table verbatim from CI
  # run 30964250098, where the guest carries on-link routes and NO default route
  # in main. Rejecting it cost five lanes on every boot, so the predicate must
  # let it through. If this ever flips to NOT ready, the gate has gone back to
  # asking about default routes instead of about the relay.
  #
  # READY here means "nothing in the main table says the relay is unreachable",
  # NOT "the relay is reachable". CI run 31667128290 carried this exact table
  # while the app's default network had no IPv4 route and every socket got
  # ENETUNREACH. That is not a hole to be closed by tightening this predicate —
  # the main table cannot see the per-network tables — which is why the lane
  # disables the racy second network (once cellular routes) rather than trying
  # to detect it here, and why this check stays advisory.
  if ! guest_can_route_to "${hdr}
eth0	0000000A	00000000	0001	0	0	0	000000FF	0	0	0
wlan0	0002000A	00000000	0001	0	0	0	00FFFFFF	0	0	0" 10.0.2.2; then
    echo "SELF-TEST FAIL (6b): on-link routes covering 10.0.2.2 must read as" \
         "READY — this is the settled table CI run 30964250098 rejected" >&2
    fail=1
  fi

  # (6c) THE STATE THE LANE ACTUALLY DROVE INTO (run 30925179141): the guest is
  # up enough for adb but has no route to the relay at all, so setUpAll died on
  # ENETUNREACH two seconds in. This is the case the gate exists for, and the
  # corrected predicate must still catch it.
  if guest_can_route_to "${hdr}
lo	0000007F	00000000	0001	0	0	0	000000FF	0	0	0" 10.0.2.2; then
    echo "SELF-TEST FAIL (6c): loopback alone must read as NOT ready" >&2
    fail=1
  fi

  # (6d) A route that is up but covers a DIFFERENT network is not readiness:
  # matching must be on the relay address, never on "some route exists".
  if guest_can_route_to "${hdr}
wlan0	0001A8C0	00000000	0001	0	0	0	00FFFFFF	0	0	0" 10.0.2.2; then
    echo "SELF-TEST FAIL (6d): a 192.168.1.0/24 route must not satisfy a" \
         "10.0.2.2 target" >&2
    fail=1
  fi

  # (6e) A covering route on a DOWNED interface routes nothing. RTF_UP (0x1) is
  # the kernel's own opinion of whether the row is live, so it is a veto.
  if guest_can_route_to "${hdr}
wlan0	0002000A	00000000	0000	0	0	0	00FFFFFF	0	0	0" 10.0.2.2; then
    echo "SELF-TEST FAIL (6e): a covering route without RTF_UP is not ready" >&2
    fail=1
  fi

  # (6f) Empty / header-only / error output (adb raced the shell, the device
  # went offline) must read as NOT ready — fail closed, then keep waiting.
  if guest_can_route_to "" 10.0.2.2; then
    echo "SELF-TEST FAIL (6f): empty route output must read as NOT ready" >&2
    fail=1
  fi
  if guest_can_route_to "${hdr}" 10.0.2.2; then
    echo "SELF-TEST FAIL (6f2): a header-only table must read as NOT ready" >&2
    fail=1
  fi
  if guest_can_route_to "cat: /proc/net/route: No such file or directory" 10.0.2.2; then
    echo "SELF-TEST FAIL (6f3): an error string must read as NOT ready" >&2
    fail=1
  fi
  if guest_can_route_to "adb: device offline" 10.0.2.2; then
    echo "SELF-TEST FAIL (6f4): adb noise must read as NOT ready" >&2
    fail=1
  fi

  # (6g) relay_host_ipv4 — the gate can only reason about literal addresses.
  if [[ "$(relay_host_ipv4 'ws://10.0.2.2:7777')" != "10.0.2.2" ]]; then
    echo "SELF-TEST FAIL (6g): the relay host must parse out of the ws:// URL" >&2
    fail=1
  fi
  if [[ -n "$(relay_host_ipv4 'ws://localhost:7777')" ]]; then
    echo "SELF-TEST FAIL (6g2): a non-literal host must report 'cannot" \
         "evaluate' (empty), never a bogus address" >&2
    fail=1
  fi
  # (6h) LEADING-ZERO OCTETS. Bash arithmetic reads `010` as OCTAL 8, so a
  # permissive parser would silently wait for a route to 8.0.2.2 while claiming
  # to be waiting for 10.0.2.2 — a gate watching the wrong network and saying
  # nothing. `08`/`09` would additionally spray `value too great for base` on
  # stderr. Neither is a spelling this harness accepts.
  if [[ -n "$(relay_host_ipv4 'ws://010.0.2.2:7777')" ]]; then
    echo "SELF-TEST FAIL (6h): a leading-zero octet must be refused, not" \
         "reinterpreted as octal" >&2
    fail=1
  fi
  if [[ -n "$(relay_host_ipv4 'ws://10.0.09.2:7777')" ]]; then
    echo "SELF-TEST FAIL (6h2): an invalid octal octet must be refused" >&2
    fail=1
  fi
  if [[ "$(relay_host_ipv4 'ws://10.0.0.2:7777')" != "10.0.0.2" ]]; then
    echo "SELF-TEST FAIL (6h3): a legitimate bare 0 octet must still parse" >&2
    fail=1
  fi

  # (6i) THE NON-WI-FI QUESTION, on CI run 41322563075's own table: cellular
  # never registered and wlan0 carried the only route. That route still covers
  # the relay — the readiness read accepted it at 0s, after Wi-Fi was gone —
  # but it is NOT a route outside Wi-Fi, so it must never license the disable
  # nor, once Wi-Fi is disabled, read as ready.
  local only_wifi="${hdr}
wlan0	0002000A	00000000	0001	0	0	0	00FFFFFF	0	0	0"
  if guest_can_route_to "${only_wifi}" 10.0.2.2 'wlan*'; then
    echo "SELF-TEST FAIL (6i): a wlan0-only table must NOT read as a non-Wi-Fi" \
         "route — run 41322563075's disable would delete the only network" >&2
    fail=1
  fi
  if ! guest_can_route_to "${only_wifi}" 10.0.2.2; then
    echo "SELF-TEST FAIL (6i2): without the exclusion the same table must still" \
         "read as ready — the fixture above would prove nothing" >&2
    fail=1
  fi
  # (6j) …while the settled two-network table (6b's) IS one: eth0's 10.0.0.0/8
  # covers the relay with Wi-Fi excluded, alone or beside wlan0.
  if ! guest_can_route_to "${hdr}
eth0	0000000A	00000000	0001	0	0	0	000000FF	0	0	0
wlan0	0002000A	00000000	0001	0	0	0	00FFFFFF	0	0	0" 10.0.2.2 'wlan*' \
     || ! guest_can_route_to "${hdr}
eth0	0000000A	00000000	0001	0	0	0	000000FF	0	0	0" 10.0.2.2 'wlan*'; then
    echo "SELF-TEST FAIL (6j): an eth0 10.0.0.0/8 route must read as a" \
         "non-Wi-Fi route to 10.0.2.2" >&2
    fail=1
  fi
  # (6k) THE WIRING, which is where run 41322563075's defect lived: the
  # predicate was right and the disable ran without asking it. Read through the
  # install library's lexer (as (8) is), so a comment or a message naming the
  # disable is not a call: exactly one `svc wifi disable` runs, inside the
  # `cellular == 1` branch alone; `cellular=1` is set once, by the wait's
  # Wi-Fi-excluding check; and the same branch is what makes the readiness
  # verdict ignore Wi-Fi routes.
  local net_code disables gated cell_gate
  net_code="$(_app_install_code "${BASH_SOURCE[0]}" | cut -f2)"
  disables="$(grep -cE 'svc[[:space:]]+wifi[[:space:]]+disable' <<<"${net_code}" || true)"
  gated="$(awk '
    /^if \(\( cellular == 1 \)\); then$/ { on = 1; next }
    on && /^(elif|else|fi)([[:space:];]|$)/ { on = 0 }
    on && /svc[[:space:]]+wifi[[:space:]]+disable/ { d++ }
    on && /^  route_skip= *$/ { r++ }
    END { print d + 0, r + 0 }' <<<"${net_code}")"
  cell_gate="$(grep -B1 -xF '      cellular=1' "${BASH_SOURCE[0]}" | sed -n 1p)"
  if (( disables != 1 )) || [[ "${gated}" != "1 1" ]] \
     || [[ "$(grep -cxF '      cellular=1' "${BASH_SOURCE[0]}" || true)" != 1 ]] \
     || [[ "${cell_gate}" != "    if guest_can_route_to \"\${route_table}\" \"\${RELAY_HOST_IP}\" 'wlan*'; then" ]] \
     || ! grep -qxF "  route_skip='wlan*'" "${BASH_SOURCE[0]}" \
     || ! grep -qxF '  if guest_can_route_to "${route_table}" "${RELAY_HOST_IP}" "${route_skip}"; then' \
          "${BASH_SOURCE[0]}"; then
    echo "SELF-TEST FAIL (6k): \`svc wifi disable\` must run once, only once a" \
         "route outside Wi-Fi covers the relay, and the readiness verdict must" \
         "then ignore Wi-Fi (disables=${disables}, gated='${gated}'," \
         "gate='${cell_gate}')" >&2
    fail=1
  fi

  # (6l) guest_net_summary / guest_net_settled / guest_net_is_down — the state
  # the drive may start in. Records are in AOSP android-14's
  # ConnectivityService dump shape; the CI evidence is the unvalidated
  # cellular network of runs 44564452934 and 44690188907, which telephony
  # replaced ~258 s into the drive. Capability lists are whole variables, not
  # `${…/…/&}` edits: bash 5.2 reads `&` in a replacement as the match.
  local caps_cell='MMS&SUPL&DUN&FOTA&IMS&CBS&INTERNET&NOT_RESTRICTED&TRUSTED&NOT_VPN&VALIDATED&NOT_ROAMING&FOREGROUND&NOT_CONGESTED&NOT_SUSPENDED&NOT_VCN_MANAGED'
  local caps_unval='MMS&SUPL&DUN&FOTA&IMS&CBS&INTERNET&NOT_RESTRICTED&TRUSTED&NOT_VPN&NOT_ROAMING&FOREGROUND&NOT_CONGESTED&NOT_SUSPENDED&NOT_VCN_MANAGED'
  local caps_ims='IMS&NOT_RESTRICTED&TRUSTED&NOT_VPN&VALIDATED&NOT_ROAMING&FOREGROUND&NOT_CONGESTED&NOT_SUSPENDED&NOT_VCN_MANAGED'
  local caps_wifi='NOT_METERED&INTERNET&NOT_RESTRICTED&TRUSTED&NOT_VPN&NOT_ROAMING&FOREGROUND&NOT_CONGESTED&NOT_SUSPENDED&NOT_VCN_MANAGED'
  # nai <id> <ni> <transports> <capabilities> [<flags>] — one record line.
  nai() {
    printf '  NetworkAgentInfo{network{%s}  handle{437197393933}  ni{%s} created=2026-11-19T18:21:22.139Z Score(Policies : IS_VALIDATED ; KeepConnected : 0) %s  lp{{InterfaceName: eth0 LinkAddresses: [ 10.0.2.15/24 ] DnsAddresses: [ /10.0.2.3 ]}}  nc{[ Transports: %s Capabilities: %s LinkUpBandwidth>=2048Kbps SubscriptionIds: {1}]}  factorySerialNumber=3}' \
      "$1" "$2" "${5:-firstValidated=1s lastValidated=1s}" "$3" "$4"
  }
  local reqs='    Requests: REQUEST:3 LISTEN:20 BACKGROUND_REQUEST:0 total:23
      NetworkRequest [ REQUEST id=1, [ Capabilities: INTERNET&NOT_RESTRICTED&TRUSTED&VALIDATED Uid: 1000] ]
    Inactivity Timers:'
  local cell_ni='MOBILE[HSPA] CONNECTED extra: epc.tmobile.com'
  # net_dump <default-id> <record>... — a dump with those Current Networks,
  # followed by a section whose validated Wi-Fi record must not be read.
  net_dump() {
    local def="$1"; shift
    printf 'NetworkProviders for:\n  NetworkProviderInfo{name=TelephonyNetworkProvider}\n\n'
    printf 'Active default network: %s\n\nCurrent Networks:\n' "${def}"
    printf '%s\n' "$@"
    printf '\nNetwork Offers:\n%s\n' "$(nai 99 'WIFI CONNECTED extra: ' WIFI 'INTERNET&VALIDATED')"
  }
  local s settled_dump half noise
  settled_dump="$(net_dump 101 "$(nai 101 "${cell_ni}" CELLULAR "${caps_cell}")" "${reqs}")"
  s="$(guest_net_summary "${settled_dump}")"
  # (6l-a) THE STATE TO DRIVE IN: one validated cellular network, the default,
  # read from Current Networks alone.
  if [[ "${s}" != $'net 101 CELLULAR CONNECTED validated=1 internet=1 lingering=0\ndefault 101' ]] \
     || ! guest_net_settled "${s}" || guest_net_is_down "${s}"; then
    echo "SELF-TEST FAIL (6l-a): a lone validated cellular default must read as" \
         "settled and not down, from Current Networks alone (summary: ${s})" >&2
    fail=1
  fi
  # (6l-b) The summary is what the runner prints: no address, no interface.
  if grep -qE '10\.0\.2|eth0|tmobile' <<<"${s}"; then
    echo "SELF-TEST FAIL (6l-b): the summary leaked link properties: ${s}" >&2
    fail=1
  fi
  # (6l-c) THE STATE CI DROVE INTO: connected, cellular, alone — and
  # unvalidated. Its record still prints IS_VALIDATED and firstValidated=; only
  # the Capabilities token counts.
  s="$(guest_net_summary "$(net_dump 101 "$(nai 101 "${cell_ni}" CELLULAR "${caps_unval}")")")"
  if guest_net_settled "${s}"; then
    echo "SELF-TEST FAIL (6l-c): an unvalidated cellular network must NOT read" \
         "as settled — telephony replaces it mid-drive (summary: ${s})" >&2
    fail=1
  fi
  # (6l-d) A second internet network can take the default, and a Wi-Fi
  # default is the transport the lane removed.
  s="$(guest_net_summary "$(net_dump 101 "$(nai 101 "${cell_ni}" CELLULAR "${caps_cell}")" \
         "$(nai 102 'WIFI CONNECTED extra: ' WIFI "${caps_wifi}" '')")")"
  if guest_net_settled "${s}"; then
    echo "SELF-TEST FAIL (6l-d): a second internet network must NOT read as" \
         "settled (summary: ${s})" >&2
    fail=1
  fi
  s="$(guest_net_summary "$(net_dump 102 "$(nai 102 'WIFI CONNECTED extra: ' WIFI "${caps_wifi}&VALIDATED")")")"
  if guest_net_settled "${s}"; then
    echo "SELF-TEST FAIL (6l-d2): a Wi-Fi default must NOT read as settled" \
         "(summary: ${s})" >&2
    fail=1
  fi
  # (6l-e) Half-up and on-the-way-out networks are not settled: CONNECTING,
  # DISCONNECTED, lingering, or a default with no record of its own.
  for half in "$(nai 101 'MOBILE[HSPA] CONNECTING extra: epc.tmobile.com' CELLULAR "${caps_cell}")" \
              "$(nai 101 'MOBILE[HSPA] DISCONNECTED extra: epc.tmobile.com' CELLULAR "${caps_cell}")" \
              "$(nai 101 "${cell_ni}" CELLULAR "${caps_cell}" 'lingering firstValidated=1s')"; do
    s="$(guest_net_summary "$(net_dump 101 "${half}")")"
    if guest_net_settled "${s}"; then
      echo "SELF-TEST FAIL (6l-e): a network that is not CONNECTED and kept must" \
           "NOT read as settled (summary: ${s})" >&2
      fail=1
    fi
  done
  s="$(guest_net_summary "$(net_dump 103 "$(nai 101 "${cell_ni}" CELLULAR "${caps_cell}")")")"
  if guest_net_settled "${s}"; then
    echo "SELF-TEST FAIL (6l-e2): a default with no record must NOT read as" \
         "settled (summary: ${s})" >&2
    fail=1
  fi
  # (6l-f) Down: no default and no internet network — a non-internet one may
  # stay. A default of none beside a live internet network is not down yet.
  s="$(guest_net_summary "$(net_dump none "$(nai 100 "${cell_ni}" CELLULAR "${caps_ims}")")")"
  if ! guest_net_is_down "${s}" || guest_net_settled "${s}"; then
    echo "SELF-TEST FAIL (6l-f): no default and no internet network must read" \
         "as down and not settled (summary: ${s})" >&2
    fail=1
  fi
  s="$(guest_net_summary "$(net_dump none "$(nai 100 "${cell_ni}" CELLULAR "${caps_unval}")")")"
  if guest_net_is_down "${s}"; then
    echo "SELF-TEST FAIL (6l-f2): a listed internet network must NOT read as" \
         "down (summary: ${s})" >&2
    fail=1
  fi
  # (6l-g) adb noise and an empty read are neither down nor settled.
  for noise in '' 'adb: device offline' 'error: closed'; do
    s="$(guest_net_summary "${noise}")"
    if guest_net_is_down "${s}" || guest_net_settled "${s}"; then
      echo "SELF-TEST FAIL (6l-g): '${noise}' must read as neither down nor" \
           "settled (summary: ${s})" >&2
      fail=1
    fi
  done
  # (6l-h) adb's CRLF must not defeat the read.
  if ! guest_net_settled "$(guest_net_summary "${settled_dump//$'\n'/$'\r\n'}")"; then
    echo "SELF-TEST FAIL (6l-h): a CRLF dump of the settled state must read as" \
         "settled" >&2
    fail=1
  fi

  # (6m) THE SETTLE'S WIRING, through the same lexer as (6k): inside the
  # cellular branch, probing is turned off before data goes down, Wi-Fi and
  # data go down together and are waited on, data comes back, the settled
  # state is waited on, and not reaching it refuses to drive; data is cycled
  # nowhere else, and the EXIT trap puts the probing setting back.
  local settle_seq data_cycles cleanup_body cleanup_data
  cleanup_body="$(sed -n '/^cleanup() {$/,/^}$/p' "${BASH_SOURCE[0]}")"
  settle_seq="$(awk '
    /^if \(\( cellular == 1 \)\); then$/ { on = 1; next }
    on && /^(elif|else|fi)([[:space:];]|$)/ { on = 0 }
    !on { next }
    refuse_next { if (/net_unsettled/) printf "refuse "; refuse_next = 0 }
    /settings put global captive_portal_mode 0 / { printf "mode0 " }
    /svc[[:space:]]+wifi[[:space:]]+disable/ { printf "wifi-off " }
    /^ *data_off_pending=1$/ { printf "owed " }
    /svc[[:space:]]+data[[:space:]]+disable/ { printf "data-off " }
    /^ *while .*guest_net_is_down/ { printf "wait-down " }
    /svc[[:space:]]+data[[:space:]]+enable/ { printf "data-on " }
    /^ *data_off_pending=0$/ { printf "paid " }
    /^ *while .*guest_net_settled/ { printf "wait-settled " }
    /^ *if ! guest_net_settled/ { refuse_next = 1 }' <<<"${net_code}")"
  data_cycles="$(grep -cE 'svc[[:space:]]+data[[:space:]]+(en|dis)able' <<<"${net_code}" || true)"
  cleanup_data="$(awk '
    /^  if \(\( data_off_pending == 1 \)\); then$/ { on = 1; next }
    on && /^  fi$/ { on = 0 }
    /svc[[:space:]]+data[[:space:]]+(en|dis)able/ { printf "%s ", (on ? "guarded" : "bare") }' \
    <<<"${cleanup_body}")"
  if [[ "${settle_seq}" != 'mode0 wifi-off owed data-off wait-down data-on paid wait-settled refuse ' ]] \
     || (( data_cycles != 3 )) || [[ "${cleanup_data}" != 'guarded ' ]] \
     || ! grep -q 'settings put global captive_portal_mode "${captive_mode_prev}"' <<<"${cleanup_body}"; then
    echo "SELF-TEST FAIL (6m): the cellular branch must settle the network in" \
         "order, owing mobile data while it holds it down, and refuse an" \
         "unsettled one (seq='${settle_seq}', data cycles=${data_cycles});" \
         "cleanup must restore captive_portal_mode and re-enable data only" \
         "while it is owed (cleanup data='${cleanup_data}')" >&2
    fail=1
  fi

  # ---------------------------------------------------------------
  # (7) wifi_is_off — the read-back on the Wi-Fi disable. `svc wifi disable`
  # exits 0 whether or not it took effect, so this is the only thing that can
  # tell a real disable from a silent no-op.
  # ---------------------------------------------------------------
  if ! wifi_is_off '0'; then
    echo "SELF-TEST FAIL (7a): wifi_on=0 must read as OFF" >&2
    fail=1
  fi
  if ! wifi_is_off '0
'; then
    echo "SELF-TEST FAIL (7a2): a trailing newline must not defeat the read-back" >&2
    fail=1
  fi
  if ! wifi_is_off "$(printf '0\r\n')"; then
    echo "SELF-TEST FAIL (7a3): adb's CRLF must not defeat the read-back" >&2
    fail=1
  fi
  if wifi_is_off '1'; then
    echo "SELF-TEST FAIL (7b): wifi_on=1 must read as ON" >&2
    fail=1
  fi
  # `null` is the platform having no opinion, NOT a disabled radio. Reading it
  # as OFF would report success for a disable that never happened.
  if wifi_is_off 'null'; then
    echo "SELF-TEST FAIL (7c): 'null' must NOT read as OFF" >&2
    fail=1
  fi
  if wifi_is_off ''; then
    echo "SELF-TEST FAIL (7c2): empty output must NOT read as OFF" >&2
    fail=1
  fi
  if wifi_is_off 'error: closed'; then
    echo "SELF-TEST FAIL (7d): adb noise must NOT read as OFF" >&2
    fail=1
  fi
  if wifi_is_off 'adb: device offline'; then
    echo "SELF-TEST FAIL (7d2): adb noise must NOT read as OFF" >&2
    fail=1
  fi

  # ---------------------------------------------------------------
  # (8) A retry restores the app. A failed attempt's `flutter drive` teardown
  # uninstalls it, so a retry that did not put it back — flushed, and granted —
  # would run on the unflushed fresh install the next drive makes. The loop
  # needs a device, so this reads it: the retry branch, from the condition that
  # asks is_connect_flake to its `continue`, must call both. Read through the
  # install library's lexer, so a comment or a message naming them is not a
  # call, and a branch that can no longer be found fails rather than passes.
  # ---------------------------------------------------------------
  local branch
  # The reader DRAINS rather than `exit`s: an early exit leaves the writer
  # blocked on a closed pipe, and SIGPIPE under pipefail + errexit kills the
  # whole self-test with rc 141 and no message (23 of 40 back-to-back runs).
  branch="$(_app_install_code "${BASH_SOURCE[0]}" | awk -F'\t' '
    done { next }
    !on && /DRIVE_MAX_ATTEMPTS/ && /is_connect_flake/ { on = 1; next }
    on && $2 ~ /^[[:space:]]*continue[[:space:]]*$/ { on = 0; done = 1; next }
    on { print $2 }')"
  if [[ -z "${branch}" ]]; then
    echo "SELF-TEST FAIL (8): cannot find the connect-flake retry branch" >&2
    fail=1
  fi
  if ! grep -qE '(^|[^[:alnum:]_])install_app[[:space:]]' <<<"${branch}"; then
    echo "SELF-TEST FAIL (8a): the retry no longer restores the app through" \
         "install_app" >&2
    fail=1
  fi
  if ! grep -qE '(^|[^[:alnum:]_])grant_runtime_permissions([[:space:]]|$)' \
       <<<"${branch}"; then
    echo "SELF-TEST FAIL (8b): the retry no longer re-grants the runtime" \
         "permissions" >&2
    fail=1
  fi

  # ---------------------------------------------------------------
  # (9) The secret-leak gate CONTAINS as well as detects. e2e-android.yml
  # uploads the drive log and the logcat `if: failure()`, and a leak is a
  # failure — so unless the gate removes what it flagged, the lane publishes
  # exactly the line it went red on. Driven with a FAKE scanner (no device):
  # the gate's own logic is what is under test, not the patterns.
  # ---------------------------------------------------------------
  local fake_scan="${tmp}/fake-scan.sh" SECRET_SCAN log_a log_b want rc
  printf '%s\n' '#!/usr/bin/env bash' 'exit "${FAKE_SCAN_RC}"' > "${fake_scan}"
  SECRET_SCAN="${fake_scan}"
  log_a="${tmp}/gate-a.log"
  log_b="${tmp}/gate-b.log"
  # (9a) rc 1 removes EVERY scanned log; rc 3 (nothing scannable) and rc 0
  #      leave them; the scanner's verdict is returned unchanged in all three.
  for want in 1 3 0; do
    printf 'a\n' > "${log_a}"
    printf 'b\n' > "${log_b}"
    export FAKE_SCAN_RC="${want}"
    rc=0
    scan_logs_or_contain "${log_a}" "${log_b}" 2>/dev/null || rc=$?
    if (( rc != want )); then
      echo "SELF-TEST FAIL (9a): the gate returned ${rc} for a scanner rc of ${want}" >&2
      fail=1
    fi
    if (( want == 1 )); then
      if [[ -e "${log_a}" || -e "${log_b}" ]]; then
        echo "SELF-TEST FAIL (9a): a leak (rc 1) left a scanned log on disk for" \
             "the failure-artifact upload to publish" >&2
        fail=1
      fi
    elif [[ ! -e "${log_a}" || ! -e "${log_b}" ]]; then
      echo "SELF-TEST FAIL (9a): scanner rc ${want} removed a log it had no" \
           "leak to contain" >&2
      fail=1
    fi
  done
  unset FAKE_SCAN_RC

  # (9b) THE ORDER. The drive log is echoed into the job log — world-readable
  #      on a public repository — so the echo must sit AFTER the gate, and
  #      there must be exactly one. Both are read from this file's top-level
  #      lines (the fixture's own mentions are indented, so `^` skips them).
  #      The gate is log_privacy_gate, called on the real paths, and its body
  #      must be a call into logscan-gate.sh's logscan_gate — whose own
  #      --self-test pins the two arms, seal before scan and the fold — never a
  #      local re-implementation that could drift from the fleet's.
  local gate_line cat_line cat_count gate_body
  gate_line="$(grep -n '^log_privacy_gate /tmp/haven-soak/needles /tmp/adb-logcat.log ' \
                 "${BASH_SOURCE[0]}" | cut -d: -f1 | head -n 1)"
  cat_line="$(grep -n '^cat /tmp/flutter-drive.log' "${BASH_SOURCE[0]}" \
                | cut -d: -f1 | head -n 1)"
  cat_count="$(grep -c '^cat /tmp/flutter-drive.log' "${BASH_SOURCE[0]}" || true)"
  if [[ -z "${gate_line}" || -z "${cat_line}" ]]; then
    echo "SELF-TEST FAIL (9b): cannot find the top-level gate call and/or the" \
         "drive-log echo (gate='${gate_line}', cat='${cat_line}')" >&2
    fail=1
  elif (( cat_line < gate_line )); then
    echo "SELF-TEST FAIL (9b): the drive log is echoed at line ${cat_line}," \
         "before the log-privacy gate at line ${gate_line}: a leak would reach" \
         "the job log before the guard could fail" >&2
    fail=1
  fi
  if (( cat_count != 1 )); then
    echo "SELF-TEST FAIL (9b): expected exactly one top-level drive-log echo," \
         "found ${cat_count}" >&2
    fail=1
  fi
  if ! grep -qF 'log_privacy_gate /tmp/haven-soak/needles /tmp/adb-logcat.log "${FINAL_ATTEMPT_LOG}" /tmp/flutter-drive.log' \
       "${BASH_SOURCE[0]}"; then
    echo "SELF-TEST FAIL (9b): the real gate call no longer names the logcat," \
         "the final-attempt slice and the full drive log" >&2
    fail=1
  fi
  gate_body="$(sed -n '/^log_privacy_gate() {/,/^}/p' "${BASH_SOURCE[0]}" \
                 | grep -v '^[[:space:]]*#')"
  if ! grep -qF 'logscan_gate "${profile}" "${needle_dir}"' <<<"${gate_body}" \
     || grep -qE 'bash[[:space:]]+"\$\{(SECRET_SCAN|SCAN_LOGS)\}"|"\$\{bin\}" seal' <<<"${gate_body}"; then
    echo "SELF-TEST FAIL (9b): log_privacy_gate must be a call into logscan_gate," \
         "not a gate of its own" >&2
    fail=1
  fi
  if grep -qE 'if[[:space:]]+\[\[[[:space:]]+-x[[:space:]]' <<<"${gate_body}"; then
    echo "SELF-TEST FAIL (9b): a soft \`if [[ -x …\` scanner gate is back — an" \
         "unbuilt scanner would be skipped, not fatal" >&2
    fail=1
  fi
  # The containment mark a multi-target orchestrator's segment claim reads:
  # cleared with the captures, and written only when the gate contained a leak
  # and the transcript is gone — nothing else may lower a claim.
  if ! grep -qxF 'rm -f /tmp/adb-logcat.log /tmp/flutter-drive*.log "${LOGSCAN_CONTAINED_MARK}"' \
         "${BASH_SOURCE[0]}" \
     || (( "$(grep -cxF '    : > "${LOGSCAN_CONTAINED_MARK}"' "${BASH_SOURCE[0]}")" != 1 )) \
     || ! grep -B1 -xF '    : > "${LOGSCAN_CONTAINED_MARK}"' "${BASH_SOURCE[0]}" \
          | grep -qxF '  if (( scan_rc == 1 )) && [[ ! -e /tmp/flutter-drive.log ]]; then'; then
    echo "SELF-TEST FAIL (9b): the containment mark must be cleared with the" \
         "captures and written once, only for a contained leak whose transcript" \
         "is gone" >&2
    fail=1
  fi

  # ---------------------------------------------------------------
  # (9c) This runner's OWN call site into the gate: the SHARED fake
  #      haven-logscan (LOGSCAN_FAKE_BIN, injected through HAVEN_LOGSCAN_BIN,
  #      read at call time) parses the real binary's argv contract and records
  #      what it accepted, while the REAL scan-logs.sh and the REAL key-material
  #      floor run. Under test is the profile selection and what this runner
  #      adds — the drive floor, the proxy lane's floors, the callers'
  #      infrastructure endpoints, its three sinks — never the gate's arms, which logscan-gate.sh
  #      --self-test pins. A fake written here could only record what it was
  #      handed, so it would answer a renamed flag exactly as it answers a
  #      working one; tooling/logscan/tests/cli_contract.rs holds the shared one
  #      to the binary.
  # ---------------------------------------------------------------
  local fake_bin="${LOGSCAN_FAKE_BIN}" seal_argv="${tmp}/seal-argv" scan_argv="${tmp}/scan-argv"
  if [[ ! -x "${fake_bin}" ]]; then
    echo "SELF-TEST FAIL (9c): ${fake_bin} is missing or not executable; every" \
         "fixture below would exercise the gate's absent-binary arm instead of" \
         "its scanner arm and still pass" >&2
    fail=1
  fi
  local needles="${tmp}/needles" logcat="${tmp}/logcat.log"
  local drive_final="${tmp}/drive-final.log" drive_full="${tmp}/drive-full.log"
  mkdir -p "${needles}"
  : > "${needles}/default.needles.decl"
  export FAKE_SEAL_ARGV="${seal_argv}" FAKE_SCAN_ARGV="${scan_argv}"
  reset_gate_logs() {
    printf 'I/flutter ( 111): started\n' > "${logcat}"
    printf '00:03 +1: a scenario\n' > "${drive_final}"
    printf '===== attempt 1 =====\n00:03 +1: a scenario\n' > "${drive_full}"
    rm -f "${seal_argv}" "${scan_argv}" "${needles}/local-local.needles.json"
  }
  # gate_run <upstream> <profile-env> [<extra env assignments>...] — every call
  # pins the whole environment the gate reads (run 34766632019: inherited
  # Actions env broke a fixture that let it through). RELAY_URL is the value
  # this runner carries.
  gate_run() {
    local upstream="$1" profile_env="$2"
    shift 2
    rc=0
    (
      export GITHUB_RUN_ID= GITHUB_RUN_ATTEMPT= \
        HAVEN_E2E_RELAY_2= HAVEN_E2E_BLOSSOM_URLS= HAVEN_E2E_PROFILE_RELAYS= \
        HAVEN_E2E_LOCATION_RELAY= HAVEN_E2E_GATED_INBOX_RELAY= \
        HAVEN_E2E_GATED_STORE_PROBE= WIRE_GATED_UPSTREAM= HAVEN_E2E_DISCOVERY_RELAY= \
        WIRE_UPSTREAM="${upstream}" HAVEN_LOGSCAN_PROFILE="${profile_env}" \
        HAVEN_LOGSCAN=true HAVEN_LOGSCAN_BIN="${fake_bin}" RELAY_URL=ws://10.0.2.2:7788
      local kv
      for kv in "$@"; do export "${kv?}"; done
      log_privacy_gate "${needles}" "${logcat}" "${drive_final}" "${drive_full}"
    ) > "${tmp}/gate-out" 2>&1 || rc=$?
  }
  local -a host_needles=() host_floors=()
  mapfile -t host_needles < <(host_needle_args proxy)
  mapfile -t host_floors < <(host_needle_args host)
  local -a want_scan=(scan --manifest "${needles}/local-local.needles.json"
    --sink "logcat=${logcat}" --sink "drive=${drive_final},${drive_full}"
    --plants-in "drive=${drive_final}" --report /tmp/logscan-report.ndjson)
  local -a got=()
  # The recorder's upstream selects the proxy profile: the sidecar, the host
  # needles added, the Dart plants declared (never `--declared-plants none`),
  # RELAY_URL and the upstream exempted, the drive floor, e2e_combined's floors. The BARE
  # loopback host is exempted on its own account under both profiles — the
  # Flutter engine announces its Dart VM service on `http://127.0.0.1:<port>/`
  # in every logcat this runner captures (logscan-gate.sh states the claim).
  reset_gate_logs; gate_run ws://127.0.0.1:7777 ""
  mapfile -t got < "${seal_argv}"
  local -a want_seal=(seal --run-id local-local --decl "${needles}/default.needles.decl"
    "${host_needles[@]}"
    --exempt-endpoint ws://10.0.2.2:7788
    --exempt-endpoint ws://127.0.0.1:7788 --exempt-endpoint ws://10.0.2.2:7788
    --exempt-endpoint 127.0.0.1
    --exempt-endpoint ws://127.0.0.1:7777
    --floor drive=18
    --expect pubkey=3 --expect coordinate=4 --expect circle_name=1
    --expect petname=1 --expect nostr_group_id=1 --expect mls_group_id=1
    --expect event_id=3
    --out "${needles}/local-local.needles.json")
  if (( rc != 0 )) || [[ "$(printf '%s\n' "${got[@]}")" != "$(printf '%s\n' "${want_seal[@]}")" ]] \
     || [[ "${got[*]}" == *"--declared-plants"* ]]; then
    echo "SELF-TEST FAIL (9c proxy seal argv): rc ${rc}; got '${got[*]}', expected '${want_seal[*]}'" >&2
    fail=1
  fi
  mapfile -t got < "${scan_argv}"
  if [[ "$(printf '%s\n' "${got[@]}")" != "$(printf '%s\n' "${want_scan[@]}")" ]]; then
    echo "SELF-TEST FAIL (9c scan argv): got '${got[*]}', expected '${want_scan[*]}'" >&2
    fail=1
  fi
  # No upstream: the host profile — no sidecar read, the host needles and
  # their own floors, the same drive floor, none of e2e_combined's.
  reset_gate_logs; gate_run "" ""
  mapfile -t got < "${seal_argv}"
  want_seal=(seal --run-id local-local "${host_floors[@]}" --declared-plants none
    --exempt-endpoint ws://10.0.2.2:7788
    --exempt-endpoint ws://127.0.0.1:7788 --exempt-endpoint ws://10.0.2.2:7788
    --exempt-endpoint 127.0.0.1
    --floor drive=18
    --out "${needles}/local-local.needles.json")
  if (( rc != 0 )) || [[ "$(printf '%s\n' "${got[@]}")" != "$(printf '%s\n' "${want_seal[@]}")" ]]; then
    echo "SELF-TEST FAIL (9c host seal argv): rc ${rc}; got '${got[*]}', expected '${want_seal[*]}'" >&2
    fail=1
  fi
  # A stated profile wins over the upstream heuristic.
  reset_gate_logs; gate_run ws://127.0.0.1:7777 host
  mapfile -t got < "${seal_argv}"
  if (( rc != 0 )) || [[ "${got[*]}" == *"--decl "* || "${got[*]}" == *"--expect event_id=3"* \
     || "${got[*]}" != *"--declared-plants none"* ]]; then
    echo "SELF-TEST FAIL (9c stated profile): HAVEN_LOGSCAN_PROFILE=host must select the host profile; got '${got[*]}'" >&2
    fail=1
  fi
  # A caller's infrastructure endpoints are exempted, never declared.
  reset_gate_logs
  gate_run "" "" HAVEN_E2E_RELAY_2=ws://10.0.2.2:7778 HAVEN_E2E_BLOSSOM_URLS=http://10.0.2.2:3000,http://10.0.2.2:3002 \
    HAVEN_E2E_PROFILE_RELAYS=ws://10.0.2.2:7778,ws://10.0.2.2:7779
  mapfile -t got < "${seal_argv}"
  if (( rc != 0 )) || [[ "${got[*]}" != *" --exempt-endpoint ws://10.0.2.2:7778 --exempt-endpoint http://10.0.2.2:3000 --exempt-endpoint http://10.0.2.2:3002 --exempt-endpoint ws://10.0.2.2:7778 --exempt-endpoint ws://10.0.2.2:7779 --out "* ]] \
     || [[ "${got[*]}" == *"--host-decl relay_url"* || "${got[*]}" == *"--host-decl blossom_url"* ]]; then
    echo "SELF-TEST FAIL (9c caller endpoints): every configured endpoint must be an exempt endpoint and none a needle; got '${got[*]}'" >&2
    fail=1
  fi
  # The location relay as the app spells it; on a proxy lane also as the
  # recorder's log spells its route, and never that one without a recorder.
  reset_gate_logs; gate_run ws://127.0.0.1:7777 "" HAVEN_E2E_LOCATION_RELAY=ws://10.0.2.2:7789
  mapfile -t got < "${seal_argv}"
  if (( rc != 0 )) || [[ "${got[*]}" != *" --exempt-endpoint ws://10.0.2.2:7789 --exempt-endpoint ws://127.0.0.1:7789 "* ]]; then
    echo "SELF-TEST FAIL (9c location relay, proxy): both spellings must be exempt; got '${got[*]}'" >&2
    fail=1
  fi
  reset_gate_logs; gate_run "" "" HAVEN_E2E_LOCATION_RELAY=ws://10.0.2.2:7789
  mapfile -t got < "${seal_argv}"
  if (( rc != 0 )) || [[ "${got[*]}" != *" --exempt-endpoint ws://10.0.2.2:7789 "* ]] \
     || [[ "${got[*]}" == *"ws://127.0.0.1:7789"* ]]; then
    echo "SELF-TEST FAIL (9c location relay, host): only the app's spelling may be exempt; got '${got[*]}'" >&2
    fail=1
  fi
  # The gated inbox relay's two routes as the app spells them and, on a proxy
  # lane, as the recorder's log spells them, with the store they forward to.
  reset_gate_logs
  gate_run ws://127.0.0.1:7777 "" HAVEN_E2E_GATED_INBOX_RELAY=ws://10.0.2.2:7790 \
    HAVEN_E2E_GATED_STORE_PROBE=ws://10.0.2.2:7791 WIRE_GATED_UPSTREAM=ws://127.0.0.1:7778
  mapfile -t got < "${seal_argv}"
  local gated_endpoint
  for gated_endpoint in ws://10.0.2.2:7790 ws://10.0.2.2:7791 ws://127.0.0.1:7790 \
                        ws://127.0.0.1:7791 ws://127.0.0.1:7778; do
    if (( rc != 0 )) || [[ "${got[*]}" != *" --exempt-endpoint ${gated_endpoint} "* ]]; then
      echo "SELF-TEST FAIL (9c gated inbox relay): ${gated_endpoint} must be exempt; got '${got[*]}'" >&2
      fail=1
    fi
  done
  # The discovery relay as the app spells it and as the recorder's log does.
  reset_gate_logs; gate_run ws://127.0.0.1:7777 "" HAVEN_E2E_DISCOVERY_RELAY=ws://10.0.2.2:7792
  mapfile -t got < "${seal_argv}"
  if (( rc != 0 )) || [[ "${got[*]}" != *" --exempt-endpoint ws://10.0.2.2:7792 "* ]] \
     || [[ "${got[*]}" != *" --exempt-endpoint ws://127.0.0.1:7792 "* ]]; then
    echo "SELF-TEST FAIL (9c discovery relay, proxy): both spellings must be exempt; got '${got[*]}'" >&2
    fail=1
  fi
  # The call site contains: a leak verdict deletes every one of its sinks.
  reset_gate_logs; gate_run "" "" FAKE_SCAN_RC=1
  if (( rc != 1 )) || [[ -e "${logcat}" || -e "${drive_final}" || -e "${drive_full}" ]]; then
    echo "SELF-TEST FAIL (9c contains): a leak through this call site must be rc 1 with every sink removed (rc ${rc})" >&2
    fail=1
  fi
  unset FAKE_SEAL_ARGV FAKE_SCAN_ARGV

  # (9d) …and that drive floor stays derived from what the HOST prints, never
  #      from a transcript's length (run-integration-tests.sh holds its seal of
  #      this runner's slices to the same skeleton). The gate is
  #      `drive=<final>,<full>` and the floor SUMS a class's files, so the
  #      fixture is both slices of one attempt: the attempt banner,
  #      `Installing …`, the six `VMServiceFlutterDriver:` connect lines (two
  #      the `kPauseStart` branch `--start-paused` guarantees) and the verdict,
  #      interleaved with forwarded device chatter exactly as a real capture is
  #      — here CI run 41322563075's own, a drive that died in setUpAll. The
  #      floor may not exceed that sum, so the policy's 100, which reddened that
  #      run's 96 lines, cannot come back.
  local host_printed_re printed_final printed_full drive_floor
  host_printed_re='^(===== flutter drive attempt |Installing |VMServiceFlutterDriver: |All tests passed\.|Failure Details:)'
  printf '%s\n' \
    '===== flutter drive attempt 1/3 (rc=0, preconnect_stall=0) =====' \
    'Installing ../../../../../../tmp/scenario.apk...                    6.1s' \
    'D/FlutterGeolocator( 3887): Creating service.' \
    'VMServiceFlutterDriver: Connecting to Flutter application at <endpoint>' \
    'VMServiceFlutterDriver: Isolate found with number: <n>' \
    'VMServiceFlutterDriver: Isolate <n> is runnable.' \
    'VMServiceFlutterDriver: Isolate is paused at start.' \
    'VMServiceFlutterDriver: Attempting to resume isolate' \
    'I/flutter ( 3887): 00:00 +0: (setUpAll)' \
    'VMServiceFlutterDriver: Connected to Flutter application.' \
    'I/flutter ( 3887): 00:03 +0: (setUpAll) [E]' \
    'I/flutter ( 3887): 00:03 +0 -1: (tearDownAll)' \
    'All tests passed.' \
    'I/flutter ( 3887): 00:03 +1 -1: Some tests failed.' > "${tmp}/host-printed.full.drive.log"
  cp "${tmp}/host-printed.full.drive.log" "${tmp}/host-printed.final.drive.log"
  printed_full="$(grep -cE "${host_printed_re}" "${tmp}/host-printed.full.drive.log" || true)"
  printed_final="$(grep -cE "${host_printed_re}" "${tmp}/host-printed.final.drive.log" || true)"
  drive_floor="$(sed -n -E 's/^  local -a extra=\(--floor drive=([0-9]+)\) endpoints=\(\)$/\1/p' "${BASH_SOURCE[0]}")"
  if (( printed_final != 9 || printed_full != 9 )); then
    echo "SELF-TEST FAIL (9d drive floor): the two slices carry ${printed_final} and" \
         "${printed_full} host-printed line(s), not the 9 each every complete" \
         "transcript carries — the check below would be measuring the wrong thing" >&2
    fail=1
  elif [[ -z "${drive_floor}" ]] || (( drive_floor < 1 )) \
       || (( drive_floor > printed_final + printed_full )); then
    echo "SELF-TEST FAIL (9d drive floor): drive=${drive_floor:-none} is not within" \
         "the $(( printed_final + printed_full )) line(s) the host prints for the" \
         "two gated slices. A drive floor is calibrated to those lines alone; a" \
         "higher one is a transcript's length, which device chatter sets (CI run" \
         "41322563075). 'A test ran' is the scanner's proof_of_run, not this number." >&2
    fail=1
  fi

  # (10) NO RUN INHERITS THE PREVIOUS ONE'S CAPTURE. The shared /tmp paths are
  #      cleared before the earliest thing in this script that can exit, so a
  #      target that dies at an argument guard, in Phase 1's build or in Phase
  #      2's install leaves NOTHING for its caller's `cp` to file under its own
  #      name — run-integration-tests.sh and run-relay-management.sh both
  #      copy these paths per target, and
  #      until this landed the copy carried the PREVIOUS target's complete
  #      transcript, reporter progress line included.
  #
  #      Exercised against a DERIVED copy of THIS file (every `/tmp/` rewritten
  #      into a sandbox, nothing else changed), so the fixture cannot drift
  #      from the script it certifies, and paired with the same copy MINUS the
  #      removal line as its control: one property differs, and without that
  #      line the stale transcript survives. A control that stopped reproducing
  #      the defect — because the line was renamed out of the deletion's reach
  #      — reds here too, so the pin cannot go quietly vacuous.
  local sand="${tmp}/shared" derived="${tmp}/derived/tooling/e2e/ci"
  mkdir -p "${sand}" "${derived}"
  cp "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"/*.sh "${derived}/"
  local kept="${derived}/run-single-avd-scenario.sh" gutted="${derived}/gutted.sh"
  sed "s|/tmp/|${sand}/|g" "${BASH_SOURCE[0]}" > "${kept}"
  sed '\|^rm -f /tmp/adb-logcat\.log|d' "${BASH_SOURCE[0]}" \
    | sed "s|/tmp/|${sand}/|g" > "${gutted}"
  # stale_case <label> <script> <removed|survives> <want-rc> [argv...] — seed
  # both shared captures with a previous target's transcript, run a script that
  # dies before it captures anything of its own, and say what must be left.
  stale_case() {
    local label="$1" script="$2" want="$3" want_rc="$4" f src_rc=0
    shift 4
    printf '00:03 +1: THE PREVIOUS TARGET\nAll tests passed.\n' > "${sand}/flutter-drive.log"
    printf 'I/flutter ( 111): THE PREVIOUS TARGET\n' > "${sand}/adb-logcat.log"
    # The final-attempt slice is this runner's too, and it is the file the gate
    # reconciles the run's PLANTS against (`--plants-in drive=<final>`), so a
    # previous target's copy of it must not outlive that target either.
    printf '00:03 +1: THE PREVIOUS TARGET\n' > "${sand}/flutter-drive.final-attempt.log"
    bash "${script}" "$@" > "${tmp}/stale-out" 2>&1 || src_rc=$?
    if (( src_rc != want_rc )); then
      echo "SELF-TEST FAIL (10 ${label}): wanted the early-exit rc ${want_rc}, got ${src_rc} —" \
           "this fixture no longer exercises a run that died before its own capture began" >&2
      fail=1
    fi
    for f in flutter-drive.log adb-logcat.log flutter-drive.final-attempt.log; do
      if [[ "${want}" == removed && -e "${sand}/${f}" ]]; then
        echo "SELF-TEST FAIL (10 ${label}): ${f} survived a run that captured nothing," \
             "so a multi-target caller's \`cp\` would file the PREVIOUS target's" \
             "transcript under this target's name — complete, proof_of_run and all" >&2
        fail=1
      elif [[ "${want}" == survives && ! -e "${sand}/${f}" ]]; then
        echo "SELF-TEST FAIL (10 ${label}): the control (the removal line deleted) lost" \
             "${f} anyway, so fixture (10) is not measuring that line" >&2
        fail=1
      fi
    done
  }
  stale_case "usage guard"     "${kept}"   removed  2
  stale_case "project guard"   "${kept}"   removed  1 integration_test/x_test.dart
  stale_case "control"         "${gutted}" survives 1 integration_test/x_test.dart

  # (11) default_network_switches — counts only after the drive's first line,
  #      and reads a missing capture as none.
  printf '%s\n' \
    '11-20 12:00:00.000  500  520 D ConnectivityService: Switching to new default network  (100 -> 101)' \
    'I flutter : drive started' \
    '11-20 12:03:00.000  500  520 D ConnectivityService: Switching to new default network  (101 -> 102)' \
    '11-20 12:03:01.000  500  520 D ConnectivityService: Switching to new default network  (102 -> 101)' \
    > "${tmp}/switches.log"
  if [[ "$(default_network_switches "${tmp}/switches.log" 1)" != "2" ]]; then
    echo "SELF-TEST FAIL (11a): the switches after the drive began are not counted as 2" >&2
    fail=1
  fi
  if [[ "$(default_network_switches "${tmp}/switches.log" 0)" != "3" ]]; then
    echo "SELF-TEST FAIL (11b): from line 0 every switch is not counted" >&2
    fail=1
  fi
  if [[ "$(default_network_switches "${tmp}/absent.log" 0)" != "0" ]]; then
    echo "SELF-TEST FAIL (11c): a missing capture does not read as no switch" >&2
    fail=1
  fi

  if (( fail )); then
    echo "run-single-avd-scenario: SELF-TEST FAILED" >&2
    return 1
  fi
  echo "run-single-avd-scenario: self-test passed (connect flake caught; clean pass, real post-connect failure, and non-connect failure all correctly NOT retried; app-failure check scoped to the final attempt; the network gate admits a guest whose on-link routes cover the relay, still rejects one with no route to it, and is satisfied by neither loopback, a foreign subnet, a downed interface, nor adb noise; a wlan0-only table is not a route outside Wi-Fi while an eth0 10.0.0.0/8 one is, Wi-Fi is disabled once and only behind that check, and the readiness verdict then ignores Wi-Fi routes; the guest settles only on a lone validated cellular default network, read from Current Networks by the Capabilities token, never on an unvalidated, half-up, lingering, Wi-Fi or shared default nor on adb noise, and is down only with no internet network left; the cellular branch turns probing off, cycles Wi-Fi and data in order and refuses an unsettled network, and cleanup restores probing and re-enables mobile data a run died holding down; the Wi-Fi read-back accepts only a literal 0, never 'null' or adb noise; a connect-flake retry restores the app through install_app and re-grants; the secret-leak gate removes what it flags and nothing else; the log-privacy gate is one call into logscan-gate.sh that seals the host-printed drive floor, within the 9+9 lines of the two gated slices, under both profiles, takes the proxy profile with e2e_combined's floors when the recorder's upstream is exported and the host profile otherwise, honours a stated profile, exempts every endpoint its callers configure without declaring one, hands the logcat and both drive logs to the wrapper, contains on a leak, and the drive log is echoed only after it; a run that dies at an argument guard leaves NEITHER shared capture behind, so no multi-target caller can file the previous target's transcript under this one's name, and the same copy with that removal deleted still inherits it. The default-network switch count reads only what follows the drive's start. Phase 2's install barrier is app-install-lib.sh's, and its own --self-test pins it)."
  return 0
}

if [[ "${1:-}" == "--self-test" ]]; then
  run_self_test
  exit $?
fi

# The shared captures this run OWNS, cleared before ANYTHING that can fail.
#
# Every one of them is created by a redirect far below — logcat at the device
# handshake, the drive log before the retry loop — and every one of those
# redirects sits behind a guard that can exit first: the usage check below, the
# four helper/project checks, `adb logcat -c`, Phase 1's build, Phase 2's
# install. A caller that drives SEVERAL targets through this script
# (run-integration-tests.sh, run-relay-management.sh)
# copies these paths under each target's own name afterwards, so a target that
# died before its own capture began was handed the PREVIOUS target's
# transcript: a complete file, carrying that other target's reporter progress
# line, which clears the drive floor and satisfies the scanner's proof_of_run
# under a name it does not belong to.
#
# REMOVED rather than truncated, because an empty file is still a file: the
# `drive` class's line floor SUMS its files and its proof_of_run ORs them, so a
# zero-line transcript hides among real ones, and `--segments` would count it
# as a segment that arrived. The wrapper's own per-file check does refuse an
# empty capture — but as "a log was unreadable", never as "that target never
# drove". Absent is the state that is both true and legible, and the callers'
# `cp … || true` deliberately leaves it absent.
rm -f /tmp/adb-logcat.log /tmp/flutter-drive*.log "${LOGSCAN_CONTAINED_MARK}"

if [[ $# -lt 1 ]]; then
  echo "Usage: $0 <scenario-file>  |  $0 --self-test" >&2
  exit 2
fi

readonly SCENARIO_FILE="$1"
readonly RELAY_URL="${HAVEN_E2E_RELAY:-ws://10.0.2.2:7777}"
readonly DEVICE="emulator-5554"
readonly APK="/tmp/scenario.apk"
readonly DRIVER_FILE="test_driver/integration_test.dart"

# Resolve the haven/ project directory relative to this script's
# location so the workflow doesn't have to care about its cwd.
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/../../.." && pwd)"
readonly HAVEN_DIR="${repo_root}/haven"
readonly BUILD_APK="${HAVEN_DIR}/build/app/outputs/flutter-apk/app-debug.apk"
# Secret-leak guard (Security Rule #6) — run after the drive, before exit.
readonly SECRET_SCAN="${script_dir}/scan-logs-for-secrets.sh"
# The log-privacy gate's flag-on arm (Security Rule 15): the floor above plus
# the runtime identifier scanner, one call, one verdict — see log_privacy_gate.
readonly SCAN_LOGS="${script_dir}/scan-logs.sh"

if [[ ! -f "${HAVEN_DIR}/pubspec.yaml" ]]; then
  echo "ERROR: Haven project not found at ${HAVEN_DIR}" >&2
  exit 1
fi

if [[ ! -f "${HAVEN_DIR}/${DRIVER_FILE}" ]]; then
  echo "ERROR: ${DRIVER_FILE} missing — required by flutter drive" >&2
  exit 1
fi

if [[ ! -f "${SECRET_SCAN}" ]]; then
  echo "ERROR: secret-leak guard missing at ${SECRET_SCAN}" >&2
  exit 1
fi
if [[ ! -f "${SCAN_LOGS}" ]]; then
  echo "ERROR: log-privacy gate missing at ${SCAN_LOGS}" >&2
  exit 1
fi

cd "${HAVEN_DIR}"

# -----------------------------------------------------------------
# Logcat capture — runs from the moment we have a device until the
# script exits. The trap below kills it cleanly so the file is
# flushed for the failure-artifact upload step.
# -----------------------------------------------------------------
adb logcat -c
adb logcat -v threadtime > /tmp/adb-logcat.log &
readonly LOGCAT_PID=$!

# captive_portal_mode as the guest had it before the network settle changed it
# (empty until then). Put back on exit for the next target of a multi-target
# caller on the same device; the network it already validated keeps its own
# reading.
captive_mode_prev=""
# 1 while the settle holds mobile data down: a run that dies there would leave
# the next target of a multi-target caller with no route, failing for our cause.
data_off_pending=0
cleanup() {
  if kill -0 "${LOGCAT_PID}" 2>/dev/null; then
    kill "${LOGCAT_PID}" 2>/dev/null || true
  fi
  if (( data_off_pending == 1 )); then
    adb -s "${DEVICE}" shell svc data enable >/dev/null 2>&1 || true
  fi
  if [[ "${captive_mode_prev}" =~ ^[0-9]+$ ]]; then
    adb -s "${DEVICE}" shell settings put global captive_portal_mode "${captive_mode_prev}" \
      >/dev/null 2>&1 || true
  elif [[ -n "${captive_mode_prev}" ]]; then
    adb -s "${DEVICE}" shell settings delete global captive_portal_mode >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

# -----------------------------------------------------------------
# Phase 1 — Obtain the test APK.
#
# CI builds the APK in a SEPARATE, earlier workflow step (before the
# emulator boots) so the multi-GB Rust-NDK + Gradle compile peak
# never coincides with the running emulator + strfry container —
# that concurrent memory peak previously lost the GitHub-hosted
# runner mid-step (no logs, no artifacts; see
# docs/E2E_TROUBLESHOOTING.md). When that pre-built APK is present
# at ${APK} we skip straight to install.
#
# For LOCAL runs (where nobody pre-built the APK) we fall back to
# building it here, so the script stays runnable standalone.
#
# The APK embeds BOTH the production app and the scenario's test
# code (via `--target`), so `flutter drive --use-application-binary`
# installs + drives it with no further Gradle work.
# -----------------------------------------------------------------
if [[ -f "${APK}" ]]; then
  echo "Phase 1/4 — Using pre-built APK at ${APK} (skipping build)."
else
  echo "Phase 1/4 — No pre-built APK; building for ${SCENARIO_FILE}..."
  # This fallback compiles the app, so it must state the receive path.
  # `liveSyncEnabled` is `bool.fromEnvironment('HAVEN_LIVE_SYNC', defaultValue:
  # true)`: omitting the define here would hand a LOCAL run a different receive
  # path from the CI lane it is meant to reproduce, which is the worst possible
  # place for a silent difference (CI_HARDENING_BACKLOG.md A7). Required rather
  # than defaulted for the same reason CI requires it — a default is an answer
  # nobody gave. CI never reaches this branch: every lane stages a pre-built APK
  # at ${APK}, and the check lives HERE, not at the top of the script, so the
  # drive-only path (which cannot influence a compiled-in define) is unaffected.
  if [[ -z "${HAVEN_LIVE_SYNC:-}" ]]; then
    echo "ERROR: HAVEN_LIVE_SYNC is not set, and this local fallback is about" >&2
    echo "       to COMPILE the app. Unset means the Dart default (live-sync" >&2
    echo "       ON), not 'unspecified'. Export HAVEN_LIVE_SYNC=true|false to" >&2
    echo "       match the lane you are reproducing." >&2
    exit 2
  fi
  if [[ ! "${HAVEN_LIVE_SYNC}" =~ ^(true|false)$ ]]; then
    echo "ERROR: HAVEN_LIVE_SYNC must be exactly 'true' or 'false' (got '${HAVEN_LIVE_SYNC}')." >&2
    exit 2
  fi
  # `--target-platform android-x64`: the AVD is x86_64, so x64 is the only
  # ABI this APK runs on. It keeps cargokit from compiling the large debug
  # Rust lib for every ABI (a multi-ABI build + NDK strip has run the CI
  # runner out of disk). Matches the workflow's pre-built APK build.
  # Without it the app's default (its own loopback) is baked in, and a circle
  # the UI creates lands on a relay nothing in the emulator can reach.
  if [[ -z "${HAVEN_E2E_LOCATION_RELAY:-}" ]]; then
    echo "run-single-avd-scenario: set HAVEN_E2E_LOCATION_RELAY (e.g. ws://10.0.2.2:7789," \
         "with the relay also listening there — start-strfry.sh STRFRY_ALIAS_PORT=7789)" >&2
    exit 2
  fi
  location_define=(--dart-define=HAVEN_E2E_LOCATION_RELAY="${HAVEN_E2E_LOCATION_RELAY}")
  # HAVEN_GRADLE_DEPS-EXEMPT: a local run's fallback; every CI lane stages the APK its own build step made offline (/tmp/scenario.apk), so this build never runs there.
  flutter build apk \
    --debug \
    --target-platform android-x64 \
    --target="${SCENARIO_FILE}" \
    --dart-define=HAVEN_E2E_RELAY="${RELAY_URL}" \
    --dart-define=HAVEN_LIVE_SYNC="${HAVEN_LIVE_SYNC}" \
    ${location_define[@]+"${location_define[@]}"}
  cp "${BUILD_APK}" "${APK}"
  echo "Phase 1/4 — APK ready at ${APK}"
fi

# -----------------------------------------------------------------
# Phase 2 — Install on the action-booted device.
#
# Force-stop + uninstall any prior install FIRST, then install fresh
# (the `-r` is then a belt-and-suspenders no-op).
#
# Why not a plain `install -r`: the integration lane drives several
# targets against the SAME package (com.oblivioustech.haven) on one
# AVD. A target that mounts MapShell (e.g. app_test) starts Haven's
# background-location FOREGROUND service (flutter_foreground_task,
# START_STICKY). `install -r` does NOT clear it — Android keeps the
# sticky service and reconnects it to the NEXT target's Flutter engine,
# which keeps that app alive and busy and wedges `flutter drive`'s final
# `request_data` handshake. Observed as a ~25-min hang in keyring_test
# (a pure-FFI test that never touches location) until the job's 45-min
# cap, cancelling the whole lane. Uninstalling removes the package and
# every component — services included — so each target starts clean.
# Harmless for the single-target e2e_combined run (guarantees a fresh
# install). The leading force-stop/uninstall are best-effort: a missing
# package makes them exit non-zero, which `|| true` swallows.
#
# A fresh install is exactly what can relaunch MainActivity under the driver
# once its broadcast lands late, so nothing proceeds until the install's
# broadcasts are flushed — see install_fresh in app-install-lib.sh, which
# also owns the bound on that wait (INSTALL_BARRIER_SECS).
# -----------------------------------------------------------------
echo "Phase 2/4 — Installing APK on ${DEVICE}..."
install_fresh "${DEVICE}" "${APK}" || exit 1
echo "Phase 2/4 — Installed."

# -----------------------------------------------------------------
# Phase 3 — Pre-grant the runtime permissions Haven requests during
# its first MapShell mount, so Android's GrantPermissionsActivity
# dialog never pops up over the test's UI. Only dangerous-level
# permissions need (and accept) `pm grant`; install-time permissions
# from the manifest (FOREGROUND_SERVICE_*) are already active.
#
# ACCESS_BACKGROUND_LOCATION is deliberately NOT granted here — this
# scenario never exercises the background-share opt-in that requests
# it. It is omitted for scope, NOT because it cannot be granted.
#
# (This comment previously asserted that `pm grant` cannot grant it on
# API 30+. That is false, and the error is worth recording because it
# blocked a CI scenario for months. The permission IS `hardRestricted`
# in AOSP, but `adb install` sets
# INSTALL_ALL_WHITELIST_RESTRICTED_PERMISSIONS by default — only an
# explicit `--restrict-permissions` clears it — so the package is
# installer-exempt and the grant gate passes. The Android 11 rule that
# background location cannot be REQUESTED alongside foreground location
# governs `requestPermissions()` / GrantPermissionsActivity; `pm grant`
# never enters that path. Beware: the hard-restricted gate is a bare
# `return` after a `Log.e`, so a REJECTED grant still exits 0 — always
# verify with `dumpsys package`, never with `$?`. The
# `e2e-fgs-publish` lane carries a probe that records the empirical
# read-back on every run.)
# -----------------------------------------------------------------
# A function because a retried drive (Phase 4) has to put the grants back.
grant_runtime_permissions() {
  local perm
  for perm in \
    android.permission.ACCESS_FINE_LOCATION \
    android.permission.ACCESS_COARSE_LOCATION \
    android.permission.POST_NOTIFICATIONS
  do
    if adb -s "${DEVICE}" shell pm grant com.oblivioustech.haven "${perm}"; then
      echo "  granted ${perm}"
    else
      echo "  WARN: failed to grant ${perm} (continuing)"
    fi
  done
}
echo "Phase 3/4 — Granting runtime permissions on ${DEVICE}..."
grant_runtime_permissions
echo "Phase 3/4 — Permissions ready."

# -----------------------------------------------------------------
# THE GUEST NETWORK: ONE TRANSPORT, CHOSEN FROM WHAT ROUTES.
#
# Boot-completed is not network-ready (see guest_can_route_to): on a cold boot
# the app can reach `flutter drive` over adb and still have no route to the
# relay, which surfaces as an instant ENETUNREACH inside setUpAll rather than
# as anything the harness would recognise as an infrastructure fault. Wait
# here, where the message can say so, instead of paying for a whole drive to
# learn it. Waited for, not slept through: a warm boot pays nothing.
#
# The api-34 google_apis image normally brings up TWO networks that both NAT to
# the host alias: CELLULAR on eth0 (10.0.2.15/24) and WIFI on wlan0
# (10.0.2.16/24). Either would carry this lane, but Wi-Fi outscores cellular,
# so ConnectivityService makes it the default network — and its route install
# is racy. In CI run 31667128290 netd lost that race:
#
#   networkSetDefault(101)                                         04:48:29.166
#   networkAddRouteParcel(101, 0.0.0.0/0 via 10.0.2.2, wlan0)
#     -> ServiceSpecificException(101, "Network is unreachable")    04:48:30.220
#
# and never retried it. Wi-Fi stayed the default network for the rest of the
# boot with no IPv4 default route, so every app socket got ENETUNREACH — errno
# 101, the very error netd had logged — and the drive died in setUpAll two
# seconds in. The sibling live-sync lane won the same race on the same commit
# and passed, which is what makes it a race and not a defect. On a healthy boot
# the same install fails once with error 64 ("Machine is not on the network",
# the interface not yet in the network) and SUCCEEDS on the retry.
#
# Cellular needs none of that luck: it installed `0.0.0.0/0 via 10.0.2.2`
# cleanly on the failing boot too, and its DNS probe resolved. Nothing here
# wants Wi-Fi either — the app's only WorkManager constraint is
# `NetworkType.connected`, which cellular satisfies, and the B9 lane drops
# connectivity with airplane mode, which is transport-agnostic. So the second
# network is deleted rather than raced.
#
# BUT ONLY WHEN CELLULAR IS THERE TO KEEP. In CI run 41322563075 it never
# registered: Wi-Fi took the network id cellular holds on every other boot,
# netd routed wlan0 alone, and the unconditional disable left the guest with no
# network at all — while the readiness read that followed, "after 0s", found
# the wlan0 route the kernel had not cleared yet and called the guest ready. So
# the wait asks for a route OUTSIDE Wi-Fi, Wi-Fi is disabled only once one
# covers the relay, and from then on a Wi-Fi route is never readiness. A guest
# whose cellular never comes up pays the whole wait and keeps Wi-Fi, which is
# then the one network. The cellular wait is the readiness wait, so the worst
# case is GUEST_NET_TIMEOUT_SECS, then WIFI_OFF_TIMEOUT_SECS and
# NET_SETTLE_SECS below.
#
# READ BACK, NEVER ASSUMED: `svc wifi disable` exits 0 whether or not it took
# effect, so the state is re-read from `settings get global wifi_on`.
#
# AND THE ONE NETWORK MUST STAY. With the egress guard installed the cellular
# network fails validation, and ~258 s later telephony's data-stall recovery
# replaces it, killing every socket the drive had open (guest-net-lib.sh,
# "THE SETTLED GUEST NETWORK"; CI runs 44564452934 and 44690188907, mid-M11).
# So Wi-Fi goes off together with mobile data, `captive_portal_mode` 0 is set
# so the next network validates without probing, data comes back, and the
# drive starts only on a default network that is cellular, CONNECTED, VALIDATED
# and the only internet network. That is a state the harness establishes, not
# a heuristic about one, so it FAILS CLOSED: a guest that does not reach it
# within the bounds is an infrastructure fault named here, before a drive whose
# sockets would die mid-scenario and read as a product defect. The settle and
# end-of-drive lines print network ids, transports and flags only.
#
# WARN-AND-DRIVE, NOT FAIL-CLOSED — the route-readiness verdict below, and
# the Wi-Fi decision when cellular never came up. Those are a DIAGNOSTIC: they
# make an infrastructure fault legible, they do not make the network work. A readiness
# heuristic that hard-fails can only ever be as correct as its model of the
# guest's networking — and when that model was wrong (CI run 30964250098) the
# hard failure turned five healthy lanes red without driving a single test.
# Driving anyway costs one wasted drive in the genuinely-unready case, and the
# drive's own ENETUNREACH is caught below and relabelled as infrastructure, so
# the diagnostic survives while the false-red cannot recur. A guest that keeps
# Wi-Fi is the status quo ante, not a new failure. Skipped entirely when the
# relay host is not a literal address: the resolver is a different readiness
# question, and with no route to show for cellular, Wi-Fi is kept.
# -----------------------------------------------------------------
readonly GUEST_NET_TIMEOUT_SECS="${GUEST_NET_TIMEOUT_SECS:-120}"
readonly WIFI_OFF_TIMEOUT_SECS="${WIFI_OFF_TIMEOUT_SECS:-20}"
# From `svc data enable` to a validated default network. Both observed
# replacements took 3.05 s from teardown to CONNECTED.
readonly NET_SETTLE_SECS="${NET_SETTLE_SECS:-16}"
RELAY_HOST_IP="$(relay_host_ipv4 "${RELAY_URL}")"
readonly RELAY_HOST_IP
# 0 = the predicate ran and never saw a covering route; 1 = it ran and did;
# 2 = it never ran. Three states, not two, because the post-drive note below
# draws a different conclusion from each and "skipped" must not masquerade as
# "judged ready" — that would blame the predicate for a verdict it never gave.
net_ready=0
route_table=""
cellular=0
# The interfaces the readiness verdict ignores: Wi-Fi's, once it was disabled.
route_skip=""
guest_route_table() {
  # `|| true`d because adb itself fails while the device is still settling
  # ("device offline"); an unreadable table is simply not-ready, which the
  # predicate already reports, and the loop retries.
  adb -s "${DEVICE}" shell cat /proc/net/route 2>&1 | tr -d '\r' || true
}
if [[ -z "${RELAY_HOST_IP}" ]]; then
  echo "Guest network: relay host in '${RELAY_URL}' is not a literal IPv4," \
       "so there is no routing question to ask here — skipping the wait and" \
       "keeping Wi-Fi."
  net_ready=2
else
  echo "Waiting for a non-Wi-Fi guest route to ${RELAY_HOST_IP} on ${DEVICE} (up to ${GUEST_NET_TIMEOUT_SECS}s)..."
  net_waited=0
  while (( net_waited < GUEST_NET_TIMEOUT_SECS )); do
    route_table="$(guest_route_table)"
    if guest_can_route_to "${route_table}" "${RELAY_HOST_IP}" 'wlan*'; then
      cellular=1
      break
    fi
    sleep 2
    net_waited=$(( net_waited + 2 ))
  done
fi

wifi_state() {
  adb -s "${DEVICE}" shell settings get global wifi_on 2>/dev/null \
    | tr -d '\r' | head -n 1
}
# guest_net_summary of the guest's ConnectivityService state: ids, transports,
# states and flags, nothing else (see guest-net-lib.sh).
guest_net_state() {
  guest_net_summary "$(adb -s "${DEVICE}" shell dumpsys connectivity 2>&1 || true)"
}
net_unsettled() {
  echo "ERROR: $1 An infrastructure fault, not a product defect: refusing to" \
       "drive on a guest network that telephony will replace mid-drive." >&2
  echo "---- guest networks (last read) ----" >&2
  printf '%s\n' "${net_state:-}" >&2
  exit 1
}
if (( cellular == 1 )); then
  route_skip='wlan*'
  echo "A non-Wi-Fi route covers ${RELAY_HOST_IP} after ${net_waited}s;" \
       "disabling guest Wi-Fi on ${DEVICE} and replacing the cellular network" \
       "with one that stays..."
  captive_mode_prev="$(adb -s "${DEVICE}" shell settings get global captive_portal_mode \
    2>/dev/null | tr -d '\r' | head -n 1 || true)"
  adb -s "${DEVICE}" shell settings put global captive_portal_mode 0 >/dev/null 2>&1 || true
  captive_mode="$(adb -s "${DEVICE}" shell settings get global captive_portal_mode \
    2>/dev/null | tr -d '\r' | head -n 1 || true)"
  if [[ "${captive_mode}" != 0 ]]; then
    net_unsettled "captive_portal_mode read back '${captive_mode:-<unreadable>}', not 0, so the next network would probe through the egress guard and fail validation."
  fi
  adb -s "${DEVICE}" shell svc wifi disable >/dev/null 2>&1 || true
  data_off_pending=1
  adb -s "${DEVICE}" shell svc data disable >/dev/null 2>&1 || true
  wifi_waited=0
  wifi_on="$(wifi_state)"
  net_state="$(guest_net_state)"
  while (( wifi_waited < WIFI_OFF_TIMEOUT_SECS )) \
        && ! { wifi_is_off "${wifi_on}" && guest_net_is_down "${net_state}"; }; do
    sleep 2
    wifi_waited=$(( wifi_waited + 2 ))
    wifi_on="$(wifi_state)"
    net_state="$(guest_net_state)"
  done
  if ! wifi_is_off "${wifi_on}" || ! guest_net_is_down "${net_state}"; then
    net_unsettled "within ${WIFI_OFF_TIMEOUT_SECS}s of disabling Wi-Fi and mobile data the guest did not reach no-network (wifi_on=${wifi_on:-<unreadable>})."
  fi
  echo "  Wi-Fi off (wifi_on=0) and no network left after ${wifi_waited}s; re-enabling mobile data..."
  adb -s "${DEVICE}" shell svc data enable >/dev/null 2>&1 || true
  data_off_pending=0
  settle_waited=0
  net_state="$(guest_net_state)"
  while (( settle_waited < NET_SETTLE_SECS )) && ! guest_net_settled "${net_state}"; do
    sleep 2
    settle_waited=$(( settle_waited + 2 ))
    net_state="$(guest_net_state)"
  done
  if ! guest_net_settled "${net_state}"; then
    net_unsettled "within ${NET_SETTLE_SECS}s of re-enabling mobile data the default network was not a validated cellular network alone."
  fi
  settled_net="$(sed -n 's/^default //p' <<<"${net_state}")"
  echo "GUEST-NET-SETTLED: the drive starts on default network ${settled_net}" \
       "(cellular, validated, the only internet network) after ${settle_waited}s."
elif (( net_ready == 0 )); then
  echo "WARN: no route outside Wi-Fi covered ${RELAY_HOST_IP} within" \
       "${GUEST_NET_TIMEOUT_SECS}s — the emulator's cellular network never came" \
       "up (CI run 41322563075), an infrastructure fault. Keeping Wi-Fi as the" \
       "guest's one network: disabling it would leave none." >&2
fi

if (( net_ready == 0 )); then
  # Read after the disable: the table the drive meets, not the one before it.
  route_table="$(guest_route_table)"
  if guest_can_route_to "${route_table}" "${RELAY_HOST_IP}" "${route_skip}"; then
    net_ready=1
  fi
  if (( net_ready == 1 )); then
    echo "Guest network ready — a live route covers ${RELAY_HOST_IP}${route_skip:+ outside Wi-Fi}:"
    printf '%s\n' "${route_table}" | sed 's/^/  /'
  else
    echo "WARN: no live guest route covers ${RELAY_HOST_IP}${route_skip:+ outside Wi-Fi}," \
         "so the relay at ${RELAY_URL} may be" \
         "unreachable. Driving anyway — a drive that dies on 'Network is" \
         "unreachable' is reported below as infrastructure, not as a product" \
         "failure. If the suite passes, this warning was the heuristic being" \
         "wrong about the guest, not the guest being broken." >&2
    echo "---- guest routing table (last read) ----" >&2
    printf '%s\n' "${route_table}" >&2
  fi
fi

# -----------------------------------------------------------------
# Phase 4 — Drive the integration test via `flutter drive`, which
# skips Gradle entirely because `--use-application-binary` points
# at the APK we just installed. The dart-defines are deliberately
# NOT passed here — they were baked into the APK during Phase 1.
#
# The Dart test-reporter output (which phase failed, the EXCEPTION
# block, the stack) is captured into /tmp/flutter-drive.log via a
# plain REDIRECT — never `flutter drive ... | tee file`. See the
# comment on the drive invocation below for why a pipe here is a
# latent job-killer; the short version is that a pipe makes the
# shell wait for `tee` to see EOF, which a `timeout`-killed drive's
# orphaned `adb` children can defer indefinitely. The file is still
# written in real time and uploaded as a failure artifact; we `cat`
# it afterwards so the step console still shows it (the
# `reactivecircus/android-emulator-runner` action buffers step
# stdout until the script exits anyway, so a live `tee` never bought
# real-time console visibility to begin with).
# -----------------------------------------------------------------
# Per-drive timeout. `flutter drive` can hang AFTER the tests pass if the
# app never goes idle — e.g. a lingering foreground service or periodic
# timer blocking the final `request_data` result handshake. Unbounded, one
# hung drive consumes the entire job (observed: the 45-min cap fires and the
# whole lane is cancelled, masking every other target). `timeout` converts
# that into a fast, clearly-attributed per-target failure (rc 124) so the
# remaining targets still run and the log names the culprit. The generous
# default protects the long e2e_combined flow; the multi-target integration
# lane overrides it tighter via HAVEN_DRIVE_TIMEOUT (run-integration-tests.sh).
readonly DRIVE_TIMEOUT="${HAVEN_DRIVE_TIMEOUT:-20m}"
# How long SIGKILL follows the drive's SIGTERM at DRIVE_TIMEOUT.
readonly DRIVE_KILL_AFTER_SECS=30
# Bounded retry for flutter_driver CONNECT-phase flakes (see is_connect_flake).
# The cold-boot activity/engine recreate that GCs the app isolate mid-connect
# is transient and app-state-independent, so a relaunch clears it. Not of the
# same install, though: a failed attempt's `flutter drive` teardown uninstalls
# the app, so the retry restores it through install_app — a fresh install
# flushed as Phase 2's is, not the unflushed one the next drive would make —
# and puts the grants back. 3 total attempts mirrors flutter_tools' own
# driver-launch retry (flutter/flutter#68334) and issue #95063's N=2-3. ONLY a
# pure connect flake is retried — a genuine test failure fails the predicate,
# and a hang (rc 124/137) is excluded — so this can never mask a bug, and a
# retried attempt ends in seconds (a Collected isolate fails fast) or at the
# connect watchdog below, never at DRIVE_TIMEOUT.
readonly DRIVE_MAX_ATTEMPTS="${HAVEN_DRIVE_MAX_ATTEMPTS:-3}"
readonly DRIVE_RETRY_SETTLE_SECS="${HAVEN_DRIVE_RETRY_SETTLE_SECS:-5}"
# Validate the attempt count as a positive integer.
# A non-positive/garbage value would make the drive loop never enter and the
# script `exit 0` having run NOTHING — a silent false-green that disables the
# test. Fail loudly instead.
if ! [[ "${DRIVE_MAX_ATTEMPTS}" =~ ^[1-9][0-9]*$ ]]; then
  echo "ERROR: HAVEN_DRIVE_MAX_ATTEMPTS must be a positive integer, got" \
       "'${DRIVE_MAX_ATTEMPTS}'" >&2
  exit 2
fi

# Connect-phase watchdog. A separate, SHORTER deadline than DRIVE_TIMEOUT for
# the driver to reach "Connected to Flutter application." (its last connect-
# success action, strictly before any test runs). If it is not reached in time,
# the app isolate stalled BEFORE running any test code — the flag-on Android
# cold-emulator startup-capacity stall (heavier build → slower JIT warm-up →
# the isolate's resume RPC never gets serviced), a documented, non-deterministic
# infra failure (docs/E2E_TROUBLESHOOTING.md "Failure mode 3"), NOT a product
# bug (the identical Rust runs fine on iOS and flag-off Android). Rather than
# burn the full DRIVE_TIMEOUT and then fail unretried, the watchdog kills the
# stalled drive at this deadline so it is retried FAST with a fresh launch. A
# normal cold connect completes in << 2 min, so 5 min is generous headroom that
# never trips a healthy (if slow) launch, while sitting well under DRIVE_TIMEOUT
# so a genuine post-connect test hang is unaffected (it only fires pre-connect).
# THE WORST CASE of one invocation, every bounded wait at its bound, in seconds:
#
#     (DRIVE_MAX_ATTEMPTS-1) x (CONNECT_WATCHDOG_SECS + WATCHDOG_KILL_GRACE_SECS
#                               + INSTALL_BARRIER_SECS + DRIVE_RETRY_SETTLE_SECS)
#   + DRIVE_TIMEOUT + DRIVE_KILL_AFTER_SECS
#   + INSTALL_BARRIER_SECS + WIFI_OFF_TIMEOUT_SECS + GUEST_NET_TIMEOUT_SECS
#   + NET_SETTLE_SECS
#   + the unbounded adb and scan work
#
# A retried attempt is a pre-connect stall: the watchdog's deadline, 5 s for its
# TERM to take, the app's restore (a flushed fresh install when the failed
# attempt's teardown removed it), then the settle. Hangs are rc 124/137 and never
# retried, so the one attempt that can reach DRIVE_TIMEOUT is the last, plus its
# 30 s `--kill-after`. The install barrier (INSTALL_BARRIER_SECS, app-install-lib.sh)
# fails the run rather than driving when it reaches its bound, but one that
# drains just inside it does not. The Wi-Fi, route and settle bounds count their
# sleeps, so those loops' adb reads join the unbounded work (clear, installed-package
# probe, install, grants, secret scan, and a retry's restore): 15-28 s in run
# 34488512808's three single-target lanes. At the defaults the bounded terms are
# DRIVE_TIMEOUT + 1166 s.
#
# A single-target lane's wrapper must cover this sum plus whatever else it runs
# inside its deadline, or a run that stalls and then recovers on a full retry
# trips a blind outer SIGKILL that loses the failure diagnostics; e2e-android and
# e2e-profile substitute their values into it at their drive steps. A
# multi-target lane runs it once per target and cannot cover N of them, so its
# aggregate deadline is the reaper by design (e2e-integration and
# e2e-relay-management say so at theirs).
readonly CONNECT_WATCHDOG_SECS="${HAVEN_DRIVE_CONNECT_WATCHDOG_SECS:-300}"
readonly WATCHDOG_POLL_SECS="${HAVEN_DRIVE_WATCHDOG_POLL_SECS:-5}"
# How long the watchdog's SIGTERM gets before its SIGKILL.
readonly WATCHDOG_KILL_GRACE_SECS=5
if ! [[ "${CONNECT_WATCHDOG_SECS}" =~ ^[1-9][0-9]*$ ]]; then
  echo "ERROR: HAVEN_DRIVE_CONNECT_WATCHDOG_SECS must be a positive integer," \
       "got '${CONNECT_WATCHDOG_SECS}'" >&2
  exit 2
fi

# The literal the flutter_driver host prints as its LAST successful-connect
# action, strictly before any on-device test runs. Both the watchdog (below)
# and is_connect_flake key on its presence/absence.
readonly CONNECT_MARKER='Connected to Flutter application.'

# spawn_flutter_drive <log> — backgrounds one `flutter drive` under DRIVE_TIMEOUT,
# redirecting its output to <log>. Factored out (a) so the whole invocation lives
# in one place, and (b) as a seam: a future hermetic --self-test can override it
# with a synthetic drive (a `sleep` for a stall, an echo of CONNECT_MARKER for a
# connect) to exercise drive_with_connect_watchdog with no device. `$!` set by the
# `&` here remains readable by the caller after this function returns (bash keeps
# the last-background PID shell-global), so the caller reads `drive_pid=$!`. The
# watchdog control flow is currently validated by an external stubbed-drive
# simulation (pass / real-failure / stall / stall-then-recover).
spawn_flutter_drive() {
  timeout --kill-after="${DRIVE_KILL_AFTER_SECS}s" "${DRIVE_TIMEOUT}" flutter drive \
    --no-pub \
    --device-id "${DEVICE}" \
    --use-application-binary "${APK}" \
    --driver "${DRIVER_FILE}" \
    --target "${SCENARIO_FILE}" > "$1" 2>&1 &
}

# drive_with_connect_watchdog <attempt-log> — runs one `flutter drive` under
# BOTH the overall DRIVE_TIMEOUT and a shorter connect-phase watchdog. Sets two
# globals for the caller: `drive_rc` (the drive's exit code) and
# `preconnect_stall` (1 iff the watchdog killed it for never connecting).
#
# The drive runs backgrounded so a concurrent watchdog can monitor its live log
# (a plain `>` redirect writes in real time) for CONNECT_MARKER and kill it if
# the connect never lands. This never masks a real failure: the watchdog only
# fires when CONNECT_MARKER is ABSENT, which is provably before any test code
# ran (see is_connect_flake's rationale).
drive_with_connect_watchdog() {
  local log="$1"
  local stall_flag="${log}.stall"
  rm -f "${stall_flag}"
  drive_rc=0
  preconnect_stall=0

  spawn_flutter_drive "${log}"
  local drive_pid=$!

  (
    local waited=0
    while (( waited < CONNECT_WATCHDOG_SECS )); do
      sleep "${WATCHDOG_POLL_SECS}"
      waited=$(( waited + WATCHDOG_POLL_SECS ))
      # Drive already exited (connected+ran, or failed fast) — stand down.
      kill -0 "${drive_pid}" 2>/dev/null || exit 0
      # Connected — the test is running; let DRIVE_TIMEOUT govern from here.
      if grep -qF "${CONNECT_MARKER}" "${log}" 2>/dev/null; then
        exit 0
      fi
    done
    # Deadline hit. Stand down if the drive already exited, OR if it connected
    # in the sub-poll window between the final in-loop grep and now (re-check the
    # marker so a just-connected run is never mislabeled a stall — the boundary
    # false-positive guard).
    kill -0 "${drive_pid}" 2>/dev/null || exit 0
    if grep -qF "${CONNECT_MARKER}" "${log}" 2>/dev/null; then
      exit 0
    fi
    # Still not connected → a pre-connect stall. Mark it and kill the drive so
    # the loop retries fast instead of waiting out DRIVE_TIMEOUT.
    : > "${stall_flag}"
    echo "WATCHDOG: 'Connected to Flutter application.' not reached within" \
         "${CONNECT_WATCHDOG_SECS}s — killing a pre-connect stall." >> "${log}"
    kill -TERM "${drive_pid}" 2>/dev/null || true
    sleep "${WATCHDOG_KILL_GRACE_SECS}"
    kill -KILL "${drive_pid}" 2>/dev/null || true
  ) &
  local watchdog_pid=$!

  wait "${drive_pid}" 2>/dev/null || drive_rc=$?
  # Stop the watchdog if it is still waiting (drive finished on its own); a
  # no-op if it already stood down or fired.
  kill "${watchdog_pid}" 2>/dev/null || true
  wait "${watchdog_pid}" 2>/dev/null || true
  if [[ -f "${stall_flag}" ]]; then
    preconnect_stall=1
  fi
  rm -f "${stall_flag}"
}

echo "Phase 4/4 — Driving test on ${DEVICE} (timeout ${DRIVE_TIMEOUT}," \
     "connect-watchdog ${CONNECT_WATCHDOG_SECS}s, up to ${DRIVE_MAX_ATTEMPTS} attempt(s))..."
# Capture the drive's exit code without letting `set -e` abort before the
# secret scan runs. `timeout --kill-after` escalates to SIGKILL if flutter
# drive ignores the initial SIGTERM.
#
# Output goes to the log file via a plain REDIRECT, NOT `... | tee file`.
# A pipe makes the shell wait for the WHOLE pipeline — i.e. until `tee` sees
# EOF on stdin, which only happens once EVERY process holding the pipe's
# write-end has closed it. When `timeout` kills a hung `flutter drive`, the
# drive's orphaned `adb` children re-parent to init and keep that write-end
# open, so `tee` blocks forever and the `timeout` we rely on is silently
# defeated: the script hangs PAST its own bound until the 60-min JOB timeout
# SIGKILLs everything — before the `if: failure()` diagnostic + artifact
# steps can run, yielding a 1-hour "did not complete" with zero logs
# (observed: run 28056995601, e2e_android, ~47-min step hang). A `>` redirect
# has no reader to block: `timeout` waits only on its direct child, so the
# instant the drive is killed the script proceeds, the rc is captured, and
# the clean failure lets diagnostics upload. `cat` mirrors the log to the
# step console afterwards (the action buffers stdout until exit regardless).
# `--no-pub`: skip the implicit `flutter pub get` that `flutter drive`
# runs first. In CI the deps are already resolved (the workflow's "Get
# Flutter dependencies" step AND the APK build both ran `pub get`), and
# the network-egress guard rejects outbound :443 — so the implicit pub
# get's pub.dev advisory fetch
# (https://pub.dev/api/packages/archive/advisories) fails with "Network
# is unreachable" and aborts the entire drive BEFORE the app launches
# (root cause of run 28069207592: a clean ~2.5-min failure, no app, no
# relay traffic). Skipping it keeps the guarded run hermetic and faster;
# .dart_tool/package_config.json is already present so the drive needs no
# resolution. The local-run build branch above still resolves deps
# (no guard locally), so standalone runs are unaffected.
#
# The drive is wrapped in a bounded retry that re-runs ONLY a pure
# flutter_driver CONNECT-phase flake (is_connect_flake): the app isolate
# GC'd during the single non-retried checkHealth on cold boot, before any
# test ran. A genuine assertion failure fails the predicate and a hang (rc
# 124/137) is excluded, so neither is ever retried — real bugs and real
# hangs still fail fast with their true rc. Classification is per-attempt
# (on ${attempt_log}, not the accumulated log) so a real failure on a later
# attempt is never masked by an earlier attempt's connect flake.
drive_rc=0
attempt=1
: > /tmp/flutter-drive.log
# Where the drive begins in the logcat, for the failure summary's
# default-network count (default_network_switches).
drive_logcat_from="$(wc -l < /tmp/adb-logcat.log 2>/dev/null || echo 0)"
while (( attempt <= DRIVE_MAX_ATTEMPTS )); do
  attempt_log="/tmp/flutter-drive.attempt${attempt}.log"
  # Sets drive_rc + preconnect_stall (the watchdog kills a never-connecting
  # drive early so it fails fast instead of burning the full DRIVE_TIMEOUT).
  drive_with_connect_watchdog "${attempt_log}"

  # Accumulate every attempt's output (with a header) into the canonical
  # drive log that the secret scan + failure-artifact upload consume, so a
  # retry never discards the earlier attempt's evidence.
  #
  # Record where THIS attempt's slice begins first. The app-side failure check
  # after the loop must read only the FINAL attempt, for the same reason
  # `is_connect_flake` classifies per-attempt: a retried attempt's reporter
  # output stays in this file forever, so checking the accumulated log would
  # fail a genuinely green run on an earlier attempt's ghost evidence. The
  # window is real — a pre-connect stall is retried WITHOUT consulting
  # `is_connect_flake`, and reporter output precedes `CONNECT_MARKER` in a real
  # drive log, so attempt 1 can legitimately contain `Some tests failed.` and
  # still be retried.
  final_attempt_start="$(wc -c < /tmp/flutter-drive.log 2>/dev/null || echo 0)"
  {
    echo "===== flutter drive attempt ${attempt}/${DRIVE_MAX_ATTEMPTS}" \
         "(rc=${drive_rc}, preconnect_stall=${preconnect_stall}) ====="
    cat "${attempt_log}"
  } >> /tmp/flutter-drive.log

  if (( drive_rc == 0 )); then
    rm -f "${attempt_log}"
    break
  fi

  # Retry a CONNECT-PHASE failure — either (a) a pre-connect STALL the watchdog
  # killed for never reaching CONNECT_MARKER (cold-emulator startup-capacity
  # stall), or (b) a fast connect flake (is_connect_flake: a DriverError at
  # connect, e.g. a Collected isolate). BOTH are provably pre-test (no
  # CONNECT_MARKER, no reporter progress), so retrying with a fresh launch can
  # never mask a real regression. A genuine post-connect test failure/hang is
  # neither, so it surfaces with its true rc.
  if (( attempt < DRIVE_MAX_ATTEMPTS )) \
     && { (( preconnect_stall == 1 )) \
          || { (( drive_rc != 124 && drive_rc != 137 )) \
               && is_connect_flake "${attempt_log}"; }; }; then
    if (( preconnect_stall == 1 )); then
      echo "WARN: flutter drive for ${SCENARIO_FILE} hit a PRE-CONNECT STALL" \
           "(attempt ${attempt}/${DRIVE_MAX_ATTEMPTS}, rc=${drive_rc}) — the" \
           "app isolate never reached 'Connected to Flutter application.'" \
           "within ${CONNECT_WATCHDOG_SECS}s and no on-device test ran (likely" \
           "a cold-emulator startup-capacity stall); force-stopping," \
           "restoring the app if its teardown removed it, and retrying with a" \
           "fresh launch." >&2
    else
      echo "WARN: flutter drive for ${SCENARIO_FILE} hit a flutter_driver" \
           "CONNECT-phase flake (attempt ${attempt}/${DRIVE_MAX_ATTEMPTS}," \
           "rc=${drive_rc}) — the app never reached 'Connected to Flutter" \
           "application.' and no on-device test ran; force-stopping," \
           "restoring the app its teardown removed, and retrying." >&2
    fi
    rm -f "${attempt_log}"
    adb -s "${DEVICE}" shell am force-stop com.oblivioustech.haven || true
    # A failed attempt's `flutter drive` teardown stops AND uninstalls the app
    # (flutter_tools drive_service.dart stop(): stopApp, then uninstallApp), so
    # the next drive's own install would be a fresh one — unflushed, and without
    # the grants, which went with the package. After a watchdog kill the
    # teardown may not have run, and install_app then only replaces.
    if ! install_app "${DEVICE}" "${APK}"; then
      echo "ERROR: could not restore ${APK} before attempt $(( attempt + 1 ))" \
           "(see the ERROR above), so not retrying on an unflushed install." >&2
      break
    fi
    grant_runtime_permissions
    sleep "${DRIVE_RETRY_SETTLE_SECS}"
    attempt=$(( attempt + 1 ))
    continue
  fi

  rm -f "${attempt_log}"
  break
done

# The settle's own proof in CI: the network the drive ended on, against the
# one it started on. A diagnostic, never a verdict.
if [[ -n "${settled_net:-}" ]]; then
  net_state="$(guest_net_state)"
  end_net="$(sed -n 's/^default //p' <<<"${net_state}")"
  if [[ "${end_net}" == "${settled_net}" ]]; then
    echo "GUEST-NET-END: the drive ended on default network ${end_net}, the one it started on."
  else
    echo "GUEST-NET-END: the default network CHANGED during the drive" \
         "(${settled_net} -> ${end_net:-<unreadable>}); sockets opened before the" \
         "change died with it — read connection failures below as that first." >&2
    printf '%s\n' "${net_state}" >&2
  fi
fi

if (( preconnect_stall == 1 )); then
  echo "ERROR: flutter drive for ${SCENARIO_FILE} never connected within" \
       "${CONNECT_WATCHDOG_SECS}s on the last attempt that ran (pre-connect" \
       "stall, rc=${drive_rc}); treating as a target failure." >&2
elif (( drive_rc == 124 || drive_rc == 137 )); then
  echo "ERROR: flutter drive for ${SCENARIO_FILE} exceeded ${DRIVE_TIMEOUT}" \
       "and was killed (rc=${drive_rc}); treating as a target failure." >&2
fi

# The FINAL attempt's slice of the accumulated drive log (see
# final_attempt_start, above). Produced BEFORE the gate because it is one of
# the gate's sinks: positive controls are reconciled against the attempt that
# actually ran, while needles are searched in every attempt's output.
readonly FINAL_ATTEMPT_LOG=/tmp/flutter-drive.final-attempt.log
attempt_slice_after /tmp/flutter-drive.log "${final_attempt_start:-0}" \
  > "${FINAL_ATTEMPT_LOG}"

# -----------------------------------------------------------------
# Log-privacy gate (CLAUDE.md Security Rules 6 and 15). Scan the captured
# logcat + drive logs for key material (e.g. keyring-core dumping the
# SQLCipher DB-key bytes at DEBUG) and — on the lane that sets
# HAVEN_LOGSCAN=true — for every identifier the run declared, in every
# encoding. This runs REGARDLESS of the test's own pass/fail, so a leak
# can't ride along on a green run — a hit fails the scenario even when the
# test itself passed. A hit also REMOVES every scanned log
# (log_privacy_gate), and the drive log is echoed only below it: the job
# log is world-readable, and the upload that a failure triggers must find
# nothing to publish.
# -----------------------------------------------------------------
echo "Scanning E2E logs for secret material and declared identifiers..."
scan_rc=0
log_privacy_gate /tmp/haven-soak/needles /tmp/adb-logcat.log "${FINAL_ATTEMPT_LOG}" /tmp/flutter-drive.log || scan_rc=$?
if (( scan_rc != 0 )); then
  if (( scan_rc == 1 )) && [[ ! -e /tmp/flutter-drive.log ]]; then
    : > "${LOGSCAN_CONTAINED_MARK}"
  fi
  echo "ERROR: log-privacy gate failed (rc ${scan_rc}) — see the line(s) above." >&2
  exit 1
fi
cat /tmp/flutter-drive.log || true

# -----------------------------------------------------------------
# Trust the APP, not the exit code.
#
# `flutter drive` exits 0 on a failed test whenever the failure happened
# outside a `testWidgets` body: `package:integration_test` only records
# per-test results from those bodies, so a `setUpAll` / `tearDownAll`
# failure never reaches the map `integrationDriver()` checks, and the
# driver cheerfully reports "All tests passed." In CI run 30753193231
# that made `e2e_profile_android` GREEN while its setUpAll threw — the
# same scenario failed correctly on iOS, which runs under `flutter test`.
#
# So a zero exit code is necessary, not sufficient. See drive-log-lib.sh.
# Scoped to the FINAL attempt only (FINAL_ATTEMPT_LOG, above).
# -----------------------------------------------------------------

# The other half of the warn-and-drive network gate. If the drive really did
# die because the guest had no route to the relay, say so HERE, where the
# evidence is, instead of leaving it to read as a product failure. This only
# ever relabels: the exit code is untouched below, so an unreachable relay is
# still a red lane — it is simply a red lane that names its own cause.
if grep -aqF 'Network is unreachable' "${FINAL_ATTEMPT_LOG}" 2>/dev/null; then
  case "${net_ready}" in
    1) net_gate_note="the readiness wait had judged the guest READY, which it"
       net_gate_note+=" can only ever do from the MAIN routing table — not the"
       net_gate_note+=" per-network table the app's default network actually"
       net_gate_note+=" uses. Do NOT widen guest_can_route_to; it is already"
       net_gate_note+=" maximally permissive. Read netd's"
       net_gate_note+=" networkAddRouteParcel/networkSetDefault lines in the"
       net_gate_note+=" logcat artifact: run 31667128290 failed because the"
       net_gate_note+=" default network never got an IPv4 default route" ;;
    2) net_gate_note="the readiness wait was SKIPPED (the relay host is not a"
       net_gate_note+=" literal IPv4), so no predicate is implicated — look at"
       net_gate_note+=" name resolution on the guest, not at guest_can_route_to" ;;
    *) net_gate_note="the readiness wait warned about exactly this before"
       net_gate_note+=" driving" ;;
  esac
  echo "NOTE: the drive failed with 'Network is unreachable' — the guest had" \
       "no route to the relay at ${RELAY_URL}. This is an INFRASTRUCTURE" \
       "fault (the emulator's network never came up), not a product defect;" \
       "${net_gate_note}." >&2
  # `|| true` is NOT cosmetic under `set -o pipefail`: `head -3` closes the pipe
  # after three lines, grep dies of SIGPIPE, pipefail propagates 141, and errexit
  # would abort the script HERE — before the app-side failure check below runs
  # and before the real drive_rc is returned. Every sibling guards the same
  # construct (drive-log-lib.sh's failure_evidence, run-b5's marker dump).
  grep -aF 'Network is unreachable' "${FINAL_ATTEMPT_LOG}" 2>/dev/null \
    | head -3 >&2 || true
fi
if (( drive_rc != 0 )) || drive_log_reports_test_failure "${FINAL_ATTEMPT_LOG}"; then
  echo "NOTE: the guest switched its default network" \
       "$(default_network_switches /tmp/adb-logcat.log "${drive_logcat_from:-0}")" \
       "time(s) while the drive ran ('ConnectivityService: Switching to new" \
       "default network' in the logcat). A wait that timed out right after a" \
       "switch may have been waiting on a socket the old network carried." >&2
fi
if (( drive_rc == 0 )) && drive_log_reports_test_failure "${FINAL_ATTEMPT_LOG}"; then
  echo "ERROR: flutter drive for ${SCENARIO_FILE} exited 0, but the ON-DEVICE" \
       "suite reported failures. This is the integration_test/integrationDriver" \
       "blind spot (a failure outside a testWidgets body — typically setUpAll —" \
       "is never reported to the driver), NOT a harness quirk to be ignored." >&2
  echo "---- app-side failure evidence (final attempt) ----" >&2
  drive_log_failure_evidence "${FINAL_ATTEMPT_LOG}" >&2
  exit 1
fi
# A passing drive must also show every scenario its lane registers ran to its
# end (tooling/e2e/expected_drive_markers.txt): a body that never executed
# reports nothing, and integrationDriver names no test.
if (( drive_rc == 0 )); then
  marker_rc=0
  missing_markers=$(drive_log_missing_markers "${FINAL_ATTEMPT_LOG}" "${SCENARIO_FILE}" \
    "${HAVEN_LIVE_SYNC:-}") || marker_rc=$?
  if (( marker_rc != 0 )); then
    echo "ERROR: flutter drive for ${SCENARIO_FILE} passed, but the end marker of" \
         "these scenario(s) is not in its log (rc=${marker_rc}; 2 = cannot judge):" \
         "${missing_markers//$'\n'/ }" >&2
    exit 1
  fi
fi

exit "${drive_rc}"
