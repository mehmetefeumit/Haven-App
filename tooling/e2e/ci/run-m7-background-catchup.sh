#!/usr/bin/env bash
#
# M7-E runtime-proof orchestrator for the `background-catchup` CI lane
# (docs/M7_BACKGROUND_SHARING.md D6). Proves the Android WorkManager background
# catch-up worker at RUNTIME on the action-booted emulator-5554, across four
# phases against PERSISTENT job + app state (which is exactly why this is a
# separate lane from run-integration-tests.sh — that lane force-stops +
# uninstalls between targets, both of which strip JobScheduler jobs).
#
#   Phase A  isolate-bootstrap AND DELIVERY proof: install the setup APK, drive
#            it to the armed state (real keyring + identity + circle + seeded
#            peer + consent + registered task), go COLD, force-run the job, and
#            assert the worker booted (bootstrap ok), swept (sweep complete:)
#            with circles>=1, AND decrypted the seeded peer location
#            (locations>=1 && relayErrors==0) — see "cold-process relay
#            reachability" below.
#   Phase B  reboot re-arm: reboot the guest, wait for boot, BOUNDED-poll that
#            WorkManager re-scheduled the job (A6), assert BootResumeReceiver is
#            runtime-resolvable for BOOT_COMPLETED and MY_PACKAGE_REPLACED (the
#            plugin RebootReceiver absent), then force-run again.
#   Phase C1 pending-wipe no-op: install the wipe APK, drive, go cold, force-run,
#            assert the gate-2 marker AND strfry silence (zero relay activity).
#   Phase C2 leaked-wake no-op: install the disable APK, drive, go cold,
#            force-run, assert the gate-1 marker AND strfry silence.
#
# # Cold-process relay reachability (why Phase A CAN assert decrypt)
#
# The worker runs in a fresh process (produced with `am kill`, NOT force-stop —
# force-stop strips scheduled jobs). The debug-only ws:// loopback opt-in
# (`allow_ws_loopback_for_test`, an in-memory OnceLock with NO on-disk form,
# unlike the keyring which persists in the Android Keystore) is therefore NOT
# inherited by that process.
#
# Until 2026-08-03 that ended the story: the cold worker rejected the plaintext
# `ws://10.0.2.2:7777` CI relay in `validate_single_relay_url` before opening a
# socket, its sweep returned locations=0,relayErrors=1 (CI run 30792258968), and
# the lane could only assert bootstrap. `M7_REQUIRE_DECRYPT` existed to assert
# delivery but defaulted to 0 and was set in NO workflow, because at 1 it failed
# by construction — the lane proved less than its name implied
# (docs/CI_HARDENING_BACKLOG.md B2).
#
# The three m7_worker_* targets now register a CI-only WorkManager dispatcher
# (`m7CiCallbackDispatcher`, haven/integration_test/e2e/_lib/m7_worker_ci_oneoff.dart)
# which installs the opt-in IN the cold process and then runs the PRODUCTION
# wake body (`runBackgroundCatchupWake`) unmodified. So Phase A now hard-asserts
# DELIVERY — the peer kind-445 the setup drive seeded was fetched, decrypted and
# applied by a background wake — and M7_REQUIRE_DECRYPT DEFAULTS TO 1.
#
# Two corollaries worth keeping in mind before weakening any of this:
#   * The C1/C2 negative phases' "strfry silence" now proves the GATE. Before
#     the opt-in reached the cold process, a leaked wake could not have reached
#     the relay even with every gate open, so the silence was over-determined.
#   * The seeded kind-445 carries a NIP-40 expiration of 228 s
#     (LOCATION_MESSAGE_RETENTION_SECS), and the worker's relay pool drops an
#     event past it on receipt, with no grace — the sweep then sees nothing
#     and `locations` reads 0. `M7_DECRYPT_FRESHNESS_S` bounds seed→sweep so
#     an aged-out seed is reported as lane timing, never as a delivery
#     regression (observed seed→sweep across six 2026-08 runs: 11-63 s).
#
# Set M7_REQUIRE_DECRYPT=0 only for a local run against a relay the cold worker
# genuinely cannot reach; CI pins it to 1 and
# scripts/ci/check_m7_background_delivery_assertion.sh fails the build if the
# lane's row stops doing so.
#
# # Marker strings
#
# The greps below are VERBATIM literals of the public consts in
# haven/lib/src/services/background_catchup_worker.dart (kCatchupWorker*Marker).
# Change a marker there, change it here AND in the unit test TOGETHER — a lone
# edit silently breaks this lane.
#
# # Why a checked-in script
#
# The reactivecircus/android-emulator-runner action runs each line of a
# multi-line `script:` in its own `sh -c`, dropping shell state (cd, vars, PIDs).
# Wrapping the whole flow in one `bash <path>` keeps it coherent — same rationale
# as the sibling tooling/e2e/ci scripts.
#
# Usage (CI — prebuilt APKs passed in, in setup/wipe/disable order):
#   bash tooling/e2e/ci/run-m7-background-catchup.sh \
#     /tmp/integration-apks/m7_worker_setup_test.apk \
#     /tmp/integration-apks/m7_worker_pending_wipe_test.apk \
#     /tmp/integration-apks/m7_worker_disable_test.apk
#
# Usage (LOCAL — omit any/all args to build that target on demand, like
# run-integration-tests.sh; NOTE: builds with the emulator up, an OOM risk):
#   bash tooling/e2e/ci/run-m7-background-catchup.sh
#
# Required env (set by the workflow before invoking):
#   HAVEN_E2E_RELAY   ws:// URL of the strfry relay (default ws://10.0.2.2:7777).
#
# Optional env:
#   M7_REQUIRE_DECRYPT      1 (DEFAULT) => hard-assert Phase-A delivery
#                           (locations>=1 && relayErrors==0). 0 downgrades it to
#                           evidence-only; CI pins 1 (see the section above).
#   M7_DECRYPT_FRESHNESS_S  Max seconds between the setup drive finishing (peer
#                           kind-445 seeded) and the sweep, above which the
#                           seeded event may have aged past its NIP-40 window
#                           and been dropped by the relay pool (default 180;
#                           the pool's hard limit is 228, with no grace).
#   HAVEN_DRIVE_TIMEOUT     per-drive `timeout` (default 10m).
#   M7_BOOT_TIMEOUT         reboot boot-completed bound in s (default 300).
#   M7_JOB_REARM_TIMEOUT    post-boot job re-schedule bound in s (default 60, A6).
#   M7_MARKER_TIMEOUT       per-phase worker-marker ceiling in s (default 240).
#   M7_FORCE_RUN_ROUND_POLL retry-loop inter-round poll in s (default 4; keep it
#                           below the ~10s app-freezer window — force_run_until_marker).
#   STRFRY_IMAGE, STRFRY_* — forwarded to start-strfry.sh / stop-strfry.sh.
#
# Side effects: writes /tmp/m7-logs/ (per-phase logcat + drive + strfry logs,
# uploaded as CI artifacts) and resets the hermetic strfry per phase.

set -Eeuo pipefail

# Shared app-side failure predicate — `flutter drive` can exit 0 on a failed
# test (see drive-log-lib.sh).
# shellcheck source=tooling/e2e/ci/drive-log-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/drive-log-lib.sh"
# The shared install step: install_fresh / install_app and their broadcast
# barrier.
# shellcheck source=tooling/e2e/ci/app-install-lib.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/app-install-lib.sh"
# The log-privacy gate (logscan_gate / logscan_gate_dir): one implementation
# for every runner, sourced BEFORE the --self-test dispatch.
# shellcheck source=tooling/e2e/ci/logscan-gate.sh
source "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/logscan-gate.sh"

# ---------------------------------------------------------------------------
# Config
# ---------------------------------------------------------------------------
readonly PKG="com.oblivioustech.haven"
readonly DEVICE="emulator-5554"
readonly RELAY_URL="${HAVEN_E2E_RELAY:-ws://10.0.2.2:7777}"
readonly DRIVER_FILE="test_driver/integration_test.dart"
readonly LOG_DIR="/tmp/m7-logs"
# The gate's findings report (sink:line, class, rule ids — never a value).
# Outside LOG_DIR, which the workflow uploads whole.
readonly LOGSCAN_REPORT="/tmp/logscan-report-m7.ndjson"
readonly NEEDLE_DIR="/tmp/haven-soak/needles"

# echo_log_tail <captured-logcat> [<lines>] — the ONLY way a logcat reaches the
# job log, which is world-readable: the gate first, over that one file, and the
# tail only when it passes. A refusing gate says so and withholds the tail; the
# EXIT trap's gate over LOG_DIR still decides the upload. Never fails the
# caller: every call site is already on its way to `fail`. Sits above the
# --self-test dispatch so the self-test drives the real helper.
echo_log_tail() {
  local log="$1" lines="${2:-60}" rc=0
  logscan_gate host "${NEEDLE_DIR}" -- --sink "logcat=${log}" --report "${LOGSCAN_REPORT}" || rc=$?
  if (( rc != 0 )); then
    echo "(tail of ${log##*/} withheld: log-privacy gate rc ${rc})" >&2
    return 0
  fi
  tail -n "${lines}" "${log}" >&2 || true
}


# A4: androidx.work 2.10 and later schedule into this JobScheduler namespace on
# API 34+, so every force-run must target it explicitly.
readonly JOB_NAMESPACE="androidx.work.systemjobscheduler"
# WorkManager's SystemJobService component — the discriminator for OUR job among
# any WorkManager-internal jobs in the dumpsys.
readonly SYSTEMJOB_MATCH="${PKG}/androidx.work"
# Haven's boot/update receiver (guard 14c), and the plugin receiver it replaces,
# which the manifest removes (owner-directed 2026-11-26, OD-R2).
readonly BOOT_RECEIVER="BootResumeReceiver"
readonly PLUGIN_REBOOT_RECEIVER="com.pravera.flutter_foreground_task.service.RebootReceiver"

readonly DRIVE_TIMEOUT="${HAVEN_DRIVE_TIMEOUT:-10m}"
# How long SIGKILL follows a drive's SIGTERM at DRIVE_TIMEOUT.
readonly DRIVE_KILL_AFTER_SECS=30
readonly BOOT_TIMEOUT="${M7_BOOT_TIMEOUT:-300}"
# One adb read in a boot wait. A read against an emulator that is going away
# can block past the wait's own deadline (CI run 41944390485: a 300 s wait
# reported after 600 s).
readonly ADB_READ_SECS="${M7_ADB_READ_SECS:-10}"
# A powered-off guest's emulator exits; this bounds how long that may take.
readonly SHUTDOWN_TIMEOUT="${M7_SHUTDOWN_TIMEOUT:-120}"
readonly JOB_REARM_TIMEOUT="${M7_JOB_REARM_TIMEOUT:-60}"
# Fresh-registration → JobScheduler visibility is async (like the reboot re-arm),
# so Phase A and the C/D force-run phases BOUNDED-poll for the job, not one-shot.
readonly JOB_REGISTER_TIMEOUT="${M7_JOB_REGISTER_TIMEOUT:-60}"
# Worker-marker ceiling (TOTAL per phase, across all force-run retry rounds).
# The cold worker is triggered via a ONE-OFF WorkManager task, force-run in a
# RETRY loop (force_run_until_marker): the FIRST force-run after go_cold is
# consumed by WorkManager's ForceStopRunnable (it interrupts + reschedules the
# just-started worker), so a LATER round — landed in the SAME still-resident
# process — is what actually boots it. The cold isolate then boots RustLib +
# keyring + SQLCipher (slow under the emulator's mlock pressure) before it logs
# bootstrap-ok, so the ceiling is generous; the loop returns the instant the
# marker appears.
readonly MARKER_TIMEOUT="${M7_MARKER_TIMEOUT:-240}"
# Inter-round gap of that retry loop (the per-round marker/started poll). It MUST
# stay shorter than the Android app-freezer's ~10s window so the NEXT force-run
# lands in the SAME, still-live process (before it freezes or the LMK reaps its
# mlock'd pages) — a fresh process would re-fire ForceStopRunnable and never
# converge. The loop STOPS force-running the instant the worker is observed
# executing (MARK_WORKER_STARTED), so this short gap never interrupts Phase A's
# slow cold bootstrap. Defaulted readonly so it can never be empty (an empty
# value would collapse the poll to zero and hammer force_run_all with no gap).
readonly FORCE_RUN_ROUND_POLL="${M7_FORCE_RUN_ROUND_POLL:-4}"
# Phase-A DELIVERY assertion. Defaults ON: the CI-only dispatcher installs the
# ws:// loopback opt-in in the cold worker process, so a background wake CAN
# reach the hermetic relay and decrypt the seeded peer location. `0` downgrades
# the assertion to evidence-only for a local run against an unreachable relay.
readonly REQUIRE_DECRYPT="${M7_REQUIRE_DECRYPT:-1}"
# Upper bound on seed→sweep wall clock for the Phase-A delivery assertion. The
# seeded kind-445 expires 228 s after `created_at`, and the relay pool drops it
# on receipt from then on, so a slow run's `locations=0` would read as a
# delivery regression. `seed_at` is the setup drive's exit, AFTER `created_at`,
# and `elapsed` is read after the sweep: 180 leaves 48 s for the drive's tail
# past the publish, so every run under the bound fetched a live event.
readonly DECRYPT_FRESHNESS_S="${M7_DECRYPT_FRESHNESS_S:-180}"
# If adb marks the emulator 'offline' (a transport drop under this lane's memory
# pressure, or right after the Phase-B guest reboot), how long to try recovering
# it before declaring an infrastructure failure. Bounded so a genuinely-wedged
# guest fails fast with an ACCURATE reason instead of a false "no job" regression.
readonly DEVICE_ONLINE_TIMEOUT="${M7_DEVICE_ONLINE_TIMEOUT:-90}"

# VERBATIM worker markers (background_catchup_worker.dart). em-dash is U+2014.
readonly MARK_BOOTSTRAP_OK='[CatchupWorker] bootstrap ok'
readonly MARK_SWEEP_COMPLETE='[CatchupWorker] sweep complete:'
readonly MARK_PENDING_WIPE='[CatchupWorker] wake: pending-wipe marker set — no-op'
readonly MARK_CONSENT_DISABLED='[CatchupWorker] wake: consent disabled — no-op'
# WorkManager's own log the instant it begins executing OUR worker (the
# flutter_workmanager plugin's BackgroundWorker), emitted just before the Dart
# callbackDispatcher runs — the earliest reliable "the cold worker is now
# booting" signal. force_run_until_marker stops re-force-running once it appears,
# so a slow in-progress bootstrap is never restarted. Specific to Haven (no other
# app on the image uses flutter_workmanager), so an app-wide grep is safe.
readonly MARK_WORKER_STARTED='WM-WorkerWrapper: Starting work for dev.fluttercommunity.workmanager.BackgroundWorker'
# VERBATIM literals of kM7CiLoopbackArmedMarker / kM7CiLoopbackFailedMarker in
# haven/integration_test/e2e/_lib/m7_worker_ci_oneoff.dart. The ARMED marker is
# what separates "the worker reached the relay and found nothing" from "the
# worker was never able to reach the relay" — both produce locations=0, and
# only one of them is a delivery regression.
readonly MARK_CI_LOOPBACK_ARMED='[M7CI] ws:// loopback opt-in armed'
readonly MARK_CI_LOOPBACK_FAILED='[M7CI] ws:// loopback opt-in FAILED'
# VERBATIM kM7CiSendsPermittedMarker, same file.
readonly MARK_CI_SENDS_PERMITTED='[M7CI] background sends permitted on the worker engine:'
# workmanager writes this file into the app's temp directory, code_cache/ on
# Android, at every wake, with the local time; both dispatchers delete it at
# once (executeWakeTask in background_catchup_worker.dart).
readonly WAKE_FILE='wm_execute_task_marker'
# flutter_foreground_task's PreferencesKey.FOREGROUND_SERVICE_STATUS_PREFS.
readonly SERVICE_STATUS_FILE='shared_prefs/com.pravera.flutter_foreground_task.prefs.FOREGROUND_SERVICE_STATUS.xml'

# Three targets, in fixed order. Args override each APK; a missing arg/file
# triggers a LOCAL build of that target.
readonly TARGET_SETUP="integration_test/m7_worker_setup_test.dart"
readonly TARGET_WIPE="integration_test/m7_worker_pending_wipe_test.dart"
readonly TARGET_DISABLE="integration_test/m7_worker_disable_test.dart"

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly SCRIPT_DIR="${script_dir}"
readonly REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
readonly HAVEN_DIR="${REPO_ROOT}/haven"
readonly START_STRFRY="${SCRIPT_DIR}/start-strfry.sh"
readonly STOP_STRFRY="${SCRIPT_DIR}/stop-strfry.sh"
# --self-test — hermetic: no device, no docker, no relay. Two things are under
# test. (1) CONTAINMENT: through logscan-gate.sh's floor arm with a FAKE
# scanner, a leak (rc 1) removes every *.log under the evidence directory and
# nothing else; rc 3 and rc 0 leave it untouched; the verdict comes back
# unchanged. (2) THE WIRING, read from this file (comments stripped): the gate
# library is sourced; the EXIT trap gates LOG_DIR through logscan_gate_dir with
# the report outside it; every echo of a captured log — the drive log's `cat`,
# every logcat `tail` — goes through echo_log_tail, whose gate line precedes
# its echo line; and no soft `if [[ -x …` scanner gate exists. The job log is
# world-readable, so an echo before the gate is a leak the guard could only
# report after the fact.
run_self_test() {
  # The restart fixtures need short shutdown and read bounds, and both are
  # `readonly`.
  if [[ "${M7_SELF_TEST_REEXEC:-}" != 1 ]]; then
    M7_SELF_TEST_REEXEC=1 M7_SHUTDOWN_TIMEOUT=2 M7_ADB_READ_SECS=1 exec bash "${BASH_SOURCE[0]}" --self-test
  fi
  local tmp fail=0 dir fake want rc real_run body gate_line echo_line
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
  fake="${tmp}/fake-scan.sh"
  printf '%s\n' '#!/usr/bin/env bash' 'exit "${FAKE_SCAN_RC}"' > "${fake}"
  dir="${tmp}/logs"
  for want in 1 3 0; do
    rm -rf "${dir}"
    mkdir -p "${dir}"
    printf 'a\n' > "${dir}/logcat.a.log"
    printf 'b\n' > "${dir}/drive.a.log"
    printf 'c\n' > "${dir}/setup.apk"
    rc=0
    HAVEN_LOGSCAN= SECRET_SCAN="${fake}" FAKE_SCAN_RC="${want}" \
      logscan_gate_dir host "${tmp}/needles" "${dir}" "${tmp}/report.ndjson" 2>/dev/null || rc=$?
    if (( rc != want )); then
      echo "SELF-TEST FAIL: the gate returned ${rc} for a scanner rc of ${want}" >&2
      fail=1
    fi
    if (( want == 1 )); then
      if [[ -e "${dir}/logcat.a.log" || -e "${dir}/drive.a.log" ]]; then
        echo "SELF-TEST FAIL: a leak (rc 1) left a scanned *.log on disk for the" \
             "if: always() upload to publish" >&2
        fail=1
      fi
      if [[ ! -e "${dir}/setup.apk" ]]; then
        echo "SELF-TEST FAIL: rc 1 removed a file the scan never walked" >&2
        fail=1
      fi
    elif [[ ! -e "${dir}/logcat.a.log" || ! -e "${dir}/drive.a.log" ]]; then
      echo "SELF-TEST FAIL: scanner rc ${want} touched a directory it had no leak to contain" >&2
      fail=1
    fi
  done
  # The echo helper itself: a refusing gate withholds the tail; a clean one
  # prints it.
  printf 'line one\nline two\n' > "${tmp}/logcat.x.log"
  rc=0
  HAVEN_LOGSCAN= SECRET_SCAN="${fake}" FAKE_SCAN_RC=3 \
    echo_log_tail "${tmp}/logcat.x.log" > "${tmp}/tail-out" 2>&1 || rc=$?
  if (( rc != 0 )) || grep -qF 'line two' "${tmp}/tail-out" || ! grep -qF 'withheld' "${tmp}/tail-out"; then
    echo "SELF-TEST FAIL (echo_log_tail): a refusing gate must withhold the tail and say so (rc ${rc})" >&2
    fail=1
  fi
  rc=0
  HAVEN_LOGSCAN= SECRET_SCAN="${fake}" FAKE_SCAN_RC=0 \
    echo_log_tail "${tmp}/logcat.x.log" > "${tmp}/tail-out" 2>&1 || rc=$?
  if (( rc != 0 )) || ! grep -qF 'line two' "${tmp}/tail-out"; then
    echo "SELF-TEST FAIL (echo_log_tail): a clean gate must print the tail (rc ${rc})" >&2
    fail=1
  fi

  real_run="$(grep -v '^[[:space:]]*#' "${BASH_SOURCE[0]}" | sed '/^run_self_test() {/,/^}/d')"
  if ! grep -qE '^source .*/logscan-gate\.sh"$' <<<"${real_run}"; then
    echo "SELF-TEST FAIL (wiring): logscan-gate.sh is no longer sourced" >&2
    fail=1
  fi
  body="$(sed -n '/^cleanup() {/,/^}/p' <<<"${real_run}")"
  if ! grep -qF 'logscan_gate_dir host "${NEEDLE_DIR}" "${LOG_DIR}" "${LOGSCAN_REPORT}"' <<<"${body}"; then
    echo "SELF-TEST FAIL (wiring): the EXIT trap no longer gates LOG_DIR through logscan_gate_dir" >&2
    fail=1
  fi
  local fn
  for fn in echo_log_tail drive_target; do
    body="$(sed -n "/^${fn}() {/,/^}/p" <<<"${real_run}")"
    gate_line="$(grep -n 'logscan_gate host "${NEEDLE_DIR}" -- --sink' <<<"${body}" | cut -d: -f1 | head -n 1)"
    echo_line="$(grep -nE '^[[:space:]]*(cat|tail|head) ' <<<"${body}" | cut -d: -f1 | head -n 1)"
    if [[ -z "${gate_line}" || -z "${echo_line}" ]] || (( echo_line < gate_line )) \
       || (( "$(grep -cE '^[[:space:]]*(cat|tail|head) ' <<<"${body}")" != 1 )); then
      echo "SELF-TEST FAIL (wiring): ${fn} must gate (line ${gate_line:-none}) before its one echo (line ${echo_line:-none})" >&2
      fail=1
    fi
  done
  # Outside those two, no cat/tail/head of a captured log at a command position.
  if grep -qE '(^|[;&|][[:space:]]*)[[:space:]]*(cat|tail|head|less|more)[[:space:]]+[^|]*(logcat|drivelog|drive\.|logfile|LOG_DIR)' \
       <<<"$(sed '/^echo_log_tail() {/,/^}/d; /^drive_target() {/,/^}/d' <<<"${real_run}")"; then
    echo "SELF-TEST FAIL (wiring): a captured log is echoed outside echo_log_tail/drive_target, i.e. before any gate" >&2
    fail=1
  fi
  if grep -qE 'if[[:space:]]+\[\[[[:space:]]+-x[[:space:]]' <<<"${real_run}"; then
    echo "SELF-TEST FAIL (wiring): a soft \`if [[ -x …\` scanner gate is in the real run" >&2
    fail=1
  fi
  # No `adb wait-for-device` in the real run: it blocks until a device
  # appears, and after the Phase-B guest reboot none may (the emulator itself
  # exited on the reboot in CI run 41858798643), so one held the lane open to
  # its 30 m deadline instead of failing in BOOT_TIMEOUT with the reason. Every
  # wait for the device is a wall-clock poll whose reads fail at once.
  if grep -qF 'wait-for-device' <<<"${real_run}"; then
    echo "SELF-TEST FAIL (wiring): \`adb wait-for-device\` is in the real run; wait for the device with a bounded poll" >&2
    fail=1
  fi
  # The lane's floors reach the manifest only if the pre-seal runs before any
  # gate does: the host profile reuses whatever manifest is at the out path, so
  # a pre-seal moved below the EXIT trap would leave the policy defaults sealed
  # and the floors silently inoperative. Read from this file's own lines.
  local seal_line trap_line
  seal_line="$(grep -n -m1 '^logscan_seal host "${NEEDLE_DIR}" "${SEAL_EXTRA\[@\]}" || seal_rc=$?$' "${BASH_SOURCE[0]}")"
  seal_line="${seal_line%%:*}"
  trap_line="$(grep -n -m1 '^trap cleanup EXIT$' "${BASH_SOURCE[0]}")"
  trap_line="${trap_line%%:*}"
  if [[ -z "${seal_line}" || -z "${trap_line}" ]] || (( seal_line > trap_line )) \
     || ! grep -qE '^readonly -a SEAL_EXTRA=\(--floor drive=9 --floor relay=7\)$' "${BASH_SOURCE[0]}"; then
    echo "SELF-TEST FAIL (wiring): the lane's manifest must be sealed once, with its drive and relay floors, before the EXIT trap is armed (seal='${seal_line:-none}', trap='${trap_line:-none}')" >&2
    fail=1
  fi
  # …and that drive floor stays derived from what `flutter drive` prints on the
  # HOST. The fixture is a transcript whose host-printed skeleton (9 lines) is
  # interleaved with forwarded device chatter, exactly as a real one is: the
  # floor may not exceed the skeleton, and the logcat-inclusive 20 that reddened
  # a COMPLETE capture in CI run 35464818348 must be rejected by the same check.
  # Without this, the next red lane gets re-pinned from a transcript's length
  # again — which is how both earlier numbers were arrived at.
  local host_printed_re drive_floor printed
  host_printed_re='^(Installing |VMServiceFlutterDriver: |All tests passed\.|Some tests failed\.|Leaving the application running\.)'
  printf '%s\n' \
    'Installing /tmp/integration-apks/m7_worker_disable_test.apk...      1,362ms' \
    'D/FlutterGeolocator( 4457): Binding to location service.' \
    'I/Choreographer( 4457): Skipped 59 frames!' \
    'VMServiceFlutterDriver: Connecting to Flutter application at <endpoint>' \
    'VMServiceFlutterDriver: Isolate found with number: <n>' \
    'VMServiceFlutterDriver: Isolate <n> is runnable.' \
    'VMServiceFlutterDriver: Isolate is paused at start.' \
    'VMServiceFlutterDriver: Attempting to resume isolate' \
    'VMServiceFlutterDriver: Connected to Flutter application.' \
    'I/flutter ( 4457): 00:00 +0: M7 disable: register a task' \
    'I/flutter ( 4457): 00:00 +1: (tearDownAll)' \
    'All tests passed.' \
    'Leaving the application running.' > "${tmp}/host-printed.drive.log"
  printed="$(grep -cE "${host_printed_re}" "${tmp}/host-printed.drive.log" || true)"
  drive_floor="$(sed -n -E 's/^readonly -a SEAL_EXTRA=\(--floor drive=([0-9]+) .*/\1/p' "${BASH_SOURCE[0]}")"
  if (( printed != 9 )); then
    echo "SELF-TEST FAIL (drive floor): the fixture's host-printed skeleton is ${printed} line(s), not the 9 every complete transcript of this lane carries — the check below would be measuring the wrong thing" >&2
    fail=1
  fi
  if [[ -z "${drive_floor}" ]] || (( drive_floor < 1 )) || (( drive_floor > printed )); then
    echo "SELF-TEST FAIL (drive floor): drive=${drive_floor:-none} is not within the ${printed} line(s) \`flutter drive\` prints on the host. A drive floor is calibrated to those lines alone; a higher one was measured from a transcript that also carried forwarded logcat furniture, which is not a property of the run (CI run 35464818348). 'A test ran' is the scanner's proof_of_run, not this number." >&2
    fail=1
  fi
  # THE GUEST RESTART, driven through the real helpers against a stub world:
  # `adb` answers the AVD name, takes the power-off and answers boot reads;
  # `emulator` records how it was launched and boots; and `pgrep` reports
  # whether an emulator is running.
  local world="${tmp}/world" args want_args
  mkdir -p "${world}/bin" "${world}/sdk/emulator"
  cat > "${world}/bin/adb" <<'STUB'
#!/usr/bin/env bash
case "$*" in
  *"emu avd name"*) printf 'test\r\nOK\r\n' ;;
  *"shell reboot -p"*) [[ -e "${M7_WORLD}/stubborn" ]] || : > "${M7_WORLD}/powering-off" ;;
  *"getprop sys.boot_completed"*)
    if [[ ! -e "${M7_WORLD}/read" ]]; then : > "${M7_WORLD}/read"; exit 1
    elif [[ -e "${M7_WORLD}/booted" ]]; then echo 1
    else exit 1; fi ;;
  *) exit 1 ;;
esac
STUB
  cat > "${world}/sdk/emulator/emulator" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" > "${M7_WORLD}/launched"
echo EMULATOR-OUTPUT-CANARY
echo EMULATOR-OUTPUT-CANARY >&2
: > "${M7_WORLD}/qemu"
: > "${M7_WORLD}/booted"
STUB
  # A powered-off emulator is still running at the first look and gone from
  # the second, so a restart that does not wait for it to exit is caught.
  cat > "${world}/bin/pgrep" <<'STUB'
#!/usr/bin/env bash
if [[ -e "${M7_WORLD}/powering-off" ]]; then
  if [[ -e "${M7_WORLD}/looked" ]]; then
    rm -f "${M7_WORLD}/qemu" "${M7_WORLD}/booted" "${M7_WORLD}/powering-off" "${M7_WORLD}/looked"
  else
    : > "${M7_WORLD}/looked"
  fi
fi
[[ -e "${M7_WORLD}/qemu" ]]
STUB
  chmod +x "${world}/bin/adb" "${world}/sdk/emulator/emulator" "${world}/bin/pgrep"
  local f
  for f in fail emulator_process_state device_state restart_guest wait_for_boot; do
    eval "$(sed -n "/^${f}() {/,/^}/p" "${BASH_SOURCE[0]}")"
  done
  args="-no-snapshot-save -no-window -memory 6144"
  : > "${world}/qemu"
  : > "${world}/booted"
  rc=0
  ( PATH="${world}/bin:${PATH}" M7_WORLD="${world}" ANDROID_HOME="${world}/sdk" \
      M7_EMULATOR_OPTIONS="${args}" restart_guest && \
    PATH="${world}/bin:${PATH}" M7_WORLD="${world}" wait_for_boot 10 ) > "${world}/out" 2>&1 || rc=$?
  want_args="-port 5554 -avd test ${args} -no-snapshot-load"
  if grep -qF EMULATOR-OUTPUT-CANARY "${world}/out"; then
    echo "SELF-TEST FAIL (restart): the relaunched emulator's output reached the lane's own output; it carries the guest's boot parameters and belongs nowhere a log is kept" >&2
    fail=1
  fi
  if (( rc != 0 )) || [[ "$(cat "${world}/launched" 2>/dev/null)" != "${want_args}" ]]; then
    echo "SELF-TEST FAIL (restart): powering the guest off and booting it again did not relaunch '${want_args}' and complete a boot (rc ${rc}, launched '$(cat "${world}/launched" 2>/dev/null)')" >&2
    fail=1
  fi
  # An emulator that outlives the power-off is reported, with the reason.
  rm -f "${world}/launched" "${world}/read"
  : > "${world}/qemu"
  : > "${world}/stubborn"
  rc=0
  ( PATH="${world}/bin:${PATH}" M7_WORLD="${world}" ANDROID_HOME="${world}/sdk" \
      M7_EMULATOR_OPTIONS="${args}" restart_guest ) 2> "${world}/err" || rc=$?
  if (( rc == 0 )) || [[ -e "${world}/launched" ]] || ! grep -qF 'still running' "${world}/err"; then
    echo "SELF-TEST FAIL (restart): an emulator still running after the power-off must fail the lane with that reason, before a second one is launched (rc ${rc})" >&2
    fail=1
  fi
  # A boot read that hangs is cut at its own bound, so the wait still reports
  # at its deadline (CI run 41944390485: a 300 s wait reported after 600 s).
  cat > "${world}/bin/adb" <<'STUB'
#!/usr/bin/env bash
exec sleep 30
STUB
  local started=${SECONDS}
  rc=0
  ( PATH="${world}/bin:${PATH}" wait_for_boot 2 ) 2>/dev/null || rc=$?
  if (( rc == 0 )) || (( SECONDS - started >= 15 )); then
    echo "SELF-TEST FAIL (restart): a boot read that hangs held the wait $(( SECONDS - started ))s past a 2 s deadline (rc ${rc}); each read must be bounded" >&2
    fail=1
  fi
  # …and so is each adb call of the restart: an AVD-name read that hangs, and
  # a power-off whose shell the guest never closes.
  local hang
  for hang in "emu avd name" "shell reboot -p"; do
    cat > "${world}/bin/adb" <<STUB
#!/usr/bin/env bash
case "\$*" in
  *"${hang}"*) [[ "${hang}" == "shell reboot -p" ]] && : > "\${M7_WORLD}/powering-off"; exec sleep 30 ;;
  *"emu avd name"*) printf 'test\r\nOK\r\n' ;;
  *) exit 1 ;;
esac
STUB
    rm -f "${world}/stubborn" "${world}/launched" "${world}/looked" "${world}/powering-off"
    : > "${world}/qemu"
    started=${SECONDS}
    ( PATH="${world}/bin:${PATH}" M7_WORLD="${world}" ANDROID_HOME="${world}/sdk" \
        M7_EMULATOR_OPTIONS="${args}" restart_guest ) >/dev/null 2>&1 || true
    if (( SECONDS - started >= 15 )); then
      echo "SELF-TEST FAIL (restart): an adb call that hangs ('${hang}') held the restart $(( SECONDS - started ))s; every adb call of the restart must be bounded" >&2
      fail=1
    fi
  done
  # Phase B restarts through restart_guest, and nothing in the real run resets
  # the guest in place, which the emulator itself has died on.
  body="$(sed -n '/^phase_b() {/,/^}/p' <<<"${real_run}")"
  if ! grep -qE '^[[:space:]]+restart_guest$' <<<"${body}" \
     || grep -qE 'adb[^#]* reboot([[:space:]]*$|[[:space:]]+[^-])|shell reboot[[:space:]]*$' <<<"${real_run}"; then
    echo "SELF-TEST FAIL (wiring): Phase B must restart the guest through restart_guest, and no \`adb reboot\` may reset it in place" >&2
    fail=1
  fi
  # The options the restart launches with are the row's own, which lane.sh
  # writes in place of the placeholder.
  local lanes
  lanes="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)/tooling/e2e/lanes.json"
  if [[ "$(jq -r '.lanes[].drive[] | select(.argv[0] | endswith("/run-m7-background-catchup.sh")) | .drive_env.M7_EMULATOR_OPTIONS' "${lanes}")" != '{emulator_options}' ]]; then
    echo "SELF-TEST FAIL (restart): one row of lanes.json must drive this runner, with M7_EMULATOR_OPTIONS '{emulator_options}', or Phase B would boot a different emulator than the one the lane started" >&2
    fail=1
  fi
  # THE WAKE-TIME FILE CHECK, through the real helper against a stub adb that
  # prints a fixed code_cache listing with a fixed rc.
  eval "$(sed -n '/^assert_wake_file_deleted() {/,/^}/p' "${BASH_SOURCE[0]}")"
  cat > "${world}/bin/adb" <<'STUB'
#!/usr/bin/env bash
cat "${M7_WAKE_LS}"
exit "${M7_WAKE_RC}"
STUB
  chmod +x "${world}/bin/adb"
  local listing want_rc label
  while IFS='|' read -r want_rc label listing; do
    printf '%b' "${listing}" > "${world}/ls"
    rc=0
    ( PATH="${world}/bin:${PATH}" M7_WAKE_LS="${world}/ls" M7_WAKE_RC="${want_rc%:*}" \
        assert_wake_file_deleted ) >/dev/null 2>&1 || rc=$?
    if (( rc != ${want_rc#*:} )); then
      echo "SELF-TEST FAIL (wake-time file): ${label} must be rc ${want_rc#*:}, got ${rc}" >&2
      fail=1
    fi
  done <<'CASES'
0:1|a listing that holds the file|.\n..\nwm_execute_task_marker\n
0:1|a columned listing that holds the file|.  ..  wm_execute_task_marker  flutter_engine\r\n
0:0|a listing without it|.\n..\nflutter_engine\n
1:2|run-as refused (rc 1)|run-as: package not debuggable\n
0:2|run-as refused, printed with rc 0|run-as: package not debuggable\n
CASES
  body="$(sed -n '/^phase_a() {/,/^}/p' <<<"${real_run}")"
  local sweep_line wake_line
  sweep_line="$(grep -n '"${MARK_SWEEP_COMPLETE}" "${MARKER_TIMEOUT}"' <<<"${body}" | cut -d: -f1 | head -n 1 || true)"
  wake_line="$(grep -nE '^[[:space:]]+assert_wake_file_deleted$' <<<"${body}" | cut -d: -f1 | head -n 1 || true)"
  if [[ -z "${sweep_line}" || -z "${wake_line}" ]] || (( wake_line < sweep_line )); then
    echo "SELF-TEST FAIL (wiring): Phase A must check the wake-time file once the sweep has proven the wake (sweep line '${sweep_line:-none}', check line '${wake_line:-none}')" >&2
    fail=1
  fi
  # THE BACKGROUND GRANT AND THE SERVICE STATUS, through the real helpers: what
  # did not land is infrastructure (rc 2), whatever adb's own rc said.
  eval "$(sed -n '/^grant_background_location() {/,/^}/p;/^mark_service_killed_by_system() {/,/^}/p' "${BASH_SOURCE[0]}")"
  cat > "${world}/bin/adb" <<'STUB'
#!/usr/bin/env bash
case "$*" in
  *"dumpsys package"*) printf '      android.permission.ACCESS_BACKGROUND_LOCATION: granted=%s, flags=[ ]\n' "${M7_LANDS}" ;;
  *"cat >"*) if [[ "${M7_LANDS}" == true ]]; then cat; else cat >/dev/null; fi > "${M7_STATUS}" ;;
  *" cat "*) cat "${M7_STATUS}" ;;
esac
exit 0
STUB
  local helper lands
  for helper in grant_background_location mark_service_killed_by_system; do
    for lands in true:0 false:2; do
      rc=0
      ( PATH="${world}/bin:${PATH}" M7_LANDS="${lands%:*}" M7_STATUS="${world}/status" \
          "${helper}" ) >/dev/null 2>&1 || rc=$?
      if (( rc != ${lands#*:} )); then
        echo "SELF-TEST FAIL (${helper}): landed=${lands%:*} must be rc ${lands#*:}, got ${rc}" >&2
        fail=1
      fi
    done
  done
  # Phase A requires a yes and forgets the status before Phase B's reboot; C2,
  # with only the toggle off, requires a no.
  if ! grep -qE '^[[:space:]]+assert_sends_permitted .* true ' <<<"${body}" \
     || ! grep -qE '^[[:space:]]+forget_service_status$' <<<"${body}"; then
    echo "SELF-TEST FAIL (wiring): Phase A must require a yes from the worker engine, then forget the service status" >&2
    fail=1
  fi
  body="$(sed -n '/^run_negative_phase() {/,/^}/p' <<<"${real_run}")"
  if ! grep -qE '^[[:space:]]+mark_service_killed_by_system$' <<<"${body}" \
     || ! grep -qE '^[[:space:]]+assert_sends_permitted .* false ' <<<"${body}"; then
    echo "SELF-TEST FAIL (wiring): Phase C2 must require a no from the worker engine with only the toggle off" >&2
    fail=1
  fi
  if (( fail )); then
    echo "run-m7-background-catchup.sh: SELF-TEST FAILED" >&2
    return 1
  fi
  echo "run-m7-background-catchup.sh: self-test passed (Phase B powers the guest off, waits for the emulator to exit, boots the same AVD with the workflow's own emulator options and completes a boot, and fails with the reason when the emulator outlives the power-off; the log-privacy gate removes exactly the *.log files it scanned on a leak and touches nothing on rc 3 or rc 0; echo_log_tail withholds a tail the gate refuses; the gate library is sourced, the EXIT trap gates LOG_DIR with the report outside the upload, every echo of a captured log goes through the gate first, no soft scanner gate, no adb wait-for-device, the manifest is sealed once with the lane's drive and relay floors before the trap is armed, and that drive floor stays within the lines flutter drive prints on the host; Phase A, once the wake is proven, fails on a workmanager wake-time file left in code_cache/ and is rc 2 when run-as cannot list it; a background grant or a service status that did not land is rc 2; Phase A requires a yes from the worker engine and Phase C2 a no)."
  return 0
}

if [[ "${1:-}" == "--self-test" ]]; then
  run_self_test
  exit $?
fi

readonly SECRET_SCAN="${SCRIPT_DIR}/scan-logs-for-secrets.sh"

LOGCAT_PID=""

# ---------------------------------------------------------------------------
# Cleanup (EXIT trap): flush logcat, run the log-privacy gate over EVERY
# captured log, each typed by its name (Security Rules 6 and 15 — must run even
# on a phase failure), snapshot + tear down strfry. Escalates the exit code on a
# leak; never masks a phase rc.
# ---------------------------------------------------------------------------
cleanup() {
  local rc=$?
  trap - EXIT
  if [[ -n "${LOGCAT_PID}" ]] && kill -0 "${LOGCAT_PID}" 2>/dev/null; then
    kill "${LOGCAT_PID}" 2>/dev/null || true
  fi
  docker logs strfry > "${LOG_DIR}/strfry.final.log" 2>&1 || true
  echo "== Log-privacy gate over ${LOG_DIR} (Security Rules 6 and 15) =="
  if ! logscan_gate_dir host "${NEEDLE_DIR}" "${LOG_DIR}" "${LOGSCAN_REPORT}"; then
    echo "ERROR: log-privacy gate failed on M7 logs — see the line(s) above." >&2
    rc=1
  fi
  bash "${STOP_STRFRY}" >/dev/null 2>&1 || true
  exit "${rc}"
}

# The line floors this lane seals with. A floor is what turns "the scan read an
# empty or truncated file and found nothing" into rc 4 instead of a green, so
# each is calibrated to the part of a capture its PRODUCER always writes — never
# to what would make this lane pass, and (see drive below) never to a length the
# device can change.
#
# drive=9, and it is deliberately NOT derived from a transcript's length. A
# `flutter drive` transcript is the tool's own output INTERLEAVED with whatever
# logcat furniture the device happened to print (`Choreographer: Skipped N
# frames`, `ProfileInstaller`, `WM-SystemJobScheduler`) and with a closing
# `+N: All tests passed!` that races the driver's disconnect — so its line
# count is not a property of the run. Both earlier numbers were measured from
# one: 35, taken from the setup target, reddened the wipe target's COMPLETE
# 22-line capture (run 35311161479), and 20, taken from that capture, reddened
# the disable target's COMPLETE 19-line one (run 35464818348) while its
# 21-line sibling passed on one more line of vendor chatter and the
# reporter's closing line, which the first's disconnect cut. Chasing the number
# down again would be lowering a floor to fit the last red lane.
#
# "A test actually ran" is now proven by the scanner instead, from the test
# reporter's own progress line (`proof_of_run` on the `drive` class in
# tooling/logscan/policy.toml), which the reporter writes before the first test
# body does. What is left for this floor is the other failure — an empty or
# truncated file — so it is derived from what `flutter drive` prints on the
# HOST, which no device chatter can change: `Installing …`, the six
# `VMServiceFlutterDriver:` lines (four unconditional; `Isolate is paused at
# start.` and `Attempting to resume isolate` are the `kPauseStart` branch of
# flutter_driver's vmservice_driver.dart, which `flutter drive` guarantees by
# defaulting `--start-paused` to true — nothing in drive mode resumes the root
# isolate, so another branch would mean a foreign debugger), the verdict
# (`All tests passed.`) and
# `Leaving the application running.` (this lane runs --keep-app-running). That
# is 9 in every complete transcript this lane produced in run 35464818348 — a
# lane that lets `flutter drive` stop the app prints the same skeleton without
# the last line, i.e. 8 — and the self-test reds if this floor ever exceeds it.
#
# relay=7. The policy's 1 is sized for the hermetic host relay, which prints a
# single listen line; this lane's relay is strfry, whose `docker logs` dump is
# 18 lines here and 14 at its smallest across the fleet (same run), of which
# the first 9 are a fixed startup block. 7 is half the smallest complete dump,
# so a dump below it is truncated or absent (a container already torn down
# yields ONE line), never a quiet relay.
#
# Sealed ONCE, before the first gate: every later gate reuses the manifest at
# the out path, so without this the first echo_log_tail or drive_target would
# seal the lane's manifest with the policy defaults instead.
readonly -a SEAL_EXTRA=(--floor drive=9 --floor relay=7)
seal_rc=0
logscan_seal host "${NEEDLE_DIR}" "${SEAL_EXTRA[@]}" || seal_rc=$?
if (( seal_rc != 0 )); then
  echo "ERROR: could not seal this lane's needle manifest (rc ${seal_rc}) — see the" \
       "line(s) above; every gate would fail the same way, so nothing this run" \
       "captures can be proven clean." >&2
  exit 1
fi

trap cleanup EXIT

fail() {
  echo "M7-LANE-FAIL: $*" >&2
  exit 1
}

# ---------------------------------------------------------------------------
# Small helpers
# ---------------------------------------------------------------------------

# Reset the hermetic strfry (fresh LMDB) at the start of a phase.
reset_strfry() {
  echo "[relay] resetting strfry for $1"
  bash "${STOP_STRFRY}" >/dev/null 2>&1 || true
  bash "${START_STRFRY}"
}

# (Re)start host logcat capture into a fresh per-phase file. Clears the device
# buffer first so each phase only sees ITS markers (the plan's `logcat -c`).
start_logcat() {
  local outfile="$1"
  if [[ -n "${LOGCAT_PID}" ]] && kill -0 "${LOGCAT_PID}" 2>/dev/null; then
    kill "${LOGCAT_PID}" 2>/dev/null || true
  fi
  adb -s "${DEVICE}" logcat -c || true
  adb -s "${DEVICE}" logcat -v threadtime > "${outfile}" 2>&1 &
  LOGCAT_PID=$!
}

# Bounded poll of a logcat file for a VERBATIM marker. `-aF`: treat the
# binary-tainted logcat as text and match the fixed literal (em-dash included).
wait_for_marker() {
  local logfile="$1" marker="$2" timeout_s="$3"
  local deadline=$(( SECONDS + timeout_s ))
  while (( SECONDS < deadline )); do
    if grep -aqF -- "${marker}" "${logfile}" 2>/dev/null; then
      return 0
    fi
    sleep 2
  done
  return 1
}

# Assert a marker is ABSENT from a logcat file (negative proof).
assert_marker_absent() {
  local logfile="$1" marker="$2" label="$3"
  if grep -aqF -- "${marker}" "${logfile}" 2>/dev/null; then
    echo "---- offending logcat tail ----" >&2
    echo_log_tail "${logfile}" 40
    fail "${label}: unexpected marker present: ${marker}"
  fi
}

# "Allow all the time". `pm grant` exits 0 when Android silently refuses this
# hard-restricted permission, so it is read back; one that did not land proves
# nothing about Haven, so it is rc 2, infrastructure.
grant_background_location() {
  local perm=android.permission.ACCESS_BACKGROUND_LOCATION out
  adb -s "${DEVICE}" shell pm grant "${PKG}" "${perm}" >/dev/null 2>&1 || true
  out="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell dumpsys package "${PKG}" 2>/dev/null || true)"
  if ! grep -qF "${perm}: granted=true" <<<"${out}"; then
    echo "M7-LANE-INFRA: ${perm} does not read back as granted, so what the worker may send proves nothing." >&2
    exit 2
  fi
  echo "  granted ${perm}"
}

# The state of a sharing service the SYSTEM killed: the plugin's status still
# names its last start. No service runs in this lane, and without a status the
# plugin reads "Haven stopped it", which alone forbids background sends. Written
# only while no reboot or app update can follow with sharing on: the resume
# rule would then start the service, and the catch-up declines beside it.
mark_service_killed_by_system() {
  local xml="<map><string name=\"foregroundServiceAction\">com.pravera.flutter_foreground_task.action.api_start</string></map>" got
  adb -s "${DEVICE}" shell "run-as ${PKG} sh -c 'mkdir -p shared_prefs && cat > ${SERVICE_STATUS_FILE}'" <<<"${xml}" >/dev/null 2>&1 || true
  got="$(adb -s "${DEVICE}" shell run-as "${PKG}" cat "${SERVICE_STATUS_FILE}" 2>/dev/null | tr -d '\r' || true)"
  if [[ "${got}" != "${xml}" ]]; then
    echo "M7-LANE-INFRA: run-as could not write the sharing service's status, so what the worker may send proves nothing." >&2
    exit 2
  fi
}

forget_service_status() {
  if ! adb -s "${DEVICE}" shell run-as "${PKG}" rm "${SERVICE_STATUS_FILE}" >/dev/null 2>&1; then
    echo "M7-LANE-INFRA: run-as could not remove the sharing service's status, so the reboot would start the service." >&2
    exit 2
  fi
}

# What the cold worker's own engine answered to backgroundSendsPermitted.
assert_sends_permitted() { # <logcat> <true|false> <what the user chose>
  if ! grep -aqF -- "${MARK_CI_SENDS_PERMITTED} $2" "$1" 2>/dev/null; then
    echo_log_tail "$1"
    fail "the cold worker's engine did not answer backgroundSendsPermitted with $2, though $3: no '${MARK_CI_SENDS_PERMITTED}' line means BackgroundSendsPlugin is not attached to that engine, another answer that its reader is wrong."
  fi
  echo "background sends permitted on the worker engine: $2, as the user chose."
}

# After a proven wake, the app's code_cache/ holds no workmanager wake-time
# file. A listing run-as could not produce (no `.` in it: an old adb prints
# run-as's refusal with rc 0) proves nothing, so it is rc 2, infrastructure.
assert_wake_file_deleted() {
  local listing rc=0
  listing="$(adb -s "${DEVICE}" shell run-as "${PKG}" ls -a code_cache 2>/dev/null)" || rc=$?
  listing="$(tr -s ' \t\r' '\n' <<<"${listing}")"
  if (( rc != 0 )) || ! grep -qxF '.' <<<"${listing}"; then
    echo "M7-LANE-INFRA: run-as could not list the app's code_cache (rc ${rc}), so the wake-time file check proves nothing." >&2
    exit 2
  fi
  if grep -qxF -- "${WAKE_FILE}" <<<"${listing}"; then
    fail "the wake left workmanager's wake-time file code_cache/${WAKE_FILE} on the device; executeWakeTask must delete it."
  fi
  echo "[phase-a] no workmanager wake-time file in code_cache."
}

# Extract counter <key> (e.g. circles) from the LAST sweep-complete line.
# Trailing `|| true` so a missing key returns empty (rc 0) instead of tripping
# `set -e` inside the `$(...)` capture at the call site (the caller checks empty).
parse_counter() {
  local logfile="$1" key="$2"
  { grep -aF -- "${MARK_SWEEP_COMPLETE}" "${logfile}" 2>/dev/null | tail -1 \
    | grep -oaE "${key}=[0-9]+" | tail -1 | cut -d= -f2; } || true
}

# ---------------------------------------------------------------------------
# Emulator health.
#
# This lane is memory-heavy — a cold worker isolate boots RustLib + SQLCipher
# (mlock'd pages) alongside the resident app, WorkManager, and the FGS — and it
# deliberately reboots the guest in Phase B. Under that pressure the GH runner's
# software-GPU emulator can drop its adb transport to 'offline': the guest is
# often still alive, only the socket handshake was lost. `adb reconnect offline`
# re-establishes it; a bounded state + sys.boot_completed poll then confirms the
# shell is actually serving again.
#
# Every job-discovery poll calls ensure_device_online FIRST, so a transient
# transport drop self-heals instead of returning an empty dumpsys that the
# downstream check would MISREAD as a "no job registered" product regression.
# If the guest is genuinely wedged (not recoverable within the budget) the lane
# fails with an accurate infrastructure reason, not a false regression.
# ---------------------------------------------------------------------------
device_state() {
  adb -s "${DEVICE}" get-state 2>/dev/null | tr -d '\r' || true
}

# Whether the emulator PROCESS is still here: a guest that never comes back
# from the Phase-B reboot reads very differently when the emulator exited on
# the reboot (CI run 41858798643: adb's console port refused afterwards) than
# when the guest is wedged inside a live emulator.
emulator_process_state() {
  if pgrep -f 'qemu-system' >/dev/null 2>&1; then echo running; else echo gone; fi
}

# Returns 0 once the device is 'device' state AND booted; 1 if it stays
# unreachable for DEVICE_ONLINE_TIMEOUT. Fast-returns when already online, so it
# is cheap to call at the top of every poll iteration.
ensure_device_online() {
  [[ "$(device_state)" == "device" ]] && return 0
  echo "[device] ${DEVICE} state='$(device_state)'; attempting adb reconnect..." >&2
  local deadline=$(( SECONDS + DEVICE_ONLINE_TIMEOUT ))
  while (( SECONDS < deadline )); do
    adb reconnect offline >/dev/null 2>&1 || true
    if [[ "$(device_state)" == "device" ]] &&
       [[ "$(adb -s "${DEVICE}" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r')" == "1" ]]; then
      echo "[device] ${DEVICE} recovered to online." >&2
      return 0
    fi
    sleep 3
  done
  echo "[device] ${DEVICE} did not recover within ${DEVICE_ONLINE_TIMEOUT}s (state='$(device_state)')." >&2
  return 1
}

# Namespace-tolerant discovery of OUR WorkManager job id(s). The AOSP job
# header line carries both the `#u<user>a<app>/<jobId>` token and the
# `<pkg>/<component>` on one line; -oE isolates the numeric jobId from the token
# (the component's own `/` is not part of that token).
# Trailing `|| true`: a `grep` with no match returns 1, which under `pipefail`
# would abort the `ids="$(discover_job_ids)"` capture via `set -e` BEFORE the
# caller's explicit empty-check + evidence dump. Empty stdout is the signal.
discover_job_ids() {
  { adb -s "${DEVICE}" shell dumpsys jobscheduler 2>/dev/null \
    | grep -aF "${SYSTEMJOB_MATCH}" \
    | grep -aoE '#u[0-9]+a[0-9]+/[0-9]+' \
    | sed -E 's@.*/@@' \
    | sort -un \
    | tr '\n' ' '; } || true
}

# Fallback discovery: WorkManager logs the OS JobScheduler id it scheduled
# ("WM-SystemJobScheduler: Scheduling work ID <uuid> (<class>), Job ID <n>"). When the
# dumpsys-based discover_job_ids comes up empty, parse those ids from the drive
# log so a force-run can still target the job by id — covering the case where
# `dumpsys jobscheduler` did not surface it grep-ably. The worker success marker
# downstream still gates a real pass, so a stale/wrong id cannot green a phase.
job_ids_from_drive_log() {
  local drivelog="$1"
  [[ -f "${drivelog}" ]] || return 0
  { grep -aoE 'Job ID [0-9]+' "${drivelog}" 2>/dev/null \
    | sed -E 's/^Job ID //' | sort -un | tr '\n' ' '; } || true
}

# Same idea, but from the whole-phase logcat. A FAST drive (the ~1s negative
# phases) DETACHES before WorkManager's async SystemJobScheduler.schedule()
# emits the Job ID, so the id never reaches the drive log — only the logcat that
# start_logcat began BEFORE the drive. Restrict to the app's LIVE pid(s) so
# other apps' WorkManager scheduling (wellbeing, GMS) cannot leak a foreign
# Job ID (`$3` is the pid column of `logcat -v threadtime`).
job_ids_from_logcat() {
  local logfile="$1"
  [[ -f "${logfile}" ]] || return 0
  local pids
  pids="$(adb -s "${DEVICE}" shell pidof "${PKG}" 2>/dev/null | tr -d '\r' | tr ' ' '|')"
  [[ -z "${pids}" ]] && return 0
  { awk -v pids="${pids}" '
      $3 ~ ("^(" pids ")$") && /WM-SystemJobScheduler: Scheduling work ID/ {
        if (match($0, /Job ID [0-9]+/)) print substr($0, RSTART + 7, RLENGTH - 7)
      }' "${logfile}" 2>/dev/null | sort -un | tr '\n' ' '; } || true
}

# Comprehensive JobScheduler / app-state diagnostics for a discovery miss, so a
# genuine "job absent" cause (app force-stopped? killed? stopped-state? a
# constraint dropping it?) is VISIBLE in the CI log rather than inferred.
dump_job_diagnostics() {
  local drivelog="${1:-}"
  {
    echo "-- pidof ${PKG} (is the app process still alive?):"
    adb -s "${DEVICE}" shell pidof "${PKG}" 2>&1 || true
    echo "-- dumpsys package ${PKG} (stopped-state / user flags):"
    adb -s "${DEVICE}" shell dumpsys package "${PKG}" 2>/dev/null \
      | grep -aiE 'stopped=|User 0:|flags=\[' | head -6 || true
    echo "-- cmd jobscheduler get-job-state ${PKG} 0:"
    adb -s "${DEVICE}" shell cmd jobscheduler get-job-state "${PKG}" 0 2>&1 || true
    echo "-- dumpsys jobscheduler (haven / androidx.work / registered-count):"
    adb -s "${DEVICE}" shell dumpsys jobscheduler 2>&1 \
      | grep -aiE 'haven|androidx\.work|Registered [0-9]+ job|SystemJobService' \
      | head -30 || true
    if [[ -n "${drivelog}" && -f "${drivelog}" ]]; then
      echo "-- WorkManager scheduling lines in the drive log:"
      grep -aE 'WM-SystemJobScheduler|Unable to schedule|Job ID' "${drivelog}" | tail -6 || true
    fi
  } >&2
}

# Force-run one job in the A4 namespace, with a no-namespace fallback for images
# whose `cmd jobscheduler` lacks `-n`. The marker poll is the real success
# signal, so a per-id error here is logged, not fatal.
run_one_job() {
  local id="$1" out
  out="$(adb -s "${DEVICE}" shell cmd jobscheduler run -f -n "${JOB_NAMESPACE}" "${PKG}" "${id}" 2>&1 || true)"
  echo "  [run -n ${JOB_NAMESPACE}] id=${id}: ${out:-<no output>}"
  # 'could not find' matches AOSP's CMD_ERR_NO_JOB ("Could not find job to run")
  # — note that string has "not find", not "not found", so it is listed
  # explicitly (relevant only under a future WorkManager namespace drift).
  # A here-string, not `printf | grep -q`: printf writes a multi-line value in
  # several writes, and a grep that exits on its match SIGPIPEs the rest into
  # rc 141, which pipefail hands the `if` as "no match".
  if grep -qiE 'error|unknown option|invalid|no such|not found|could not find' <<<"${out}"; then
    out="$(adb -s "${DEVICE}" shell cmd jobscheduler run -f "${PKG}" "${id}" 2>&1 || true)"
    echo "  [run fallback] id=${id}: ${out:-<no output>}"
  fi
}

force_run_all() {
  local ids="$1" id
  for id in ${ids}; do
    run_one_job "${id}"
  done
}

# Force-run the WorkManager job id(s) in a RETRY loop until `marker` appears in
# `logfile`, or `timeout_s` elapses. Returns 0 on the marker, 1 on timeout.
# `drivelog` + `seed_ids` feed the per-round re-discovery; `seed_ids` is the
# pre-go_cold discovered set (the one-off keeps a STABLE JobScheduler id, so
# seeding guarantees it is force-run every round even if a post-kill re-discovery
# momentarily comes up empty while the app process is dead).
#
# WHY a retry loop instead of a single force_run_all + wait (the previous design,
# which flaked on Phase C2):
#   * The FIRST force-run after go_cold lands in a FRESH app process, and every
#     fresh process's WorkManager init runs ForceStopRunnable (`am kill` / the
#     reinstall leave a REASON_USER_REQUESTED exit that WM reads as "force-
#     stopped"). ForceStopRunnable INTERRUPTS the just-started worker — logcat:
#     onStopJob -> "WorkerWrapper interrupted" -> "is ENQUEUED; not doing any
#     work and rescheduling for later execution" — and re-enqueues the one-off
#     with its ~60s initialDelay reapplied; it does NOT run.
#   * With a single force-run the worker then booted ONLY if that fresh process
#     happened to survive ~60s so WorkManager's IN-PROCESS DelayedWorkTracker
#     fired the delayed one-off — a race the Android app-freezer wins or loses
#     per run (Phase A/C1 survived ~60-70s and passed; a C2 process froze at
#     +16s and the worker NEVER booted within 240s -> false lane failure).
#
# HOW the loop converges deterministically:
#   * ForceStopRunnable fires at most ONCE per process init and re-arms its
#     sentinel. The force-run process is FROZEN, not killed, after it comes up
#     (logcat "freezing <pid>"), so it stays resident. A SECOND force-run, issued
#     one SHORT round-gap later (FORCE_RUN_ROUND_POLL, kept < the ~10s freeze
#     window), is delivered into that SAME initialized process (thawed):
#     ForceStopRunnable does NOT re-fire, WorkerWrapper runs the worker, and
#     `cmd jobscheduler run -f` bypasses the reapplied initialDelay -> it boots.
#     Each round also re-thaws the process, keeping it warm.
#   * The loop STOPS force-running the instant WorkManager logs it is executing
#     our worker (MARK_WORKER_STARTED), then waits UNINTERRUPTED for the target
#     marker. This protects Phase A's slow cold bootstrap (RustLib + keyring +
#     SQLCipher, ~10-30s under mlock) from a force-run that could RESTART an
#     already-running job (run -f-on-a-running-job semantics are image-dependent;
#     never rely on it being a no-op).
#
# The per-round app pid is logged so a divergence (the mlock-heavy process being
# LMK-reaped between rounds, each respawn re-firing ForceStopRunnable) is
# diagnosable as an infra limit from the CI log rather than misread as a product
# regression. On timeout the job diagnostics are dumped before returning 1.
force_run_until_marker() {
  local logfile="$1" marker="$2" timeout_s="$3" drivelog="$4" seed_ids="$5"
  local deadline=$(( SECONDS + timeout_s )) round=0 ids pid worker_started=0
  while (( SECONDS < deadline )); do
    round=$(( round + 1 ))
    ensure_device_online || true
    # Guard BEFORE (re-)force-running: if the target marker is already present we
    # are done; if the worker already began executing (possibly at the tail of the
    # previous round's poll), do NOT force-run again — fall through to the
    # uninterrupted wait so a slow in-progress bootstrap is never restarted.
    if grep -aqF -- "${marker}" "${logfile}" 2>/dev/null; then
      echo "[force-run] marker observed on round ${round}."
      return 0
    fi
    if grep -aqF -- "${MARK_WORKER_STARTED}" "${logfile}" 2>/dev/null; then
      worker_started=1
      break
    fi
    # Re-discover CURRENT ids each round (ForceStopRunnable RENUMBERS the periodic
    # on reschedule); union with the stable seed so the one-off is always targeted.
    ids="$(printf '%s %s %s %s' "${seed_ids}" \
      "$(job_ids_from_drive_log "${drivelog}")" \
      "$(job_ids_from_logcat "${logfile}")" \
      "$(discover_job_ids)" \
      | tr ' ' '\n' | grep -aE '^[0-9]+$' | sort -un | tr '\n' ' ' || true)"
    pid="$(adb -s "${DEVICE}" shell pidof "${PKG}" 2>/dev/null | tr -d '\r' || true)"
    echo "[force-run round ${round}] job id(s): ${ids:-<none>} app-pid: ${pid:-<none>}"
    # The worker may have begun executing DURING the multi-adb re-discovery above;
    # re-check right before firing so we never force-run into an already-running
    # worker (keeps Phase A's slow cold bootstrap uninterrupted in that narrow
    # window too — see the MARK_WORKER_STARTED rationale in this function's doc).
    if grep -aqF -- "${MARK_WORKER_STARTED}" "${logfile}" 2>/dev/null; then
      worker_started=1
      break
    fi
    force_run_all "${ids}"
    # In-round poll (1s granularity): return on the target marker; STOP the
    # hammer the instant the worker is executing (then fall to the wait below).
    local sub_deadline=$(( SECONDS + FORCE_RUN_ROUND_POLL ))
    while (( SECONDS < sub_deadline && SECONDS < deadline )); do
      if grep -aqF -- "${marker}" "${logfile}" 2>/dev/null; then
        echo "[force-run] marker observed on round ${round}."
        return 0
      fi
      if grep -aqF -- "${MARK_WORKER_STARTED}" "${logfile}" 2>/dev/null; then
        worker_started=1
        break
      fi
      sleep 1
    done
    if (( worker_started == 1 )); then
      break
    fi
  done

  # Worker is executing (or the hammer budget ran out): wait UNINTERRUPTED for
  # the target marker up to the remaining deadline — no more force-runs.
  if (( worker_started == 1 )); then
    echo "[force-run] worker executing; awaiting marker uninterrupted (no more force-runs)."
  fi
  local remaining=$(( deadline - SECONDS ))
  if (( remaining < 1 )); then
    remaining=1
  fi
  if wait_for_marker "${logfile}" "${marker}" "${remaining}"; then
    return 0
  fi
  # Timed out — surface WHY (offline? job gone? process never stayed resident?).
  echo "---- force-run loop timed out after ${round} round(s) — diagnostics ----" >&2
  dump_job_diagnostics "${drivelog}"
  return 1
}

# Cold-process state WITHOUT force-stop (which would strip the scheduled job):
# HOME then `am kill` (OOM-style kill; jobs survive; process is gone). The HOME
# keyevent backgrounds the still-running app (onPause/onStop), which flushes any
# pending SharedPreferences apply() write (Android QueuedWork) so the worker's
# separate process reliably reads the consent/wipe prefs the drive just set. The
# sleep between HOME and `am kill` gives that flush time to complete.
go_cold() {
  adb -s "${DEVICE}" shell input keyevent HOME || true
  sleep 3
  adb -s "${DEVICE}" shell am kill "${PKG}" || true
  sleep 2
}

grant_perms() {
  local perm
  for perm in \
    android.permission.ACCESS_FINE_LOCATION \
    android.permission.ACCESS_COARSE_LOCATION \
    android.permission.POST_NOTIFICATIONS; do
    adb -s "${DEVICE}" shell pm grant "${PKG}" "${perm}" >/dev/null 2>&1 \
      && echo "  granted ${perm}" || echo "  WARN: could not grant ${perm}"
  done
}

# Drive an integration target on the installed APK. Bounded by `timeout` so a
# hung drive fails the phase fast instead of the whole job (matches
# run-single-avd-scenario.sh). A plain `>` redirect (never `| tee`) so a
# timeout-killed drive's orphaned adb children can't defer the shell forever.
drive_target() {
  local apk="$1" target="$2" drivelog="$3" drc=0
  echo "[drive] ${target} on ${DEVICE} (timeout ${DRIVE_TIMEOUT})"
  # --keep-app-running is LOAD-BEARING for this lane. Without it `flutter drive`
  # defaults (for --use-application-binary, i.e. not --use-existing-app) to
  # STOPPING the app when the test completes, and on Android
  # AndroidDevice.stopApp() runs `adb shell am force-stop` (flutter_tools
  # android_device.dart). `am force-stop` CANCELS the app's JobScheduler jobs —
  # including the WorkManager catch-up job the setup drive just scheduled (the
  # drive log shows `WM-SystemJobScheduler: Scheduling ... Job ID 0`, then the
  # job is gone from dumpsys). That silently defeats the whole lane: go_cold
  # below uses `am kill` (NOT force-stop) precisely to PRESERVE the scheduled
  # job, but the drive's own teardown force-stopped it first. Keeping the app
  # running leaves the job in JobScheduler for the discovery poll; go_cold then
  # OOM-style-kills the process without stripping the job.
  ( cd "${HAVEN_DIR}" && timeout --kill-after="${DRIVE_KILL_AFTER_SECS}s" "${DRIVE_TIMEOUT}" flutter drive \
      --no-pub \
      --keep-app-running \
      --device-id "${DEVICE}" \
      --use-application-binary "${apk}" \
      --driver "${DRIVER_FILE}" \
      --target "${target}" ) > "${drivelog}" 2>&1 || drc=$?
  # The gate BEFORE the echo: the drive log is world-readable once echoed, and
  # a leak (rc 1) removes it, so there is nothing left to echo either way.
  local grc=0
  logscan_gate host "${NEEDLE_DIR}" -- --sink "drive=${drivelog}" --report "${LOGSCAN_REPORT}" || grc=$?
  if (( grc != 0 )); then
    fail "log-privacy gate failed on the drive log of ${target} (rc ${grc}) — see the line(s) above."
  fi
  cat "${drivelog}" || true
  if (( drc != 0 )); then
    fail "drive of ${target} failed (rc=${drc}) — cannot arm the worker state."
  fi
  # A zero exit code is necessary, not sufficient: `flutter drive` reports
  # success whenever the failure happened outside a `testWidgets` body, because
  # integrationDriver only sees results the integration_test binding recorded
  # for those bodies (drive-log-lib.sh). This lane's whole purpose is to leave
  # ARMED state behind, and every arming step lives in a setUpAll-shaped
  # position — exactly the blind spot.
  if drive_log_reports_test_failure "${drivelog}"; then
    echo "---- app-side failure evidence ----" >&2
    drive_log_failure_evidence "${drivelog}" >&2
    fail "drive of ${target} exited 0 but the ON-DEVICE suite reported failures \
— the worker state is NOT armed and every later phase would mis-diagnose."
  fi
}

# strfry activity probes for the SILENCE assertions. Lead with connection-line
# grep (robust to volume), corroborate with total line count.
strfry_conn_count() {
  docker logs strfry 2>&1 \
    | grep -icE 'connection (open|opened|established|accepted)|new connection|client connected' \
    || true
}
strfry_line_count() {
  { docker logs strfry 2>&1 | wc -l | tr -d ' '; } || true
}

# ---------------------------------------------------------------------------
# APK resolution (CI: prebuilt path passed in; LOCAL: build on demand)
# ---------------------------------------------------------------------------
resolve_apk() {
  local provided="$1" target="$2" staged="$3"
  if [[ -n "${provided}" && -f "${provided}" ]]; then
    printf '%s' "${provided}"
    return 0
  fi
  echo "[build] no prebuilt APK for ${target}; building on demand (LOCAL)..." >&2
  # Compiling means declaring the receive path: `liveSyncEnabled` is
  # `bool.fromEnvironment('HAVEN_LIVE_SYNC', defaultValue: true)`, so an omitted
  # define silently produces a live-sync build — here that would mean a local
  # repro compiled differently from the CI lane it reproduces
  # (CI_HARDENING_BACKLOG.md A7). CI never reaches this branch (the workflow
  # stages prebuilt APKs), so the requirement costs the lane nothing.
  if [[ -z "${HAVEN_LIVE_SYNC:-}" ]]; then
    echo "ERROR: HAVEN_LIVE_SYNC is not set and this local fallback is about to" >&2
    echo "       COMPILE the app. Export HAVEN_LIVE_SYNC=true|false (the lane" >&2
    echo "       sets 'true')." >&2
    exit 2
  fi
  if [[ ! "${HAVEN_LIVE_SYNC}" =~ ^(true|false)$ ]]; then
    echo "ERROR: HAVEN_LIVE_SYNC must be exactly 'true' or 'false' (got '${HAVEN_LIVE_SYNC}')." >&2
    exit 2
  fi
  # HAVEN_GRADLE_DEPS-EXEMPT: a local run's fallback; the CI lane stages the APKs build-integration-apks.sh made offline, so this build never runs there.
  ( cd "${HAVEN_DIR}" && flutter build apk \
      --debug \
      --target-platform android-x64 \
      --target="${target}" \
      --dart-define=HAVEN_E2E_RELAY="${RELAY_URL}" \
      --dart-define=HAVEN_LIVE_SYNC="${HAVEN_LIVE_SYNC}" >&2 )
  cp "${HAVEN_DIR}/build/app/outputs/flutter-apk/app-debug.apk" "${staged}"
  printf '%s' "${staged}"
}

# ---------------------------------------------------------------------------
# Phases
# ---------------------------------------------------------------------------

phase_a() {
  echo "============================================================"
  echo "Phase A — isolate-bootstrap + peer-delivery proof (positive)"
  echo "============================================================"
  reset_strfry "phase A"

  # The one fresh install in this lane, so the one whose broadcasts can relaunch
  # MainActivity under the drive if they land late (app-install-lib.sh).
  echo "[install] fresh install of setup APK"
  install_fresh "${DEVICE}" "${APK_SETUP}" \
    || fail "the fresh install of the setup APK did not complete (see the ERROR above)."
  grant_perms
  # What background sends also need. Before the drive, for a worker that runs
  # in its process.
  grant_background_location
  mark_service_killed_by_system

  # Capture logcat for the WHOLE phase (started BEFORE the drive), so the one-off
  # worker's markers are captured whether it runs COLD (after go_cold + force-run
  # — the normal case) or, if a slow drive ever outlasts its ~60s initial delay,
  # EARLY in the still-live process. Either way the bootstrap/sweep proof holds.
  start_logcat "${LOG_DIR}/logcat.a.log"

  drive_target "${APK_SETUP}" "${TARGET_SETUP}" "${LOG_DIR}/drive.a.log"
  # Freshness anchor for the delivery assertion. The setup drive publishes Bob's
  # kind-445 near its end, so the drive's exit is a safe (slightly pessimistic)
  # stand-in for `created_at`. Everything between here and the sweep counts
  # against DECRYPT_FRESHNESS_S.
  local seed_at="${SECONDS}"

  # Discover the WorkManager JobScheduler id(s) to force-run. WorkManager on API
  # 34 schedules into the `androidx.work.systemjobscheduler` NAMESPACE, which the
  # plain `dumpsys jobscheduler | grep` in discover_job_ids CANNOT see (proven —
  # the job runs via `cmd jobscheduler run -f -n <namespace>` but never shows in
  # that grep). So the RELIABLE source is the id WorkManager logs verbatim in the
  # drive ("Scheduling work ID <uuid> (<class>), Job ID <n>"), which covers BOTH the
  # production periodic task AND the CI one-off task — the periodic only
  # reschedules when force-run early (WM behavior), the ONE-OFF is what actually
  # boots the cold worker. Union with any dumpsys-visible ids for
  # belt-and-suspenders; force_run_all targets the namespace.
  local ids="" log_ids="" logcat_ids="" dump_ids=""
  local deadline=$(( SECONDS + JOB_REGISTER_TIMEOUT ))
  while (( SECONDS < deadline )); do
    ensure_device_online ||
      fail "emulator ${DEVICE} went OFFLINE and did not recover — CI infrastructure/emulator instability, NOT a WorkManager regression. See the diag artifact."
    log_ids="$(job_ids_from_drive_log "${LOG_DIR}/drive.a.log")"
    logcat_ids="$(job_ids_from_logcat "${LOG_DIR}/logcat.a.log")"
    dump_ids="$(discover_job_ids)"
    ids="$(printf '%s %s %s' "${log_ids}" "${logcat_ids}" "${dump_ids}" | tr ' ' '\n' | grep -aE '^[0-9]+$' | sort -un | tr '\n' ' ' || true)"
    [[ -n "${ids// /}" ]] && break
    sleep 3
  done
  if [[ -z "${ids// /}" ]]; then
    echo "---- no WorkManager Job ID after ${JOB_REGISTER_TIMEOUT}s (app alive) — diagnostics ----" >&2
    dump_job_diagnostics "${LOG_DIR}/drive.a.log"
    fail "no WorkManager Job ID in the drive log, logcat, or dumpsys for ${PKG} within ${JOB_REGISTER_TIMEOUT}s — the worker was never scheduled."
  fi
  echo "[phase-a] WM JobScheduler id(s) to force-run (periodic + one-off): ${ids}"

  go_cold

  if ! force_run_until_marker "${LOG_DIR}/logcat.a.log" "${MARK_BOOTSTRAP_OK}" \
        "${MARKER_TIMEOUT}" "${LOG_DIR}/drive.a.log" "${ids}"; then
    echo_log_tail "${LOG_DIR}/logcat.a.log"
    fail "worker never logged '${MARK_BOOTSTRAP_OK}' within ${MARKER_TIMEOUT}s (isolate bootstrap failed)."
  fi
  echo "[phase-a] bootstrap ok observed."
  if ! wait_for_marker "${LOG_DIR}/logcat.a.log" "${MARK_SWEEP_COMPLETE}" "${MARKER_TIMEOUT}"; then
    echo_log_tail "${LOG_DIR}/logcat.a.log"
    fail "worker never logged '${MARK_SWEEP_COMPLETE}' within ${MARKER_TIMEOUT}s (sweep did not run)."
  fi
  assert_wake_file_deleted
  # Printed before the sweep, so the sweep's marker above has already flushed it.
  assert_sends_permitted "${LOG_DIR}/logcat.a.log" true "the setup made every choice that allows it"
  # Phase B reboots with sharing on.
  forget_service_status

  local circles locations relay_errors
  circles="$(parse_counter "${LOG_DIR}/logcat.a.log" circles)"
  locations="$(parse_counter "${LOG_DIR}/logcat.a.log" locations)"
  relay_errors="$(parse_counter "${LOG_DIR}/logcat.a.log" relayErrors)"
  echo "[phase-a] sweep counters: circles=${circles:-?} locations=${locations:-?} relayErrors=${relay_errors:-?}"

  if [[ -z "${circles}" ]] || (( circles < 1 )); then
    fail "sweep reported circles=${circles:-<none>} (<1) — worker did not open the app's circle DB."
  fi
  echo "[phase-a] bootstrap sub-proof: cold isolate booted Rust+keyring+SQLCipher, opened the DB, swept circles>=1."

  # --- Delivery assertion (B2) ---------------------------------------------
  # `locations` is the sweep's eventsApplied counter. Phase A's relay holds
  # exactly ONE h-tagged event — the kind-445 the setup drive had Bob publish —
  # so locations>=1 with relayErrors==0 means that peer event was fetched from
  # the relay and applied by the engine, i.e. decrypted by a background wake.
  local elapsed=$(( SECONDS - seed_at ))
  if [[ "${REQUIRE_DECRYPT}" != "1" ]]; then
    if [[ -n "${locations}" ]] && (( locations >= 1 )) \
       && [[ -n "${relay_errors}" ]] && (( relay_errors == 0 )); then
      echo "[phase-a] DECRYPTION OBSERVED (evidence-only, M7_REQUIRE_DECRYPT=${REQUIRE_DECRYPT}):" \
           "locations=${locations} relayErrors=0."
    else
      echo "[phase-a] NOTE: decryption NOT observed and M7_REQUIRE_DECRYPT=${REQUIRE_DECRYPT}" \
           "(locations=${locations:-?} relayErrors=${relay_errors:-?}) — evidence only." >&2
    fi
    echo "[phase-a] PASS (bootstrap only — delivery assertion disabled)."
    return 0
  fi

  # Reachability first, so a locations=0 caused by the harness never reads as a
  # delivery regression. The CI dispatcher installs the process-global ws://
  # loopback opt-in that the cold process cannot inherit.
  if grep -aqF -- "${MARK_CI_LOOPBACK_FAILED}" "${LOG_DIR}/logcat.a.log" 2>/dev/null; then
    echo_log_tail "${LOG_DIR}/logcat.a.log"
    fail "the CI dispatcher could not arm the ws:// loopback opt-in in the cold worker (HARNESS failure, not a delivery regression): ${MARK_CI_LOOPBACK_FAILED}"
  fi
  if ! grep -aqF -- "${MARK_CI_LOOPBACK_ARMED}" "${LOG_DIR}/logcat.a.log" 2>/dev/null; then
    echo_log_tail "${LOG_DIR}/logcat.a.log"
    fail "the cold worker never logged '${MARK_CI_LOOPBACK_ARMED}' — it ran the PRODUCTION dispatcher, so it could not reach ws://; registerM7CiOneOffCatchup must re-point the WorkManager callback handle at m7CiCallbackDispatcher AFTER registerBackgroundCatchup()."
  fi
  echo "[phase-a] cold worker armed the ws:// loopback opt-in (relay reachable)."

  # Freshness: past 228 s (NIP-40 expiration) the relay pool drops the seeded
  # event on receipt, so a zero below would be lane timing, not delivery.
  if (( elapsed > DECRYPT_FRESHNESS_S )); then
    fail "seed→sweep took ${elapsed}s (> ${DECRYPT_FRESHNESS_S}s): the seeded kind-445 may have aged past its 228 s NIP-40 window, where the relay pool drops it on receipt. This is a LANE-TIMING failure, not proof of a delivery regression — re-run, and if it persists shorten the force-run path rather than raising M7_DECRYPT_FRESHNESS_S toward 228."
  fi

  if [[ -z "${locations}" ]] || (( locations < 1 )) \
     || [[ -z "${relay_errors}" ]] || (( relay_errors != 0 )); then
    echo_log_tail "${LOG_DIR}/logcat.a.log"
    fail "BACKGROUND DELIVERY FAILED: the cold worker reached the relay (opt-in armed) but did not apply the seeded peer location — locations=${locations:-<none>} (want >=1) relayErrors=${relay_errors:-<none>} (want 0), seed→sweep ${elapsed}s. A peer kind-445 published before the wake was not received in the background."
  fi
  echo "[phase-a] PASS (deterministic): cold isolate booted, reached the relay, and DECRYPTED the seeded peer location" \
       "(locations=${locations} relayErrors=0, seed→sweep ${elapsed}s)."
}

phase_b() {
  echo "============================================================"
  echo "Phase B — reboot re-arm (consent still ON)"
  echo "============================================================"
  echo "[phase-b] restarting the guest: a clean power-off, then the same AVD booted again..."
  restart_guest
  if ! wait_for_boot "${BOOT_TIMEOUT}"; then
    fail "guest did not reach sys.boot_completed=1 within ${BOOT_TIMEOUT}s after its restart" \
         "(adb state='$(device_state)', emulator process $(emulator_process_state))."
  fi
  adb -s "${DEVICE}" shell wm dismiss-keyguard >/dev/null 2>&1 || true
  echo "[phase-b] boot complete."

  # Reboot PERSISTENCE proof. WorkManager's RescheduleReceiver (registered for
  # BOOT_COMPLETED) re-schedules the PERIODIC catch-up job from its Room DB after
  # boot. We assert that WIRING is intact — the RescheduleReceiver is resolvable
  # (below) — plus a best-effort observation that WorkManager re-scheduled after
  # boot. The cold worker RUN is proven by Phase A's ONE-OFF task: a PERIODIC
  # task cannot be force-run early (WorkManager reschedules it via
  # ForceStopRunnable + periodic-timing — see docs/E2E_TROUBLESHOOTING.md), so a
  # post-reboot force-run of the periodic would NOT run the worker. Phase B
  # therefore proves reboot re-arm WIRING + persistence, not a second cold run.
  assert_reboot_receiver_resolvable

  start_logcat "${LOG_DIR}/logcat.b.log"
  if wait_for_marker "${LOG_DIR}/logcat.b.log" "WM-SystemJobScheduler: Scheduling" "${JOB_REARM_TIMEOUT}"; then
    echo "[phase-b] WorkManager re-scheduled work after boot (RescheduleReceiver path observed)."
  else
    echo "[phase-b] NOTE: no WorkManager re-schedule log within ${JOB_REARM_TIMEOUT}s" \
         "(non-fatal — the receiver resolvability above is the load-bearing proof)." >&2
  fi
  echo "[phase-b] PASS: reboot re-arm wiring verified (BootResumeReceiver resolvable, plugin RebootReceiver absent)."
}

assert_reboot_receiver_resolvable() {
  local action out dump
  # Here-strings, as in run_one_job: piped from printf, a whole receiver list or
  # package dump SIGPIPEs on an early match and reads as "not resolvable".
  dump="$(adb -s "${DEVICE}" shell dumpsys package "${PKG}" 2>/dev/null || true)"
  for action in android.intent.action.BOOT_COMPLETED android.intent.action.MY_PACKAGE_REPLACED; do
    out="$(adb -s "${DEVICE}" shell cmd package query-receivers --components -a "${action}" 2>/dev/null || true)"
    if grep -qF "${PKG}/" <<<"${out}" && grep -qF "${BOOT_RECEIVER}" <<<"${out}"; then
      echo "[phase-b] ${BOOT_RECEIVER} resolvable for ${action##*.}."
    # Fallback for images whose `cmd package query-receivers` syntax differs.
    elif grep -qF "${BOOT_RECEIVER}" <<<"${dump}" && grep -qF "${action}" <<<"${dump}"; then
      echo "[phase-b] ${BOOT_RECEIVER} and ${action##*.} present in dumpsys package (fallback resolution check)."
    else
      fail "${BOOT_RECEIVER} not resolvable for ${action##*.} — the manifest receiver or its intent-filter regressed (guard 14c)."
    fi
  done
  # The plugin's receiver would start the service on options an old build
  # stored, outside the resume rule: tools:node="remove" must keep it out of
  # the merged manifest entirely.
  if grep -qF "${PLUGIN_REBOOT_RECEIVER}" <<<"${dump}"; then
    fail "the plugin RebootReceiver is in the installed package — tools:node=\"remove\" regressed (guard 14c)."
  fi
  echo "[phase-b] plugin RebootReceiver absent from the installed package."
}

# Restarts the guest the way a phone is restarted: powered off, then booted
# again from what it persisted, with BOOT_COMPLETED sent to the app. Not
# `adb reboot`: the emulator process itself exited on that in-place reset in
# 2 of 14 runs (CI runs 41858798643 and 41944390485), leaving nothing to boot.
# A powered-off guest's emulator exits by design, and the same AVD is launched
# again with the options the workflow launched it with.
restart_guest() {
  local emulator="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}/emulator/emulator" avd
  local port="${DEVICE#emulator-}"
  [[ -x "${emulator}" ]] || fail "phase b: no emulator launcher under the SDK root to boot the guest again."
  [[ -n "${M7_EMULATOR_OPTIONS:-}" ]] \
    || fail "phase b: M7_EMULATOR_OPTIONS is unset; the workflow passes the options it launched the emulator with."
  avd="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" emu avd name 2>/dev/null | head -n 1 | tr -d '\r' || true)"
  [[ -n "${avd}" && "${avd}" != KO* ]] || fail "phase b: the emulator did not name its AVD."
  # `reboot` never exits on the guest, so the shell ends only when the guest
  # drops it: bounded like every other read here.
  timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell reboot -p >/dev/null 2>&1 || true
  local deadline=$(( SECONDS + SHUTDOWN_TIMEOUT ))
  while (( SECONDS < deadline )); do
    [[ "$(emulator_process_state)" == gone ]] && break
    sleep 2
  done
  [[ "$(emulator_process_state)" == gone ]] \
    || fail "phase b: the emulator was still running ${SHUTDOWN_TIMEOUT}s after the guest was powered off."
  # Its output carries the guest's adb key, so it goes nowhere the upload reads.
  # shellcheck disable=SC2086 # the workflow's emulator-options, split as the action splits them
  # -no-snapshot-load: a snapshot in the AVD would restore a disk from before
  # the app was installed, and Phase B would then blame the product.
  setsid "${emulator}" -port "${port}" -avd "${avd}" ${M7_EMULATOR_OPTIONS} -no-snapshot-load \
    > /dev/null 2>&1 < /dev/null &
}

# The bounded poll is the whole wait, and each read is bounded too, so the
# poll reports at its deadline with the reason. An `adb wait-for-device` ahead
# of it blocked for good when the emulator itself exited on a reboot (CI run
# 41858798643). A boot is complete only once a read has seen the property NOT
# at 1, so a read answered by the guest being left can never count.
wait_for_boot() {
  local timeout_s="$1"
  local deadline=$(( SECONDS + timeout_s )) bc seen_down=0
  while (( SECONDS < deadline )); do
    bc="$(timeout "${ADB_READ_SECS}" adb -s "${DEVICE}" shell getprop sys.boot_completed 2>/dev/null | tr -d '\r' || true)"
    if [[ "${bc}" != "1" ]]; then
      seen_down=1
    elif (( seen_down )); then
      return 0
    fi
    sleep 2
  done
  return 1
}

# Shared negative phase: install-over (data preserved), drive, go cold, force-run,
# assert the expected no-op marker AND strfry silence AND no bootstrap/sweep.
run_negative_phase() {
  local name="$1" apk="$2" target="$3" marker="$4" tag="$5"
  echo "============================================================"
  echo "Phase ${name}"
  echo "============================================================"
  reset_strfry "phase ${name}"

  # Over Phase A's package, which --keep-app-running and the reboot both leave
  # installed: a replace, which keeps the data and needs no barrier.
  echo "[install] install -r ${target} (data preserved)"
  install_app "${DEVICE}" "${apk}" \
    || fail "phase ${name}: installing ${target} did not complete (see the ERROR above)."
  grant_perms

  # Capture logcat for the whole phase (before the drive) — see Phase A: the
  # one-off no-op marker is captured whether the worker runs cold or early.
  start_logcat "${LOG_DIR}/logcat.${tag}.log"
  drive_target "${apk}" "${target}" "${LOG_DIR}/drive.${tag}.log"

  # Discover the WM JobScheduler id(s) to force-run — namespace-blind dumpsys is
  # unreliable (see Phase A), so union the ids WorkManager logs in the drive
  # (periodic + CI one-off) with any dumpsys-visible ids. The ONE-OFF is what
  # actually boots the cold worker (the periodic reschedules when force-run
  # early). force_run_all targets the androidx.work namespace.
  local ids="" log_ids="" logcat_ids="" dump_ids=""
  local deadline=$(( SECONDS + JOB_REGISTER_TIMEOUT ))
  while (( SECONDS < deadline )); do
    ensure_device_online ||
      fail "phase ${name}: emulator ${DEVICE} went OFFLINE and did not recover — CI infrastructure/emulator instability, NOT a WorkManager regression. See the diag artifact."
    log_ids="$(job_ids_from_drive_log "${LOG_DIR}/drive.${tag}.log")"
    logcat_ids="$(job_ids_from_logcat "${LOG_DIR}/logcat.${tag}.log")"
    dump_ids="$(discover_job_ids)"
    ids="$(printf '%s %s %s' "${log_ids}" "${logcat_ids}" "${dump_ids}" | tr ' ' '\n' | grep -aE '^[0-9]+$' | sort -un | tr '\n' ' ' || true)"
    [[ -n "${ids// /}" ]] && break
    sleep 3
  done
  if [[ -z "${ids// /}" ]]; then
    echo "---- phase ${name}: no WM Job ID after ${JOB_REGISTER_TIMEOUT}s (app alive) — diagnostics ----" >&2
    dump_job_diagnostics "${LOG_DIR}/drive.${tag}.log"
    fail "phase ${name}: no WorkManager Job ID in the drive log, logcat, or dumpsys within ${JOB_REGISTER_TIMEOUT}s — the worker was never scheduled."
  fi
  echo "[phase-${tag}] WM JobScheduler id(s) to force-run (periodic + one-off): ${ids}"

  # After the drive, which turned sharing off: the update's own receiver can
  # no longer start the service, and the toggle alone forbids sends.
  if [[ "${marker}" == "${MARK_CONSENT_DISABLED}" ]]; then
    mark_service_killed_by_system
  fi
  go_cold

  # Baseline strfry activity AFTER am kill (drive process dead), BEFORE force-run.
  local conn0 lines0
  conn0="$(strfry_conn_count)"
  lines0="$(strfry_line_count)"

  if ! force_run_until_marker "${LOG_DIR}/logcat.${tag}.log" "${marker}" \
        "${MARKER_TIMEOUT}" "${LOG_DIR}/drive.${tag}.log" "${ids}"; then
    echo_log_tail "${LOG_DIR}/logcat.${tag}.log"
    fail "phase ${name}: worker never logged the expected no-op marker within ${MARKER_TIMEOUT}s: ${marker}"
  fi
  echo "[phase-${tag}] no-op marker observed: ${marker}"
  # Printed before the gate chain, so before that marker.
  if [[ "${marker}" == "${MARK_CONSENT_DISABLED}" ]]; then
    assert_sends_permitted "${LOG_DIR}/logcat.${tag}.log" false "the user turned background sharing off"
  fi

  # The silence below only means something if the wake COULD have reached the
  # relay. The CI dispatcher arms the ws:// loopback opt-in before the gate
  # chain runs, so require that marker here: without it the cold worker would
  # have been rejected at URL validation and strfry would be silent no matter
  # what the gate decided — an over-determined proof, which is what this phase
  # asserted until 2026-08-03 (docs/CI_HARDENING_BACKLOG.md B2).
  if ! grep -aqF -- "${MARK_CI_LOOPBACK_ARMED}" "${LOG_DIR}/logcat.${tag}.log" 2>/dev/null; then
    echo_log_tail "${LOG_DIR}/logcat.${tag}.log"
    fail "phase ${name}: cold worker never logged '${MARK_CI_LOOPBACK_ARMED}' — the relay was unreachable by construction, so the strfry-silence proof below would be vacuous."
  fi
  echo "[phase-${tag}] relay was reachable (loopback opt-in armed) — silence below proves the GATE."

  # Settle, then prove ZERO network + no bootstrap/sweep.
  sleep 5
  local conn1 lines1
  conn1="$(strfry_conn_count)"
  lines1="$(strfry_line_count)"
  docker logs strfry > "${LOG_DIR}/strfry.${tag}.log" 2>&1 || true
  if [[ "${conn1}" != "${conn0}" ]]; then
    fail "phase ${name}: strfry connection lines changed (${conn0} -> ${conn1}) — the wake reached the relay."
  fi
  if [[ "${lines1}" != "${lines0}" ]]; then
    # L2: corroborating check only. A late connection-teardown log line from the
    # am-kill'd drive process can change the line count without any wake
    # activity, so this must NOT hard-fail — the connection-count check above is
    # the authoritative silence proof (a wake reaching the relay would OPEN a
    # new connection, which conn-count catches).
    echo "[phase-${tag}] note: strfry log line count changed (${lines0} ->" \
         "${lines1}) but connection count is unchanged — treating as drive-" \
         "teardown noise, not a wake." >&2
  fi
  assert_marker_absent "${LOG_DIR}/logcat.${tag}.log" "${MARK_BOOTSTRAP_OK}" "phase ${name}"
  assert_marker_absent "${LOG_DIR}/logcat.${tag}.log" "${MARK_SWEEP_COMPLETE}" "phase ${name}"
  echo "[phase-${tag}] PASS: gate declined the wake; strfry silent (conn=${conn0}, lines=${lines0}); no bootstrap/sweep."
}

# ---------------------------------------------------------------------------
# main
# ---------------------------------------------------------------------------
main() {
  for dep in "${START_STRFRY}" "${STOP_STRFRY}" "${SECRET_SCAN}"; do
    [[ -f "${dep}" ]] || fail "required helper not found: ${dep}"
  done
  [[ -f "${HAVEN_DIR}/pubspec.yaml" ]] || fail "Haven project not found at ${HAVEN_DIR}"
  [[ -f "${HAVEN_DIR}/${DRIVER_FILE}" ]] || fail "${DRIVER_FILE} missing — required by flutter drive."

  # D6 self-guard: this lane is meaningless with the flag OFF; fail loudly so a
  # rollback that forgets to remove the ci.yml fan-out entry doesn't run a lane
  # that can never register a task.
  if ! grep -qE 'const bool backgroundCatchupEnabled = true;' \
      "${HAVEN_DIR}/lib/src/providers/live_sync_provider.dart"; then
    fail "backgroundCatchupEnabled is not 'true' — this lane requires the flag ON. Remove the ci.yml fan-out entry if rolling back (plan §7)."
  fi

  mkdir -p "${LOG_DIR}"

  echo "M7 background-catch-up runtime lane — relay=${RELAY_URL} require_decrypt=${REQUIRE_DECRYPT} decrypt_freshness=${DECRYPT_FRESHNESS_S}s"
  if [[ "${REQUIRE_DECRYPT}" != "1" ]]; then
    echo "WARNING: M7_REQUIRE_DECRYPT=${REQUIRE_DECRYPT} — Phase A will NOT assert background delivery," \
         "only bootstrap. CI pins this to 1 (docs/CI_HARDENING_BACKLOG.md B2)." >&2
  fi

  # Resolve all three APKs up front (build any missing ones BEFORE the phases so
  # a LOCAL build never interleaves with a force-run).
  APK_SETUP="$(resolve_apk "${1:-}" "${TARGET_SETUP}" "${LOG_DIR}/setup.apk")"
  APK_WIPE="$(resolve_apk "${2:-}" "${TARGET_WIPE}" "${LOG_DIR}/wipe.apk")"
  APK_DISABLE="$(resolve_apk "${3:-}" "${TARGET_DISABLE}" "${LOG_DIR}/disable.apk")"
  readonly APK_SETUP APK_WIPE APK_DISABLE
  echo "APKs: setup=${APK_SETUP} wipe=${APK_WIPE} disable=${APK_DISABLE}"

  phase_a
  phase_b
  run_negative_phase "C1 — pending-wipe no-op" "${APK_WIPE}" "${TARGET_WIPE}" "${MARK_PENDING_WIPE}" "c1"
  run_negative_phase "C2 — no-network-after-disable" "${APK_DISABLE}" "${TARGET_DISABLE}" "${MARK_CONSENT_DISABLED}" "c2"

  echo
  echo "============================================================"
  echo "M7 background-catch-up lane: ALL PHASES PASSED"
  if [[ "${REQUIRE_DECRYPT}" == "1" ]]; then
    echo "  A  cold isolate bootstrap + DB open + sweep (circles>=1) + PEER LOCATION DECRYPTED"
  else
    echo "  A  cold isolate bootstrap + DB open + sweep (circles>=1) — delivery NOT asserted"
  fi
  echo "  B  job survives reboot + BootResumeReceiver resolvable + post-boot wake"
  echo "  C1 pending-wipe gate declines + strfry silence (relay was reachable)"
  echo "  C2 consent gate declines a leaked wake + strfry silence (relay was reachable)"
  echo "============================================================"
  # The secret scan runs in the EXIT trap (Security Rule 6), even here.
}

main "$@"
