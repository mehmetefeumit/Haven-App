# E2E / CI Troubleshooting

Practical guide to diagnosing the Haven end-to-end CI lanes. The three e2e
workflows reference this file from their header comments. **Read the "Diagnose
first" rule before concluding any e2e failure is a product regression — an
unhealthy emulator/simulator routinely masquerades as a functional failure.**

## The lanes

These are the lanes this guide has failure modes for — the core-flow pair, the
two that share their harness, and the integration lane. They are **not** the
full E2E fleet, which CLAUDE.md's "CI Pipeline" section inventories. Every iOS
E2E lane is a row of an `ios_batches` entry of `tooling/e2e/lanes.json`, run by
its batch's job (failure mode 35), and every Android one a
row of `tooling/e2e/lanes.json`, run as the job `E2E Android Lanes / lane
(<row id>)` with the same steps for all: `Drive` is the test, `Finish the lane`
its oracles and the log scan, `Judge the lane` prints the class word. A
row's own header is in its runner
(failure mode 28 is the relay-management lane's status target). A
symptom below is worth reading against any of them; a lane-specific
oracle is not. One thing is uniform across the whole fleet, these lanes and
the scenario lanes alike: every captured log goes through `scan-logs.sh` — the
key-material floor plus the `haven-logscan` identifier scanner — before it is
echoed or uploaded (failure mode 13; `check_logscan_wired_everywhere.sh` is
what keeps that true).

| Workflow | What it runs | How | Relay |
|---|---|---|---|
| rows `core-poll`, `core-live` | `e2e_combined.dart` (real Alice UI + synthetic Bob/Carol/Dave FFI peers); every captured log is run through `scan-logs.sh` — the key-material floor plus the `haven-logscan` identifier scanner — before it is echoed or uploaded (failure mode 13); the app's own packets are counted in the guest and judged by the oracle `app-egress-verdict` in `Finish the lane` (failure mode 29) | `flutter drive` on an AVD, behind the recording wire proxy | strfry container behind the proxy, `ws://10.0.2.2:7788` → `ws://127.0.0.1:7777` |
| `e2e-ios.yml` (`ios-core`) | in one job on one simulator, with a proven reset between them (failure mode 35): `e2e_combined.dart` on the poll path, `ios_bg_mirror_test.dart`, `e2e_combined.dart` on the live path; each lane's captures — the transcript, both unified-log exports, the relay, proxy and summary logs — are scanned on their own, a core lane's against the manifest sealed from the proxy's declarations plus the host needles (failure mode 13) | `ios-batch.sh`, which drives each lane with `run-ios-sim-scenario.sh` (`flutter test -d <udid>` on a booted simulator), the core ones behind the recording wire proxy | host-native relay behind the proxy, `ws://127.0.0.1:7788` → `ws://localhost:7777`, started and stopped per lane; none for the mirror |
| `e2e-ios.yml` (`ios-location`) | the two location tiers (`b7_ios_auth_tier_test.dart`), then a real CoreLocation fix (`b4_ios_real_gps_test.dart`), in one job on one simulator, in that order (failure mode 35); each lane's captures are scanned on their own (failure mode 13) | `ios-batch.sh`, which drives them with `run-b7-ios-auth-tier.sh` and `run-b4-ios-real-gps.sh` | the host-native relay, started and stopped per lane |
| `e2e-ios.yml` (`ios-profile`) | `e2e_profile_sharing.dart`, in a job of its own (failure mode 35), a release gate (failure mode 28), built for both simulator architectures | `ios-batch.sh`, which drives it with `run-ios-sim-scenario.sh` | host-native: the circle relay, the three profile relays (`:7778`–`:7780`) and both `local-blossom` servers, started and stopped by the lane |
| `e2e-ios.yml` (`ios-bgp-when-in-use-live-sync`, `ios-bgp-always-live-sync`, `ios-bgp-when-in-use-poll`) | the three legs of `ios_bg_publish_test.dart`, one job each (failure modes 17 and 35); the system's own lines about the app are kept and scanned as well (`sim-lifecycle.log`) | `ios-batch.sh`, which drives them with `run-ios-bg-publish.sh` | the host-native relay, started and stopped by the lane |
| row `background-catchup` | M7 background catch-up runtime proof (4 phases + a guest reboot); each drive log is gated through `scan-logs.sh` (host needles) before it is echoed, and the whole log directory before upload (failure mode 13) | `run-m7-background-catchup.sh` under `reactivecircus/android-emulator-runner` | strfry container, `ws://10.0.2.2:7777` |
| `e2e-nightly.yml` | The rows marked `nightly`, every night; by hand, those or the one lane its `filter` names, on any branch: `gh workflow run e2e-nightly.yml --ref <branch> -f filter=core-live` (or `ios-core-live`, any id of `tooling/e2e/lanes.json`) | schedule and `workflow_dispatch` | as the lane |
| `soak-core.yml` | the Tier-1 soak rig (`tooling/soak`): several whole Haven devices in one process against hermetic relays broken on a seeded schedule, grading haven-core's invariants; no app, no emulator. Every capture is scanned twice before the upload — against the manifest the rig sealed from its own declarations and against the host needles (failure mode 14) | `run-soak-core.sh` under `run-with-deadline.sh`, on a plain ubuntu runner | in-process `nostr-relay-builder` relays, ws:// loopback |
| `soak-nightly.yml` | the same rig at the `nightly` profile on four matrix slots (`Soak Core (nightly, s1)` … `s4`), each with its own seed from `scripts/ci/soak_seed.sh` (the run's `created_at`, never the local clock); the three expected-red arms (C7/C8/C9) are deliberately NOT in the nightly — `verdict.log` keeps a run's first violation only, so they would mask every later defect — and are asserted red by `cargo test` instead, so a red night is a finding. A red night files one issue per key (`docs/SOAK_LANE.md`, "When a night goes red") | cron `23 0 * * 1-6`, or `workflow_dispatch` with a pinned `seed` and 1–4 `slots`; each slot calls `soak-core.yml` | as `soak-core.yml` |
| `soak-weekly.yml` | the same rig at the `weekly` profile on one slot (`Soak Core (weekly, s1)`), seeded the same way: the only lane running S03's `lost-commit-unnamed` and S17's `full-intake` (each waits out the 684-second delivery-silence window) and the arms held out of the nightly by price or by the owner (S05's `kill-receive-auto-commit`, S25, S27, S28, S29). A red week files one `soak(weekly): <key>` issue per key, as a night does | cron `47 9 * * 0`, or `workflow_dispatch` with a pinned `seed` and 1–4 `slots`; each slot calls `soak-core.yml` | as `soak-core.yml` |
| `launch-gate-android.yml` | the RELEASE APKs built by `scripts/build_release.sh apk` (R8, AOT, obfuscated) — or, in `release-build.yml`, the tag's exact signed artifacts — cold-launched from the launcher: fresh (with a photo picked through the real Photo Picker and uCrop on the create screen), after a cold relaunch, and installed over the previous non-yanked release and v0.1.13 with their data kept, the first MapShell turning background sharing on and saving a photo through Settings › Identity; `check_apk_loadable.sh` on all three APKs. Only the log-privacy-gated summaries are uploaded, never logcat or a UI dump (failure mode 26) | `run-launch-gate-android.sh` (+ `photo-picker-lib.sh`) under `run-with-deadline.sh` on an api-34 AOSP `default` x86_64 AVD without Google Play services AND an api-35 `google_apis` one (one job each) in airplane mode, behind the host egress guard | none — offline by design: a release build knows only production relays |
| `launch-gate-ios.yml` | the production `main()` in the Release native configuration (debug Dart: the simulator runs nothing else) on a simulator: fresh, cold relaunch, and installed over the previous release's simulator build; `check_ios_app_loadable.sh` on the app (failure mode 27) | `run-launch-gate-ios.sh` driving a standalone XCUITest bundle (`tooling/e2e/ios-launch-gate`) | none — egress blocked by pf (or a hosts sinkhole) |
| row `profile-android-ui` | `e2e_profile_ui_photo.dart`: the Identity-page photo trip through the REAL Photo Picker and uCrop with background sharing on (cancel, pick, rename, replace, remove, re-add), each edit asserted as one kind-0 on every profile relay, Bob downloading through the Primal mimic's 302; a release gate job (failure mode 28) | `run-photo-ui-scenario.sh`: seeds the gallery, runs the host sidecar beside `run-single-avd-scenario.sh` | strfry containers (circle + three profile relays), the Primal-mimicking `local-blossom` (primary, `:3000` + CDN `:3001`) and the hzrd149 container (fallback, `:3002`) |
| row `integration` | nine component targets (`smoke_test`, `app_test`, `keyring_test`, …, `onboarding_online_test`), one after another; the lane's one manifest is sealed from the host needles before the first target, and every target's captures and the aggregate go through `scan-logs.sh` (failure mode 13) | `run-integration-tests.sh` → `run-single-avd-scenario.sh` per target, on one AVD | strfry container reset per target, `ws://10.0.2.2:7777`; `onboarding_online_test` also gets five more, `:7778`–`:7782`: three for the profile pool, one each for discovery and location |

Every row names `HAVEN_LIVE_SYNC` in its `env`, so a lane forces its receive
path rather than inheriting the compiled-in default.

`ci.yml` runs **both paths on every commit**: `core-poll` / `ios-core-poll` on the
poll path (flag-off) and `core-live` / `ios-core-live` on the live path (flag-on). All four gate. To re-run one
lane on a branch without the full fleet, start `e2e-nightly.yml` by hand with
its id as the `filter`: it calls the reusable workflows `ci.yml` calls, so it
cannot drift from the gate.

Note which way round the two paths sit today: `liveSyncEnabled` defaults to
**true** (M11 Phase B), so the LIVE path is what production ships. The flag-off
lane is not the default path — it keeps the retained poller, the documented
rollback path, proven for as long as it stays in the tree.

## Diagnose first (the rule)

```bash
gh run view <run_id>                                   # find the failed job
gh run download <run_id> -n lane-<row id>-<attempt> -D /tmp/x   # Android; or e2e-ios-…
```

Then read the **device/driver** logs before the app logs:

| Lane | Key artifacts |
|---|---|
| Android e2e_combined | `flutter-drive.log` (driver/isolate), `adb-logcat.log` |
| iOS | `flutter-ios-test.log`; `sim-unified.log` (Haven's own unified-log lines: `subsystem == "frb_user" OR process == "Runner"`); `sim-unified-full.log` (the whole device, last 64 MiB — see failure mode 12 for why there is no `sim.logarchive`) |
| m7 background | `diag.log` (**device state!**), `drive.a.log` (setup test result), `logcat.*.log` |

**A functional assertion cannot be trusted if the device was offline/wedged or a
second Flutter engine was present.** Check those two things first.

## Failure mode 1 — `[Sentinel kind: Collected] from resume()` (multi-engine race)

**Symptom** (e2e_android / e2e_ios). In `flutter-drive.log`:

```
VMServiceFlutterDriver: Isolate is paused at start.
VMServiceFlutterDriver: Attempting to resume isolate
Unhandled exception: [Sentinel kind: Collected] from resume()
```

and in logcat: `There is still another flutter engine connected`.

**Root cause.** The M7 foreground-task/background system (`flutter_foreground_task`)
runs its task handler in a **second Flutter engine**. Under `flutter drive`, the
integration-test driver resumes the app's main isolate, but the second engine's
presence causes the target isolate to be collected mid-resume, so the test never
starts. This surfaced when `backgroundCatchupEnabled` went live (M7-E); it is not
a REV-1/M11 defect.

**Fix.** A single-engine compile-time guard in `haven/lib/main.dart`:

```dart
if (!const bool.fromEnvironment('HAVEN_E2E_NO_BACKGROUND')) {
  FlutterForegroundTask.initCommunicationPort();
  BackgroundLocationManager.init();
}
```

`HAVEN_E2E_NO_BACKGROUND=true` is set **only** on the `e2e_combined` builds
(rows `core-poll`, `core-live`, `ios-core-poll` and `ios-core-live` in their `env`, the
iOS ones threaded through `run-ios-sim-scenario.sh`, mirroring the `HAVEN_LIVE_SYNC` "S1" pattern).
It is **never** set on the `background-catchup` row (which exists to test that system)
or in production. `e2e_combined` does not exercise the foreground service, so
opting it out is free.

Guard invariant: `scripts/ci/check_m7_native_wake_guards.sh` still pins the FGS
init + reboot receiver present, so the wrapper cannot silently disable them.

**STATUS: confirmed fixed.** `e2e_android` went green with the guard (run
29046445271), and `e2e_ios` cleared the Sentinel too — both now progress past the
driver, which is how the later-step failures below (modes 4 and 5) were exposed.

## Failure mode 2 — "no WorkManager job within 60s" (emulator went offline)

**This message is usually a MISDIAGNOSIS.** It reads as a product regression;
the real cause is almost always an unreachable emulator.

**Confirm** by reading `diag.log` in the `lane-background-catchup-<attempt>` artifact:

```
=== adb devices -l ===
emulator-5554          offline ...
=== dumpsys jobscheduler (app slice) ===
adb: device offline
```

If the device is `offline`, the WorkManager job was fine — `discover_job_ids`
was polling a dead transport. Cross-check `drive.a.log`: if the setup test shows
`All tests passed!`, the worker **was** armed.

**Root cause.** Emulator instability. This lane is memory-heavy — a cold worker
isolate boots RustLib + SQLCipher (mlock'd pages) alongside the resident app,
WorkManager, and the FGS, and Phase B reboots the guest. On a software-GPU
GH-hosted emulator, adb can drop its transport to `offline` (the guest is often
still alive — only the socket handshake was lost), or the guest can wedge under
memory pressure (the Phase-A comment already notes `sqlcipher mlock ENOMEM`).

**Fix.** `run-m7-background-catchup.sh` `ensure_device_online` — every discovery
poll first `adb reconnect offline` + `wait-for-device` + confirms
`sys.boot_completed`, bounded by `DEVICE_ONLINE_TIMEOUT` (90 s). A transient
transport drop self-heals; a genuinely-wedged guest now fails with an **accurate
infrastructure reason** instead of a false "WorkManager regression". The workflow
diag step re-handshakes before dumping so future logs distinguish a recoverable
drop from a hard wedge.

**If it recurs as a hard wedge** (device stays `offline` after reconnect): it is
emulator infrastructure, not the product. Re-run the lane; if chronic, raise AVD
RAM or reduce concurrent memory pressure.

**The emulator itself exited on the old Phase-B `adb reboot`** (runs
41858798643 and 41944390485, 2 of 14 runs: the guest logged `Reboot start`, no
device ever returned, and the emulator process was gone, with no crash output).
An in-place guest reset is what the emulator died on, so Phase B no longer does
one: `restart_guest` powers the guest off (`adb shell reboot -p`), waits up to
`SHUTDOWN_TIMEOUT` for the emulator to exit as a powered-off emulator does, and
launches the same AVD again with the workflow step's own `emulator-options`
(passed verbatim as `M7_EMULATOR_OPTIONS`; the self-test fails when the two
differ). That is a real shutdown and boot from persisted state, with
BOOT_COMPLETED sent to the app, which is what Phase B proves. Its failures name
themselves: `the emulator was still running … after the guest was powered off`,
or `guest did not reach sys.boot_completed=1 within 300s after its restart
(adb state='…', emulator process running|gone)`. Every boot read is bounded by
`ADB_READ_SECS`: in run 41944390485 an unbounded read against the dying
emulator made the 300 s boot wait report after 600 s. The script has no
`adb wait-for-device` (it blocked for good when no device came back), and a
boot counts only after a read that was not 1.

## Failure mode 3 — hang / timeout (exit 124) on the flag-on live path

**Symptom.** A flag-on lane (`HAVEN_LIVE_SYNC=true`) hangs past the inner
self-timeout and is killed by the outer step timeout (exit 124).

**Status — prove-then-gate is DONE.** This is the failure that rollout existed
to contain, and the flag-on lanes have since been promoted into `ci.yml`, where
they gate every commit beside the poll-path lanes. A 124 here is a regression to
diagnose, not an expected property of an unproven path.

It is also not an under-budgeting artefact. Every timeout in both lanes is
already a `inputs.live_sync && <flag-on> || <flag-off>` ternary — job, step,
outer deadline and inner drive timeout all widen on the flag-on path, because
the live-sync scenarios run on top of the core flow. (The two platforms pick
different values; read them off the lane rather than assuming Android's.) So a
124 means the live path genuinely stopped making progress — work it like any
other lane, starting from "Diagnose first" above.

One asymmetry to keep in mind while reading logs: the M11 scenarios in
`e2e_combined.dart` self-skip when `!liveSyncEnabled`, so a poll-path lane that
is silent where you expected live-sync coverage has skipped, not passed.

## Failure mode 4 — WorkManager job never appears while the device is ONLINE

**Symptom.** `M7-LANE-FAIL: no WorkManager JobScheduler job ... within 60s ...
regression` — but `diag.log` shows the device `online` (mode 2 ruled out) and
`drive.a.log` shows the setup test passed. So the job genuinely is not in
`dumpsys jobscheduler`.

**Root cause — an async-schedule race with `go_cold`.** The Flutter `workmanager`
plugin's `registerPeriodicTask()` returns as soon as WorkManager ENQUEUES to its
Room DB; the actual `SystemJobScheduler.schedule()` runs asynchronously on
WorkManager's executor AFTER the Dart `await` resolves. The old ordering killed
the app (`go_cold`'s `am kill`) right after the drive — so under this lane's
memory pressure the kill could land BEFORE the executor pushed the job to the OS
JobScheduler. The job is then stranded in the Room DB (enqueued in-app, never in
`dumpsys jobscheduler`), and with the process dead no executor remains to push it,
so the poll never sees it. A longer poll cannot help — the app is already gone.

**Fix — confirm the job while the app is ALIVE, before `go_cold`.** `phase_a` and
`run_negative_phase` now poll `discover_job_ids` BEFORE the `am kill`, while the
app process (which `flutter drive` leaves running) can finish scheduling. Only
then `go_cold` — the job is OS-level by then and survives `am kill` (only
force-stop strips jobs), so the cold force-run still exercises a genuinely cold
worker. A job that never appears WHILE THE APP IS ALIVE is now a real registration
failure. (Phase B is unaffected — its poll follows a guest reboot, where
WorkManager's RescheduleReceiver re-schedules from the Room DB; no `am kill` race.)

`ensure_device_online` (mode 2) runs inside this same poll, so a transport drop
and a slow schedule are handled together.

**THE definitive cause — `flutter drive` force-stops the app (run 29072129907).**
The poll fix above and a `-memory` bump were both partial/wrong. The drive log
actually shows WorkManager scheduling the job SUCCESSFULLY —
`D/WM-SystemJobScheduler: Scheduling work ID … Job ID 0` — after which it vanishes
from `dumpsys jobscheduler`. Root cause: `flutter drive` (with
`--use-application-binary`, i.e. NOT `--use-existing-app`) DEFAULTS to STOPPING
the app when the test finishes, and Android's `AndroidDevice.stopApp()` runs
`adb shell am force-stop` (flutter_tools `drive_service.dart` → `android_device.dart`).
`am force-stop` CANCELS the app's JobScheduler jobs — including the one just
scheduled. `go_cold` deliberately uses `am kill` (NOT force-stop) to preserve the
job, but the drive's own teardown force-stopped it FIRST, so it was gone before
discovery. **This is why the lane was never green in CI.** Fix = pass
`--keep-app-running` to the `flutter drive` in `drive_target` (verified in
`flutter drive --help`: *"By default, flutter drive stops the application after
tests are finished"*). Red herrings ruled out: the `sqlcipher_mlock() -1 errno=12`
flood is benign (`RLIMIT_MEMLOCK`, per-process — unaffected by total RAM, which is
why `-memory` did nothing), and `no devices/emulators found` at diag is just the
emulator-runner tearing down on script-fail (host memory is fine in `free -h`).

**Update (run 29074966971) — `--keep-app-running` was NECESSARY but NOT
sufficient.** With it, the drive log shows NO force-stop and WorkManager still
logs a clean schedule (`Job ID 0`, no "Unable to schedule"), yet the job is STILL
absent from `dumpsys jobscheduler` 60 s later — so something beyond flutter
drive's force-stop removes/hides it. `registerBackgroundCatchup` schedules with
constraints (`NetworkType.connected` + `requiresBatteryNotLow`). The cause is not
yet pinned; rather than guess again, `run-m7-background-catchup.sh` now dumps
on-miss diagnostics (`dump_job_diagnostics`: `pidof` the app, `dumpsys package`
stopped-state, `cmd jobscheduler get-job-state PKG 0`, the full jobscheduler
slice, and the WM scheduling lines) and falls back to force-running the
JobScheduler id WorkManager itself logs (`job_ids_from_drive_log`). The worker
success marker still gates a real pass, so the fallback cannot green a phase
falsely.

**DEFINITIVE ROOT CAUSE (run 29100930170, hard `logcat.a.log` evidence).** Two
things were happening: (1) **namespace-blind discovery** — on API 34 WorkManager
schedules into the `androidx.work.systemjobscheduler` NAMESPACE; the plain
`dumpsys jobscheduler | grep` and `get-job-state … 0` (no `-n`) both miss it, but
`cmd jobscheduler run -f -n androidx.work.systemjobscheduler … 0` finds and runs
it (`Running job [FORCED]`). (2) **the real blocker** — when the cold worker
process started, `WM-ForceStopRunnable: Application was force-stopped,
rescheduling` fired, and `WM-WorkerWrapper: Status … is ENQUEUED; not doing any
work and rescheduling for later execution`. WorkManager will NOT run a **periodic**
task's worker when it's force-run early: `ForceStopRunnable` (the app was killed
by `go_cold`) plus periodic-timing make it reschedule to the next 15-min window
instead of executing. **You cannot force-run a periodic WorkManager task's worker
early — it reschedules, never runs.** That is fundamental WorkManager behavior and
is why this lane never passed CI.

**Fix (redesign): trigger the cold worker with a ONE-OFF task.** The m7 test
targets now ALSO enqueue a one-off WorkManager task (same `taskName` →
`callbackDispatcher` handler; distinct unique name; ~60 s initial delay so it does
not run during the foreground drive; no constraints). Unlike a periodic task, a
one-off is re-enqueued to run ASAP after the `ForceStopRunnable` reschedule, so
the shell's force-run actually boots the cold worker. `run-m7-background-catchup.sh`
force-runs the union of the WM-logged Job IDs (periodic + one-off) with `-n
<namespace>`, and `MARKER_TIMEOUT` was raised to 240 s to cover reschedule +
initial-delay + cold boot. Phase B (reboot re-arm) proves the RebootReceiver
wiring + persistence only — a post-reboot periodic force-run has the same
limitation, and the cold worker RUN is proven by Phase A's one-off.

**Refinement (fast negative-phase drives, run 29112158768).** The pending-wipe /
disable drives complete in ~1 s, so WorkManager's async
`SystemJobScheduler.schedule()` logs the Job ID AFTER the drive detaches — it
never reaches `drive.<tag>.log` (the ~7 s setup drive is slow enough to catch it,
the fast ones are not), so discovery came up empty (`no WorkManager Job ID …
within 60s`). Fix: `job_ids_from_logcat` parses the Job ID from the whole-phase
logcat (`start_logcat` runs BEFORE the drive), filtered to the app's live `pidof`
so other apps' WorkManager scheduling cannot leak a foreign id, unioned with the
drive-log + dumpsys sources.

## Failure mode 5 — iOS "could not resolve the data container" (flutter test uninstalls)

**Symptom** (e2e_ios). The `ios_bg_mirror` scenario PASSES
(`✅ ... mirror writes true`), then a later step fails: `ERROR: could not resolve
the data container for com.oblivioustech.haven ... (is the app still installed
after the mirror scenario?)`.

**Root cause.** `flutter test -d <udid>` builds, installs, runs, and then REMOVES
the app on completion (unlike Android's `flutter drive`, which leaves it). Any
SEPARATE step that reads the app's container/plist afterward (the former
`assert-ios-catchup-mirror.sh`) can never find it. This step was added with M7-E
but, because e2e_ios was red on the Sentinel ever since, it never once passed in
CI — it was broken-by-construction for a `flutter test` lane.

**Fix.** The M7-E mirror is asserted at the OS (NSUserDefaults) layer INSIDE
`ios_bg_mirror_test.dart`: it writes to REAL UserDefaults and, after
`prefs.reload()`, reads the value back from the NSUserDefaults DOMAIN the Swift
side consumes (`UserDefaults.standard.bool(forKey:)`). The external post-test
plist step + its script were removed — the in-app read-back is authoritative, and
no external read is possible once `flutter test` removes the app.

**General rule:** never read a `flutter test` app's on-device state from a
separate CI step. Assert it inside the test (which runs in the app's sandbox), or
use `flutter drive` (Android) which leaves the app installed.

## Failure mode 6 — `Android Gradle Dependencies` is red, so every Android lane is skipped

**Symptom.** In ci.yml (or e2e-nightly.yml,
launch-gate-android-dispatch.yml) the job `Android Gradle Dependencies /
Resolve and verify offline` is red; every Android lane, `Debug Builds` and
the Android launch gate are SKIPPED; `verdict` (All jobs passed) is red and
lists each of them. No test ran anywhere on Android.

**Why it is built this way.** Until 2026-11-26 every Android lane resolved its
own Gradle classpath over the network at "Build E2E test APK", from an
`actions/cache` keyed `gradle-deps-Linux-…` that one job (build-check) saved
AFTER the lanes had started, and that GitHub evicted before nearly every main
run (the repository's caches are far over the 10 GB limit). So ~17 lanes
resolved cold on every run, and any Plugin Portal blip failed whichever lane
drew it: main runs 45142774793 (`e2e_android`) and 45012283370
(`e2e_profile_android`) died in Flutter's own `flutter_tools` build on
`Plugin [id: 'org.gradle.kotlin.kotlin-dsl', version: '6.5.7'] was not
found`, a plugin only the Portal serves (Central and Google's mirror answer
404, so `scripts/ci/maven-central-fallback.init.gradle.kts` cannot help).
Now `android-gradle-deps.yml` resolves the run's whole set ONCE, proves it
complete offline, and hands it to every lane as the `gradle-deps` artifact;
each lane builds with `HAVEN_GRADLE_OFFLINE=1` and cannot meet the network at
its Gradle build. The owner's decision: when the set cannot be had, the run is
RED and a human re-runs it; nothing is skipped into a pass
(`scripts/ci/check_all_jobs_passed.sh` holds every such workflow to a
`verdict` job; a skipped job would otherwise pass a required check).

**What the job does** (`scripts/ci/gradle_deps.sh produce`):

1. Computes the set's key from the Flutter framework revision and every input
   that decides the set (`haven/android/**/*.gradle*`,
   `haven/rust_builder/**/*.gradle*`, `third_party/**/*.gradle*`,
   `gradle.properties`, the wrapper, `pubspec.lock`, the three init scripts,
   `build_apk_with_retry.sh`, `gradle_deps.sh`).
2. Looks for `gradle-deps-src-<key>`, a set a main run already verified (kept
   90 days), and takes it only from ci.yml on push or e2e-nightly.yml on
   schedule, on main, in this repository — never a pull request's, a fork's or
   another workflow's, since every lane builds from these bytes.
3. With a source, verifies it OFFLINE; a source that fails is topped up online
   and the completed set uploaded as a newer source, which wins from then on.
   With none, resolves online: `build_apk_with_retry.sh --resolve-only`, i.e.
   `havenResolveAll` (`scripts/ci/gradle-resolve-all.init.gradle.kts`: every
   resolvable configuration of every project of the composite, Flutter's
   `flutter_tools` build included, non-leniently) plus
   `:app:compileDebugNavigationResources`, the one task that makes AGP fetch
   aapt2, which it does through a detached configuration nothing can
   enumerate. Its retry budget is 900 s and 12 attempts, not a lane's 180 s
   and 4.
4. Verifies the set offline (the same resolution under
   `gradle-offline.init.gradle.kts`), then runs four canaries with the Gradle
   the lanes run: an included build asking a remote repository for a
   coordinate nobody has must answer "No cached version … available for offline
   mode", and a configuration nobody resolves must fail `havenResolveAll` in a
   top build, in a build it includes, and in one it includes through
   `pluginManagement`, as Flutter's `flutter_tools` is.
5. Packs `~/.gradle/caches/modules-2` and the unpacked wrapper distribution
   (~2.4 GB, zstd) with the Flutter version, and uploads `gradle-deps` (7 days).

**Read the red step.**

| The job says | It means | Do |
|---|---|---|
| `could not be resolved within the deps job's 900s retry budget` | the online resolution failed past its budget (the table of failure mode 6c says what Gradle printed) | re-run the failed jobs; if this commit changed a dependency, read the Gradle error first — no re-run fixes a coordinate that does not exist |
| `does NOT resolve offline` | the set resolved online but a configuration or task asked for something it lacks offline | a gap in `havenResolveAll`'s reach: read the named coordinate and teach the resolution what asked for it |
| `the offline canary did not fail as offline` | an included build was not offline under the offline init script: the lanes would not be either | a Gradle change; `gradle-offline.init.gradle.kts` must move with it |
| `the strictness canary … did not name` | `havenResolveAll` stopped failing on a configuration it cannot resolve, or stopped reaching included builds | a Gradle change; fix the init script, never the canary |
| an `upload-artifact` failure on `Upload this run's Gradle dependencies` | the artifact service | re-run |

A failed `Keep the verified set for later runs` does not redden the job: the
run's own set is already uploaded, and the next main run resolves online once.

## Failure mode 6b — an offline build names "a gap in what the deps job resolved"

**Symptom.** An Android lane's build step reds with one annotation:
`Gradle built OFFLINE from this run's dependency set … and the set lacks
<coordinate>`, tried once, no retry, no test ran. Above it, Gradle's own
`No cached version of <coordinate> available for offline mode` (or, for a
plugin marker, only `could not resolve plugin artifact '<marker>'`: offline
Gradle reads markers leniently and says nothing about offline).

**What it means.** The deps job proved its set with `havenResolveAll`, and
this build asked for something that resolution did not reach — a configuration
created only while a task runs, as AGP's aapt2 was until
`--resolve-only` learned it (the spike that built this saw exactly
`No cached version of com.android.tools.build:aapt2:9.3.1-15703166 available
for offline mode` in `:app:compileDebugNavigationResources`). Offline Gradle
has no network to recover, so `build_apk_with_retry.sh` never retries a failure
in Gradle's own resolution wording (`No cached version …`, `Could not resolve
<coordinate>`, `Could not resolve all … for configuration`, a plugin marker's
`could not resolve plugin artifact`, `Error resolving plugin`).

Not every network failure in an offline lane is a gap. The build still
downloads what Gradle does not: cargokit's rustup target installs, cargo's
crates, Flutter's engine artifacts. Their wordings (`Connection reset by
peer`, curl's `[28] Timeout was reached` or `Could not resolve host:`, an HTTP
5xx) are retried as transients by the same ladder as online, and end, if they
persist, with the online verdict of failure mode 6c — not this one.

**Do.** For the gap annotation above, not a re-run: the same set fails the
same way. If this commit changed a
dependency and the key did not move, the key misses an input (add it to
`gradle_deps.sh`'s `KEYED_PATHSPECS`). Otherwise find what asked for the
coordinate (the task in Gradle's `Execution failed for task` line) and make the
deps job resolve it, as `--resolve-only` does for aapt2.

Two neighbours look alike and are not gaps in the set:
`[CXX1300] CMake '3.22.1' was not found in SDK, PATH, or by cmake.dir property`
is an SDK package AGP would have installed online and cannot offline;
`build_apk_with_retry.sh` provisions CMake 3.22.1 and the NDK before every CI
build (failure mode 15b) — if AGP's default CMake moved, move `CMAKE_VERSION`
with it. And a Flutter version other than the set's (a lane that lost its
`flutter-version: ${{ env.HAVEN_FLUTTER_VERSION }}` pin) misses the engine jars
`io.flutter:*`; `check_gradle_build_hardened.sh` G2 keeps the pin.

## Failure mode 6c — an ONLINE Gradle build fails resolving dependencies (transient 403/429)

Only two CI builds still resolve online: the deps job's own resolution (6
above) and `release-build.yml`'s, which builds what it signs from no set (its
`HAVEN_GRADLE_DEPS-EXEMPT` reason: there is no
`verification-metadata.xml`, so nothing would authenticate a set another job
put on disk). What follows is what the online resolution prints when a
repository fails it.

**Symptom.** `BUILD FAILED` during any Gradle build step, BEFORE the emulator
runs:

```
Could not resolve org.jetbrains.kotlin:kotlin-stdlib:2.0.21.
   > Could not GET '.../kotlin-stdlib-2.0.21.pom'. Received status code 403 from server: Forbidden
```

**Root cause.** Transient infrastructure — Maven Central (`repo.maven.apache.org`)
/ `plugins.gradle.org` rate-limit or hiccup on shared GH-runner IPs and return
403/429/5xx during dependency resolution. NOT a code error, NOT reproducible
locally. Before the offline lanes it could hit ANY Gradle lane — only the
unlucky one failed a given run (in run 29054586352, e2e_android + every Android build passed; only e2e_m7 drew
the 403; in run 35622556197 one lane drew HTTP 429 six times over 2m47s while
twelve siblings built the same commit clean). Now it can only hit the deps job
(red per failure mode 6, every lane skipped) or a release build.

**The 404 variant.** `Error resolving plugin
[id: 'dev.flutter.flutter-plugin-loader' …]` / `Could not find
org.jetbrains.kotlin:kotlin-stdlib:2.3.20`, with ONLY `https://plugins.gradle.org/m2/…`
under "Searched in the following locations" (run 44503460373 job 135506633262;
run 44532048143 jobs 135614752253 and 135614753425). Flutter's own Gradle plugin
build (`$FLUTTER_ROOT/packages/flutter_tools/gradle`, our `includeBuild`)
declares no plugin repository and does not inherit ours, so its build classpath
came from the Plugin Portal alone, which 303s every artifact it does not host to
`repo.maven.apache.org`; that path answered 404 for files Central holds. Gradle
caches the miss, so every in-job retry after the first fails in under a second.
The fix: Haven's own repository lists (`haven/android/settings.gradle.kts`,
`haven/android/build.gradle.kts`) ask Google's Maven Central mirror right after
Central, ahead of the Portal, and
`scripts/ci/maven-central-fallback.init.gradle.kts`, which `build_apk_with_retry.sh`
and `build_release.sh` install into `$GRADLE_USER_HOME/init.d` on CI, gives
Flutter's build Central, then the mirror, then the Portal only for the plugins
it alone hosts. Gradle moves to the next repository only on a 404, so the mirror
answers exactly this case.

**The retry.** Every Gradle build a workflow invokes DIRECTLY — the E2E lanes'
and `build-check.yml`'s — goes through `scripts/ci/build_apk_with_retry.sh`; a
bare `flutter build apk` in a workflow is a C3 violation. Those builds are
offline, where no resolution failure is retried (failure mode 6b); what follows
is the deps job's `--resolve-only`, which runs the same engine with a 900 s
budget and 12 attempts of its own (every pause past the ladder is 75 s, so the
budget, not the count, ends a run of quick failures), any build run without
`HAVEN_GRADLE_OFFLINE`, and an offline build's own network failures (rustup,
cargo, Flutter's engine artifacts), which offline Gradle cannot print. (The exception is
`release-build.yml`, which calls `scripts/build_release.sh`, and that script
runs `flutter build` itself; a transient on a tag is a human re-run, not an
in-job recovery. Its only retry is the widened in-Gradle window from
`haven/android/gradle.properties`, which every Gradle build here gets.) The
wrapper makes up to 4 attempts
with a fixed 20/45/75 s ladder (`HAVEN_BUILD_MAX_ATTEMPTS`,
`HAVEN_BUILD_RETRY_BUDGET_SECS`), inside a 180 s wall-clock budget shared by the
WHOLE step — so a seven-APK step cannot spend it seven times over — and it
refuses to start an attempt whose projected cost will not fit. It CLASSIFIES:
only a dependency-resolution signature, or the Gradle wrapper failing to
download the Gradle distribution with a 408, 429 or 5xx, is retried; a
disk/OOM signature is never retried (that would turn a capacity problem into a
green build), and anything unclassified fails immediately with the build's own
exit code. The wrapper case is separate because the wrapper runs before Gradle
and prints Java's wording (`Server returned HTTP response code: 504 for URL:
…/gradle-8.14-all.zip`, CI run 42392657873), which neither Gradle's own retry
nor the resolution signatures can see. It appears only where no set carries
the distribution: the deps job's first resolution of a key, or a release
build. A 404 there
means a misnamed distribution and is not retried, and nor is a checksum
mismatch, since the archive is pinned by `distributionSha256Sum`. The retry is
safe because of the wrapper Flutter supplies (Gradle 2.10's jar): it deletes a
partial download before each attempt and marks a distribution usable only once
it is complete. A Flutter release that ships a different wrapper jar needs
that re-checked.

Note what it cannot decide. `Could not resolve all files for configuration ...`
is what Gradle prints both for a transient and for a dependency version this
commit got wrong, so the retry class covers both. So is `Plugin [id: …] was
not found … (could not resolve plugin artifact '…')`: Gradle checks a plugin
marker through a lenient view and prints that for any failure, a 429 or a
timeout as much as a real absence (run 44811957518, where twelve sibling lanes
resolved the same marker). The verdict annotation is
where that is told honestly, and it has **four wordings** — read which one you
got before re-running:

| The output carried | The annotation says | What to do |
|---|---|---|
| the wrapper's `Server returned HTTP response code: 408/429/5xx` for the distribution archive | the Gradle wrapper could not download the Gradle distribution; INFRASTRUCTURE, not a product failure | re-run |
| `status code 429` | a repository rate-limited this runner; INFRASTRUCTURE, not a product failure | re-run on a different runner |
| `Could not find …` + `Searched in the following locations` | Gradle could not find a coordinate in any repository, and that is also what a wrong version prints | read the Gradle error FIRST — if this commit changed a dependency, no re-run will fix it |
| neither | no HTTP status was reported, so the cause is not knowable from here | usually infrastructure, but check the diff for a dependency change |

The original Gradle output is always printed above the annotation, unaltered;
the online annotation never reprints the coordinate itself (the offline one of
6b does, from Gradle's offline wording alone).

## Failure mode 6d — `Relay Image` is red, or a lane fails at "Load this run's relay image"

**Symptom.** Either the job `Relay Image / Pull once and prove the copy` is
red, every lane that starts a strfry relay is SKIPPED and `verdict` is red; or one
lane is red at its step "Fetch this run's relay image" or "Load this run's
relay image", before its emulator boots. No test ran
in a job that shows this.

**Why it is built this way.** Every Android lane used to pull
`dockurr/strfry@sha256:…` from Docker Hub in its own "Start strfry relay"
step, after its build. One refusal ("authentication required") turned sixteen
lanes red in a single run. Now `relay-image.yml` pulls the image ONCE per run,
before any lane starts, and uploads it as the `relay-image` artifact; each lane
loads that copy, and `start-strfry.sh` then finds its pinned reference local
and pulls nothing. What a lane runs did not change: `start-strfry.sh` skips
its pull only when `docker image inspect <name>@sha256:<digest>` resolves, and
runs that reference, which only the pinned content answers to.

**What the job does** (`tooling/e2e/ci/relay-image.sh save`): pulls the
reference in at most five attempts (waits of 15, 30, 45 and 60 s), saves it
with `docker save`, removes the pulled image, loads the saved copy, requires
the digest reference to resolve again and creates (never starts) a container
from it, since `docker load` exits 0 on a copy with a damaged layer. On the hosted runner's Docker
(29.4.2, containerd image store; canary run 50147224156) a loaded image keeps
the digest as its id but loses its repository name, so the load gives it the
local tag `haven-ci-run` in its own repository, which is what makes
`<name>@sha256:<digest>` resolve. Nothing ever runs that tag.

**Reading a red.**

| The log says | It is | Do |
|---|---|---|
| `Docker Hub did not serve the relay image in 5 attempts` (the Relay Image job) | the registry | "Re-run failed jobs": it re-runs this job and the lanes it skipped |
| `the loaded image is not the pinned content` or `does not answer to its digest reference`, in the Relay Image job | Docker on the runner image no longer names a loaded image the way the load relies on. Not transient | fix `relay-image.sh`; until then no lane starts |
| `docker cannot create a container from the loaded image: the copy is damaged` | a layer of the copy did not survive the save, the upload or the download | in the Relay Image job, re-run it; in one lane, re-run the lane |
| the same two lines in ONE lane | that lane's download is not the copy the job proved | re-run the lane |
| a `download-artifact` failure on "Fetch this run's relay image" | the artifact service, or a lane re-run later than the 7 days the copy is kept | re-run the lane; past 7 days it cannot be re-run alone |
| a lane's relay start prints `Pulling strfry image` | the lane names a digest other than the one the run carried | `check_relay_image_once.sh` R4 should have failed: every `strfry@sha256:` under `.github/workflows` and `tooling/e2e` must be one digest |

**Changing the image.** `docker buildx imagetools inspect dockurr/strfry:<tag>`
prints the digest to pin: its first `Digest:` line, the multi-arch index, not
a platform manifest under `Manifests:`. The digest is written in each lane's
relay start, in `relay-image.yml`, in `tooling/e2e/ci/start-strfry.sh` and in
`tooling/e2e/docker-compose.yml`; change them together
(`check_relay_image_once.sh` R4 fails until they agree). A tag in the
`STRFRY_IMAGE` repository variable is never carried: the job uploads the
reference alone and each lane pulls it, as before this existed.

## Failure mode 7 — cold worker panics "android context was not initialized"

**Symptom** (e2e_m7, Phase A). The worker never logs `[CatchupWorker] bootstrap
ok`; the debug-only diagnostic in `background_catchup_worker.dart` shows
`[CatchupWorker] sweep failed detail: PanicException(android context was not
initialized ...)` on the first attempt, then `Keyring lock poisoned: poisoned
lock: another task failed inside` on every retry.

**Root cause — a REAL production bug, not a CI artifact.** The Android keyring
backend (`android_native_keyring_store::Store::from_ndk_context()`, via
`platform_init_keyring()` in `rust_builder/src/api.rs`) reads the Android context
registered by the native call `io.crates.keyring.Keyring.initializeNdkContext()`.
That call lived ONLY in `MainActivity.onCreate()`. A cold WorkManager wake (the
whole point of M7-E: catch up after the app process was killed or the device
rebooted) has NO MainActivity, so the context is never registered →
`ndk_context::android_context()` panics "android context was not initialized" →
that panic poisons the one-shot `KEYRING_INIT` mutex, so every retry then fails
"Keyring lock poisoned". Background catch-up only ever worked when MainActivity
had already run in that live process — i.e. never from a genuinely cold wake.
The same missing-context gap also broke the M7-E `autoRunOnBoot` foreground
service: `RebootReceiver` relaunches the FGS headlessly (no MainActivity), so its
`onStart` → `initKeyringStore()` (`background_location_task.dart`) would hit the
identical panic after a device reboot.

**Fix — register the context in a custom `Application.onCreate()`.**
`HavenApplication` (manifest `android:name=".HavenApplication"`, replacing the
`${applicationName}` placeholder) calls `Keyring.initializeNdkContext(
applicationContext)` once per process, before any Activity/Service/Worker — so a
headless cold worker has it too. The `MainActivity` call was REMOVED, not
duplicated: `ndk_context::initialize_android_context` asserts `previous.is_none()`
and panics on a second call. Mirrors the WhiteNoise reference app's
`WhitenoiseApplication.onCreate`.

**Lesson.** This is exactly the class of bug the runtime lane exists for: unit
tests + static guards mock the keyring and never boot a real headless isolate, so
they were green while the actual cold worker was broken. A green build ≠ a working
cold worker; only booting one proves it.

## Failure mode 8 — cold worker never boots: `… within 240s` timeout after a single force-run

**Symptom** (e2e_m7, most often Phase C2). A phase fails `worker never logged …
within ${MARKER_TIMEOUT}s`, yet the logcat shows the job WAS force-run and even
reached `WM-SystemJobService onStartJob` — immediately followed by `WM-WorkerWrapper:
… is ENQUEUED; not doing any work and rescheduling for later execution` and then
**no** `[CatchupWorker]` line at all. Another phase using the identical mechanism
passes in the same run. Flaky across runs (A/C1 pass, C2 fails, or the reverse) —
the signature of a race, not a product bug.

**Root cause.** The lane force-ran the WorkManager job **once** per phase after
`go_cold`. That single force-run lands in a FRESH app process, and every fresh
process's WorkManager init runs `ForceStopRunnable` (`am kill` + the per-phase
`install -r` leave a `REASON_USER_REQUESTED` exit that WM reads as "force-stopped").
`ForceStopRunnable` **interrupts** the just-started worker (`onStopJob` →
`WorkerWrapper interrupted` → the `ENQUEUED; … rescheduling` line) and re-enqueues
the CI one-off with its ~60s `initialDelay` reapplied — it does **not** run. The
worker then booted only if that fresh process happened to stay alive ~60s so
WorkManager's in-process `DelayedWorkTracker` fired the delayed one-off. That is a
race against the Android app-freezer / LMK: a process resident ~60s (Phase A/C1
survived 60-73s) wins; one frozen or reaped early (a C2 process froze at +16s)
loses, and the worker never boots inside the window.

**Fix — force-run in a RETRY loop until the worker is observed executing**
(`force_run_until_marker`). Round 1's force-run trips `ForceStopRunnable` (which
fires at most once per process init); the process **freezes but stays resident**,
so a second force-run one short round-gap later (`FORCE_RUN_ROUND_POLL`, kept
**shorter than the ~10s freeze window**) is delivered into that **same** initialized
process — `ForceStopRunnable` does not re-fire, `WorkerWrapper` runs the worker, and
`cmd jobscheduler run -f` bypasses the reapplied delay, so it boots. The loop
**stops re-force-running the instant** WorkManager logs it is executing the worker
(`MARK_WORKER_STARTED = "WM-WorkerWrapper: Starting work for
dev.fluttercommunity.workmanager.BackgroundWorker"`) and then waits uninterrupted
for the marker — so the short gap never restarts Phase A's slow (~10-30s) cold
bootstrap (`run -f` on an already-running job is image-dependent; never assume it
is a no-op). Each round logs the app pid; a timeout with a churning pid points at
the emulator LMK-reaping the mlock-heavy process (an infra limit of proving a cold
WM worker), not a product regression.

**Lesson.** You cannot reliably force-run a WorkManager worker in the FIRST process
after a force-stop — `ForceStopRunnable` eats that run. Re-issue the force-run into
the now-initialized (resident, thawed) process, and gate on the worker *starting*
(not just its final marker) so you know exactly when to stop hammering.

## Failure mode 9 — leave never converges: "converging on Alice's handoff burst" times out

**Symptom.** A leave scenario (admin handoff or non-admin) runs cleanly — the
leave publishes, `[Leave] completed`, the leaver's own circle list empties — but
a remaining peer never drops the leaver. The drain log repeats
`groupUpdates=0` round after round until the 60s convergence budget expires
(when this bit, the line also carried `publishedCommits=0`; today's has no such
field, because Rust makes the commit). No error is raised anywhere.

**Cause.** A bare `SelfRemove` is a PROPOSAL (RFC 9420 §12.1.2). It becomes a
removal only when a remaining member publishes the commit their engine stages
for it. When this bit, the engine handed that commit back to Dart as
`DecryptLocationOutcomeFfi.autoCommits`, and of the two Dart ingest APIs
`decryptLocationCollectingCommits` surfaced it for the caller to publish while
`decryptLocation` rolled it back (`publish_failed`). Ingesting a peer's
`SelfRemove` through the second discarded the eviction on arrival. The proposal
was consumed, nothing was published, and the leaver stayed in the roster
permanently — silently, which is why the only symptom was a timeout far
downstream. The E2E synthetic peer's drain used it, so every leave scenario
deadlocked.

**Fix / check.** Both APIs are retired; no Dart code publishes or confirms a
commit. Every receive path — both production polls and the synthetic peer's
drain (`driven_location.dart`'s `ingestForTest`) — ingests through
`RelayManagerFfi::ingest_driven`. In front of the user (`foreground: true`,
which the synthetic peer always passes) MDK's runtime then makes the eviction
the engine owes, records it, sends it to the circle's relays and applies it only
on an acknowledgement, all in Rust. An ingest away from the front, and a
background wake or burst whose caller was not permitted to send, makes no
commit: it leaves the eviction due rather than discarding it. A wake or burst
that was permitted to send may make it, as the foreground does; a wake never
sends a location.

So when a leave does not converge, first ask whether any remaining member ran a
hold that may send. The lane's peers do on every drain, so there `groupUpdates=0`
to the end is a fault; a backgrounded app that may not send is expected to keep
the leaver until it is next in front or another member's commit arrives.

Two guards keep this from recurring without an emulator lane:
`haven/test/lints/receive_side_auto_commit_test.dart` (fails if the synthetic
peer calls a retired ingest or confirm, or a production receive path collects a
commit itself) and `haven-core/tests/circle_integration_test.rs`
`peer_self_remove_is_made_by_a_driving_plane_and_left_due_by_one_that_makes_none`
(both kinds of plane on the same proposal).

**Expected side effect, not a bug.** Once the contract is honoured, EVERY
remaining member auto-commits the proposal — a real concurrent-commit fork, just
as in production when someone leaves a 3+-person circle. The engine resolves it
(deterministic `CommitOrderingKey` branch selection; the loser rolls back and
adopts the winner), but resolution needs all peers to keep ingesting after the
loser's commit lands. Poll to the convergence predicate itself, re-snapshotting
the shared inbox each round; polling each peer to its own state and then
sampling once can observe a mid-convergence instant and fail spuriously.

**What that predicate must NOT be: "leaver gone from both + equal epochs".** A
fork satisfies both terms. Both branches remove the leaver, and both advance by
exactly one epoch, so the two peers sit on epoch N+1 with identical member
sets and *different group states*. Equal epochs implied one branch only under
the pre-migration single-committer election, where a single SelfRemove commit
ever existed; DM-4b deleted that election and invalidated the reasoning without
touching the code that relied on it.

The discriminating predicate is a **current-epoch cross-decrypt**: have one peer
publish a location minted at its current epoch and require the other to decrypt
*those exact coordinates* in the same round. Two branches derive different epoch
secrets, hence different `marmot/group-event` exporter secrets, so a successful
decrypt means the reader holds the publisher's current-epoch secret — one shared
branch. Match on the coordinates, never on "a decrypt succeeded": the engine's
epoch lookback (5 past epochs) happily decrypts a location minted at a SHARED
PAST epoch on either branch. `_reconcileHandoff` in `e2e_combined.dart`
implements this, and `scripts/ci/check_e2e_handoff_convergence_oracle.sh` pins
it.

## Failure mode 9b — Phase 5 passes, then Phase 6 times out on the non-admin leave

**Symptom.** The handoff phase reports `handoff converged … epoch=5 on both
peers` and Phase 5's epoch-delta assertions pass, but the next phase hangs:
`post-leave drain groupUpdates=0 members=2 stillHasLeaver=true`, repeated until
the 60s budget expires. Every drain re-processes the same event set, and the
leaver's `SelfRemove` shows `0 result(s), 0 auto-commit(s)` while burning real
crypto time each round (the convergence re-tick loop).

**Cause.** Phase 5 let a fork through — see the predicate discussion above. The
leaver then mints its `SelfRemove` on its own orphan branch, which the remaining
peer's engine cannot apply at any epoch, so no eviction commit is ever staged.
The giveaway in logcat is two `published + confirmed receive-side auto-commit`
lines with *different* event ids (one per remaining peer), followed by a
`Wrong Epoch: message.epoch() N != N+1` when each peer meets the other's commit.

CI run 32688074045 is the worked example. The fork was routine and would have
resolved on the next drain, but the only step that performed that drain was a
`try`/`catch`-swallowed "non-gating" location probe; its publish was lost when
the harness relay socket dropped (strfry `[1] Disconnect`, proxy
`c0 c2r: read failed`), the exception was ignored by design, and the fork
survived into Phase 6.

**Fix / check.** Two rules, both now enforced. The convergence gate must include
the cross-decrypt term (guard above). And any step a convergence gate depends on
must be *inside* the poll and feed the predicate — a probe whose failure is
logged and ignored is load-bearing exactly when it silently stops running.
Transport loss is then a retried round with a fresh event id, not a false pass.

## Failure mode 10 — the job dies with "the hosted runner lost communication with the server"

Not a Haven failure, and there is nothing in this tree to fix, with one
exception: `launch-gate-ios`, whose drive blocks the runner host's own 80/443,
is lost this way far more often than any other job, and its block is the likely
reason. For that job read docs/LAUNCH_GATE.md, "When the runner loses the job
inside the egress block": it says when the openings of that block are to be
reverted, so note where in the drive the job went silent before re-running it.

GitHub reports it as a job-level ANNOTATION rather than a step failure; the
job's steps stay `in_progress`/`pending` forever and the whole log blob is
usually absent from the API (`BlobNotFound`), because the agent that would have
uploaded it is what died.

**How to tell it apart from a real red**, in order:

1. `gh api repos/<owner>/<repo>/actions/jobs/<id> --jq '.steps[] | select(.conclusion==null) | .name'`
   — a genuine failure has exactly one non-null `conclusion: failure`; this has a
   step stuck `in_progress` and every later step `pending`.
2. The job outlives its own step `timeout-minutes` without being killed. The step
   deadline is enforced BY the runner agent, so an agent that is gone cannot
   enforce it. In run 32622119290 the `e2e_location_provider_toggle` build step
   started at 06:16:42 under a 30-minute cap and the job was only declared failed
   at 07:00:54 — 44 minutes later. That overshoot is the signature.
3. No artifact was uploaded, including the `if: always()` diagnostics.

A machine GitHub takes away in good order leaves another shape: a `failure` job
whose log holds a runner-written shutdown-signal line, then `The operation was
canceled.`, with every later step `cancelled` or `skipped` (run 32672237999).

A job that never got a machine is a third shape: `cancelled`, no steps and no
runner name, with the annotation "The job was not acquired by Runner of type
hosted even after multiple attempts". Job 162477175302 waited two hours for a
Mac and ended so (run 52517171038). Nothing of it ran: re-run it once the run is
over.

**Do not read it as a lane defect, and do not tune the lane for it.** In run
32622119290 the lane that died builds ONE APK; `e2e_integration`, which builds
SEVEN through the same `build-integration-apks.sh` on the same runner image,
passed in the same run — so the build profile is not the differentiator. Re-run
the lane. If it recurs on the same lane across runs, the resource peak is the
first thing to measure (see failure mode 2's `free -h` / `df -h` diagnostics and
the build-before-boot discipline every Android lane already follows).

**In `Soak Nightly`** a re-run comes AFTER the night's `file-issue` job, so the
lost slot has already been filed as `no-verdict`, and re-running the slot
re-runs `file-issue` too (it depends on the slots). A slot re-run GREEN is no longer
red, so attempt 2 files nothing for it and leaves that `no-verdict` issue
uncommented — stale, for a person to close (failure mode 21); attempt 2 does
re-comment on every key still red that night.

## Failure mode 11 — rc=124 after `All tests passed!`: MainActivity relaunched under the driver

**Symptom** (as seen through `run-single-avd-scenario.sh`; a lane with its own
orchestrator hangs the same way, to its own drive timeout). A target is
killed at its per-target cap (`exceeded 10m and was killed (rc=124)`) although
its drive log contains `All tests passed!`. Read the PIDs, not just the lines:

- the drive log carries **two** `00:00 +0: (setUpAll)` lines from the **same**
  pid, with `Detaching Geolocator from activity` and a
  `FlutterActivityAndFragmentDelegate` line between them (the first engine's
  own delegate line is printed before the drive starts reading the device log);
- the target's logcat has `W System: ClassLoader referenced unknown path:` in
  the app pid, then `WindowManager: finishDrawing of relaunch: … MainActivity`.

Anything the app logs after that `All tests passed!` — in run 34511084722 a
burst of `StateError`s from MapShell's startup reading the test's disposed
`ProviderScope` — is the orphaned second engine outliving its suite; a healthy
drive force-stops the app a fraction of a second after that line. It is a
consequence of the hang, not its cause. Unlike failure mode 1, the second
engine here is not the foreground service's: it is the relaunched activity's
replacement for the first. Its pre-connect form is the `[Sentinel kind:
Collected]` from `GetHealth` that `is_connect_flake` retries; run 29218745757
shows the same relaunch signature, though its surviving logs cannot show the
trigger (and it also carries failure mode 1's `There is still another flutter
engine connected`).

**Root cause.** Android relaunched MainActivity mid-drive. A FRESH install's
`PACKAGE_ADDED` makes OverlayManagerService recompute the new package's overlay
paths (always, for a newly added package) and — because they change on a fresh
install, from none to the framework overlays — call
`scheduleApplicationInfoChanged`, which bumps the asset sequence of the
package's visible activities: a configuration change no `android:configChanges`
can absorb, so the activity is relaunched. `FlutterActivity` destroys its
engine with it, taking the isolate `flutter drive` is attached to; the new
activity boots a second engine that runs the whole suite again from `main()`
(the driver's connect had already turned off pause-on-start for the whole VM).
Its results go nowhere, and the driver's pending `requestData` is never
answered — the host only logs a warning when its timeout passes, so the
harness cap is what ends it.

It is a race against the broadcast queue, which a freshly booted emulator backs
up behind post-boot churn. In run 34511084722 (`app_test`, the second target)
system_server's receivers got the Phase-2 install's `PACKAGE_ADDED` 13.6 s after
the install — 0.5 s after MainActivity was first displayed. In the green run
34488512808 the same broadcast landed 2.8 s after the install, 0.4 s before
`am start`. The commit between those two runs touched neither the app nor the
test.

**Fix.** Every Android lane installs the app through one library,
`tooling/e2e/ci/app-install-lib.sh`: `install_fresh` clears any prior install
first, `install_app` installs over whatever is there, and after any install
that was FRESH — the package absent beforehand — both check it landed and then
block on one round trip that runs four `;`-separated commands on the guest:

```
cmd package wait-for-handler --timeout 120000 ; h=$?
am wait-for-broadcast-barrier --flush-broadcast-loopers ; b=$?
cmd package haven-not-a-command ; c=$?      # control
am         haven-not-a-command ; a=$?       # control
echo "haven-barrier-rc $h $b $c $a"
```

`;` and not `&&`, so a half that fails still reports its own code instead of
vanishing into a short circuit, and the host branches only on that
guest-printed verdict line — never on a number adb reports or a word the
framework prints. PackageManagerService posts the `PACKAGE_ADDED` send to its
own handler and only then answers the installer (`android-14.0.0_r1`,
`InstallPackageHelper.handlePackagePostInstall`), so a bare barrier taken as
`adb install` returns can pass before the broadcast is enqueued. Draining that
handler is what closes the gap: the loopers flag alone covers it only once it
has sent some broadcast before (`BroadcastLoopers` registers loopers lazily),
which on a freshly booted guest it may not have. Both commands are in that
release's source. `flutter drive`'s own reinstall (it always reinstalls) is a
REPLACE, as is any install over an installed package, and the overlay manager
ignores a replace for a package that neither declares nor is targeted by an
overlay. So a replace takes no barrier, and a sound lane never reds on a wait
that could not have mattered. What the barrier cannot reach are the in-process
hops after hand-over (FgThread, the overlay manager's thread, FgThread again) —
a margin of everything before the drive's launch, not a barrier.

**The two controls refuse a guest that answers 0 — and were measured before
they did.** An rc of 0 from a command that does not exist reads exactly like an
rc of 0 from one that ran, so a guest that answered 0 to everything is the
single shape that would make the whole barrier a no-op nobody could see. The
expected answer comes from source — both `cmd package` and `am` fall through to
`BasicShellCommandHandler.handleDefaultCommands`, which prints `Unknown
command: <cmd>` and returns -1, which `cmd.cpp` hands back as exit status 255 —
and was confirmed on the runner before it became a refusal: all twelve Android
lanes of CI run 35664400984 (api-34 `google_apis` x86_64) printed `install
broadcasts flushed (handler/barrier rc 0/0, unknown-command control rc
255/255)`. Until then the control only warned, because a refusal resting on an
unmeasured probe is what cost run 35536892150 thirteen Android lanes. The
success line still records all four codes on every fresh install, so a future
image that answers differently is diagnosable from the log.

**Fail-closed outcomes**, each named rather than driven into the race: a failed
install; a queue that has not drained within `INSTALL_BARRIER_SECS` (120 s, a
library constant no lane can tighten — rc 124); a verdict line that is absent,
truncated or unparseable, i.e. the guest exited 0 without saying what the
barrier's own commands returned; a non-zero `h` or `b`, which is what a guest
predating either command reports; and **rc 125-127, which is this runner
failing to execute the command at all** rather than any device fault — the
chain ends in an `echo`, so no guest-side failure can reach adb's own exit
status. That last one is what `timeout … adb` returned in eight of run
35536892150's thirteen Android lane jobs, with adb off the PATH, and it says
so: *"nothing was asked of `<device>` … That is this runner's tooling."*

Where each lane installs: `run-single-avd-scenario.sh` Phase 2 (and through it
the core, profile, integration and relay-management rows);
Phase 1 of `run-b1-fgs-publish.sh`,
`run-b3-real-gps.sh`, `run-b5-permission-revocation.sh`,
`run-b6-location-provider-toggle.sh`, `run-b8-clock-skew.sh`,
`run-b9-network-reconnect.sh` and `run-kp-rotation.sh`; B5's Phase 6 restore,
which is fresh because ACT 1's drive teardown uninstalled the package; and M7's
Phase A (its C1 and C2 install over Phase A's package — replaces, no barrier).
The runner's connect-flake retry restores the app the same way: a failed
attempt's `flutter drive` teardown stops and uninstalls it
(`drive_service.dart` `stop()`), so the next attempt's own install would be a
fresh, unflushed one, and the Phase-3 grants would be gone with the package.
B1 keeps its own Phase-4 barrier as well: that one runs after launch, for the
drive's force-stop and replace broadcasts that reset LocationManagerService's
registrations, and neither barrier covers the other's broadcast.

Two repo-guards steps keep it that way. `app-install-lib.sh --self-test` runs
98 fixtures (the count is pinned by equality) against a stub device: the wait
of failure mode 11b, the order, the handler drain and the loopers flag, the
bound, the check that a fresh install landed, the verdict line and every way it
can be missing or wrong, the two unknown-command controls including the guest
that answers 0 to everything, each fail-closed path, and the
no-barrier-on-a-replace rule. Its first suite runs the stub `timeout` and
coreutils' real one side by side on the same inputs, because `install_app`
reads 124 (a queue that never drained), the command's own rc, and 125-127 (this
runner) as three different verdicts that a fake could silently flatten into
one. `app-install-lib.sh --check-installs` fails if any lane installs the app
another way, redefines those functions, or talks to adb and launches the app
with `flutter drive`, `flutter test` or `flutter run` without also installing
through them — so a new lane written the ordinary way cannot miss the barrier.

**Not covered.**

- The pin is lexical, and says what it cannot see: an install behind `eval`,
  `bash -c` or a variable, a path, or a function standing in for `adb`; one
  inside `$( … )` in an unquoted heredoc body, or in a heredoc fed to `bash`
  or `adb shell`; a device-side `pm install` quoted into one `adb shell "…"`
  argument; and a few constructs its lexer misreads (listed in the library).
  R3 checks that the install call is present, not that it runs first.
- If `flutter drive`'s reinstall FAILS, flutter_tools falls back to uninstall
  plus a fresh install — unflushed.
- A post-boot change to a framework overlay relaunches every visible activity
  and is not a broadcast at all. Run 34511084722 switched the navigation-mode
  overlay at 18:23:44 and relaunched the launcher, 23 s before its first target
  launched; a faster first target would have been exposed.

## Failure mode 11b — `am start -W` never answers the first launch after an uninstall and a fresh install

**Symptom.** `launch-gate-android` on API 34: `am start -W gave no answer within
60 s; its process: not running`, on the first launch of an app installed moments
after the previous one was uninstalled, with no crash and no ANR. Jobs
160567173976 and 162636170251, on commits that touched nothing of it.

**Root cause.** Android 14 kills the new app for the old one's task. The parts,
all in `android-14.0.0_r1`:

1. `am force-stop` finishes the app's activity, but the activity stays attached
   to its task until the closing transition has played (about 0.4 s).
2. The uninstall's `PACKAGE_REMOVED` removes the package's recent task. When its
   top activity is finishing but was never stopped,
   `ActivityTaskSupervisor.cleanUpRemovedTask` posts the kill of the task's
   processes for `KILL_TASK_PROCESSES_TIMEOUT_MS` (1 s) later instead of killing
   at once.
3. `killTaskProcessesIfPossible` then kills every process of that PACKAGE NAME,
   whatever its install — or none, if one of them has an activity that is not
   stopped or runs a foreground service.

A reinstalled app whose process exists by then but has no activity yet is
killed. An app that dies before it attaches leaves its activity record behind
with no process, and `am start -W` waits on that for ever. The system log says
`Destroy timeout of remove-task, attempt to kill Task{…}`, then either an exit
record `REMOVE TASK` or `start not valid`.

A drill that launched as soon as the install returned had 25 of 237 launches
unanswered (run 52574482752); every one whose log it kept shows that line. The
two jobs kept no system log, so for them it is an inference from their times: a
launch about a second after the uninstall.

Android 15 is not affected: `android-15.0.0_r1` posts the kill only for an
activity that still has a process, and drops it when that process dies, which
the force-stop has already done.

**Fix.** `install_fresh` (`tooling/e2e/ci/app-install-lib.sh`) asks the device,
between its force-stop and its uninstall, to wait until `dumpsys activity
activities` shows no task and no activity of the package. A task leaves with its
last activity, so the uninstall then finds nothing finishing and posts nothing.
With that wait the same drill had 0 of 734 launches unanswered (run 52595299512;
without it 45 of 684, runs 52574482752 and 52591063850), and the wait took 0.5 s
at the median and 0.7 s at most.
It fails closed, before the uninstall, in two ways: `30 s after its force-stop,
… still holds a task of …` (`INSTALL_TASK_SECS`: something keeps the closing
transition from ending), and `its activity dump was not read` (the dump ended
before the line that follows the hierarchy: the activity manager is not
answering). Do not answer either with a sleep or a second launch.

**Not covered.** An app that something other than `install_fresh` uninstalled,
such as `flutter drive`'s teardown before a retry's `install_app`. The kill comes
at most 1 s after that uninstall, and the drive's exit, the install and its
barrier come before the next launch.

## Failure mode 12 — red on `secret-leak guard tripped`, and the artifact has no drive log

**Symptom:** the drive step ends with `LEAK: /tmp/flutter-drive.log [<label>] at
line(s): N` (or the same for `adb-logcat.log`, `flutter-ios-test.log`,
`sim-unified*.log`, a relay/blossom log or `diag.log`) followed by
`ERROR: secret-leak guard tripped`. The failure artifact is missing exactly those
files, and the job log does not carry the drive log either.

**That is the guard working, not a broken upload.** `scan-logs-for-secrets.sh`
(CLAUDE.md Security Rules 6 and 15) returns rc 1 on a leak, and the gate around
it — `scan_logs_or_contain` in `run-single-avd-scenario.sh`,
`scan_log_or_contain` in `run-ios-sim-scenario.sh`, `bgp_scan_or_contain` in
`run-ios-bg-publish.sh`, `logscan_gate_dir` over the whole log directory in the
three directory-scanning runners (`run-integration-tests.sh`,
`run-relay-management.sh`, `run-m7-background-catchup.sh`) and in the scenario runners' EXIT traps — every
one of them a call into `tooling/e2e/ci/logscan-gate.sh` — and the `Scan
captured logs for secrets before upload` step in every workflow — **deletes
every file it scanned before exiting non-zero**. The `if: failure()` upload that
the red run triggers then finds nothing to publish (`if-no-files-found:
ignore`), and every runner echoes a drive log into the job log only *after*
its gate has passed (each runner's `--self-test` pins that order, and
`check_logscan_wired_everywhere.sh` pins the workflows'). Artifacts and job
logs on this repository are public for 14 days; a guard that failed the lane
and then published the line it failed on would not be a guard.

rc 3 is a different verdict: the log was absent or empty (the lane died before
writing it), the files are kept, the step still fails, and the message says
`UNUSABLE`, not `LEAK`. The scanner's header states the taxonomy.

**What to do:** the LEAK line names the file, the pattern label and the line
number — never the content. Reproduce locally against your own emulator or
simulator (the same runner script, the same scenario) and read the flagged line
on your machine; then fix the log site (Rule 15 forbids the value, whatever the
level). Do not re-run: the patterns are deterministic and both retry gates
classify a leak as genuine.

The iOS lanes no longer upload `/tmp/sim.logarchive`. The archive is a
full-device binary capture the scanner cannot read, so the diagnostics step
exports Haven's own lines to `sim-unified.log`, the LAST 64 MiB of the whole
device to `sim-unified-full.log`, deletes the archive, and runs both exports —
with the transcript and the relay logs — through the same delete-on-leak gate
before the upload step can see them. The tail, not the head: `log show` emits
chronologically and the archive opens at BOOT, so a head cap kept the boot
storm and threw the run away — in CI run 35280144455 every lane's capped export
ended 15-20 minutes BEFORE its app launched, because 64 MiB is about two
minutes of a booting simulator. The archive ends at the `log collect`, so its
tail is the scenario; what a lane logs beyond the cap while it runs is still
discarded with the archive.

## Failure mode 13 — the runtime log scanner fails a lane (rc 1, 3 or 4)

**Where it runs.** Every lane in the fleet. Each job that captures a device,
simulator or test log declares `HAVEN_LOGSCAN: "true"` at job level, builds
`haven-logscan`, rotates `/tmp/haven-soak/needles/` before its first capture,
and runs every capture through `tooling/e2e/ci/scan-logs.sh` — the
key-material floor (`scan-logs-for-secrets.sh`, failure mode 12) AND
`haven-logscan scan` — before anything echoes or uploads it: the runner's gate
(`logscan_gate` / `logscan_gate_dir`, from `tooling/e2e/ci/logscan-gate.sh`)
over the logcat, drive and per-target logs it wrote, and the workflow's `Scan
captured logs for secrets before upload` step over the relay, diagnostics,
proxy and unified-log exports, both against the same manifest.
`check_logscan_wired_everywhere.sh` is what keeps every capture on that path;
`check_wire_oracle_lane_reachable.sh` link 5 is what keeps the flag on. What
the manifest holds depends on the lane's profile (`HAVEN_LOGSCAN_PROFILE` on
the iOS lanes, the runner's own choice elsewhere):

* **`proxy`** — the `core-poll`, `core-live`, `ios-core-poll` and `ios-core-live`
  rows, the recording lanes:
  sealed from the declaration sidecars the recording proxy wrote
  (`*.needles.decl`), with the host needles added. A sidecar the drive never
  wrote is rc 3 before the seal (`no needle declaration sidecar`: the drive
  never reached the proxy's declaration channel — the proxy not running, not
  the recording one, or started before the needle directory was rotated), and
  `check-proxy-sidecar-summary.sh` must have read a healthy recorder summary
  first. On the iOS lanes the retry command rotates the directory per attempt
  (`rotate-needle-dir.sh`), so a stalled attempt's sidecar never reaches the
  next attempt's seal.
* **`host`** — every proxy-less device lane (the other fourteen
  Android rows, and every other iOS lane): nothing was
  declared over a channel, so the seal declares what the host knows —
  `tooling/e2e/ci/host-needles.sh`: the four fixed harness seeds derived to
  pubkeys (`--host-seed`; the seed itself is never printed and never written
  to the manifest), the three role coordinates, the canary coordinate and the
  two canary name stems, plus the lane's own injected point where it has one
  (`--host-decl coordinate=…`, the B1/B3/B4/B5/B6 constants). Sealed
  `--declared-plants none`: no channel could hand the app a token to print, so
  no Dart plant is reconciled, while the `rust`/`kotlin`/`swift` shape plants
  still are. A multi-target lane seals its one manifest before the first
  target (with its `--floor drive=…`) and every later gate reuses it (the
  seal writes `create_new`; under `proxy`, reuse would be right only for a drive
  that declares nothing new). The
  directory gate types each `*.log` by name — `*logcat*`, `*drive*`, the
  exact relay-producer names listed in `logscan-gate.sh`
  (`LOGSCAN_RELAY_LOG_NAMES`: `strfry*.log`, `relay.log`,
  `relay-profile-*.log`, `haven-local-relay*.log`, the relay-management
  lane's `haven-fault-relay-*.log`, B5's `relay-poll.b5.log`
  and promoted relay exports, B9's `relay-backlog-event.b9.log`) as `relay` —
  and then by CONTENT: a file whose own lines are `adb logcat -v threadtime`
  entries is a `logcat` sink whatever it is called
  (`logscan_is_logcat_format`; a majority of the first twenty non-blank lines,
  at least five of them, must carry the threadtime header). That rule exists
  because B1's `post-pause.window.log` — the capture sliced out between the
  handoff and the hold — was typed `diag`, which runs the structural rules over
  the PLATFORM's lines as if Haven had written them: 342 hits in CI run
  35280144455, every one of them vendor furniture, while the full capture it
  was cut from scanned clean. Anything left — an unknown `relay-` prefix and
  the blossom log included — is `diag`, and a directory with no `*.log` at all
  is rc 3: a run that recorded nothing cannot be proven clean. Line floors are
  per sink CLASS and summed over its files, so a slice rides on the full
  capture beside it; a slice with no full capture in the same directory is rc 4.

  Two captures are REDUCED before they become files, because their raw form is
  legitimately full of what Rule 15 forbids uploading and no sink class could
  forgive it. A platform `dumpsys package <pkg>` dump is piped through
  `logscan_permission_extract`, which keeps the `android.permission.…` lines
  the lane actually greps and drops the install paths, signing digests and
  dexopt state (B3/B5/B6 were uploading the dump whole, and S4 read its
  install-path furniture as a blob twice per dump in run 35280144455). The
  Android profile lane's `docker logs blossom` is piped through
  `logscan_http_log_summary`, which emits only counts: a Blossom access log is
  the SERVER's view of its client — blob digests, the uploading pubkey, the
  base64 kind-24242 auth header — and unlike strfry it has no rules-off class
  to be forgiven by. Both reductions are still scanned as `diag`. If a
  permission assertion fails, read the extract, not a dump that no longer
  exists; if the blossom summary says `lines: 0`, the server saw no request at
  all.

  One NEEDLE exemption applies to the three iOS lanes that INJECT a fix (b4,
  the auth-tier lane, the background-publish lane): on an `ios` capture the
  `coordinate` class is not searched on records whose process is `locationd`
  AND whose emitter is `com.apple.locationd.Position` (`policy.toml`'s
  `emitter_scoped_out`). `simctl location set` hands the location daemon the
  very number the lane then declares, so that program's own records are the
  SOURCE of the value rather than a place it leaked to — CI run 35311161479's
  `e2e-ios-real-gps` was rc 1 on nothing else. Everything around it is
  unchanged: every other class is still searched on those records, the same
  coordinate under any other program (Haven's own, `apsd`,
  `CoreSimulatorBridge`, or that same subsystem inside Haven's own process) is
  still a leak, the structural rules never read that emitter's lines anyway,
  and no other sink is affected. A coordinate hit on an iOS capture is still a
  real one.
* **`rules-only`** — `rust-check.yml`'s six tee'd `cargo test` transcripts
  and `coverage.yml`'s tee'd `cargo llvm-cov` transcript and two tee'd
  `flutter test` transcripts: no manifest,
  because a unit-test run mints nothing declarable. The structural rules and
  the line floors run (`--exempt-endpoint 127.0.0.1`, for the `#[ignore]`
  reason that names a loopback Blossom URL) and the summary says `rules-only`
  — it certifies that the rules ran, not that any declared value is absent. A
  hit there is furniture the crate's fixtures must learn (`furniture.*.log`),
  or a stray `println!`/`debugPrint` of an identifier under test; it is never
  fixed by loosening the lane. One shape a test print adds on its own: the
  `--exempt-endpoint 127.0.0.1` exempts the BARE IPv4 literal from S12 and
  nothing else, so a loopback URL such as `ws://127.0.0.1:<port>` printed by
  a test (a relay stub announcing itself, an assertion message naming the
  endpoint) is an S7 hit that reds the job and deletes the transcript. The
  fix is the print — a `logAliasHandle(LogAliasClass.relay, …)` or no URL at
  all — never a second exemption. One shape the TOOLCHAIN adds on its own is
  narrowly exempt: on a `rust-test` sink, **S2 and S6 only** are skipped on a
  `Compiling|Checking|Downloaded <crate> v<triple>[-rc.<n>] [(<source>)]` line
  (`policy.toml`'s `cargo_status = "exempt"`), because a cold coloured run
  prints the public pinned git revision of every git dependency and the name of
  every crate before a test starts. Everything else about that line is still
  scanned — S1, S5, S7, S12 and the rest all fire on it, and the needle search
  reads every byte — and cargo's other status lines (`Finished`, `Running`,
  `Doc-tests`, `Updating`, `Downloading`) are not exempt at all. So a hit on a
  cargo-shaped line is a real print, not furniture; the one thing the exemption
  hides is a 32–63-hex run or a geohash-shaped token in the crate-name or
  source slot of that exact shape, which is the residual `tooling/logscan/README.md`
  declares. Containment is detection only: the transcript already streamed into
  the job log. `--rules-only` is forbidden outside those two workflows.

The wrapper folds the two verdicts as `1 > 2 > 3 > 4 > 0`; its last line names
both scanners' codes, the sink count and the manifest's basename (or
`rules-only`, or `no manifest resolved from the needle directory`). Workflows
hand the wrapper the needle DIRECTORY (`--manifest-dir`), never a glob: it
resolves the one `*.needles.json` itself, after the key-material floor has run.
An empty directory is rc 4 and means the lane died before it sealed a manifest;
a directory that does not exist is rc 4 and means the path is wrong; two
manifests is rc 2 — the directory was not rotated, and the wrapper will not
choose between this run's needles and a stale run's. The failing line above it
is one of three shapes:

**rc 1 — `LEAK: <sink>:<line> [<class>/<encoding>|<rule>] tag=<tag> ×<n>`,
then `secret-leak guard tripped … removed the scanned logs`.** A declared
identifier (a pubkey, group id, event id, name, coordinate or relay URL the run
minted or the host declared — in any of the encodings the manifest expands it
into) or a structural shape (a bare 64-hex run, a bech32 string, a coordinate
pair, a URL, an IP, a 32-element array…) is in a captured log. **Evidence is
withheld by design**: the wrapper deleted every sink it scanned before
returning, so the failure artifact carries none of them and the job log names
only the sink, the line number, the class and the encoding — never the value.
Reproduce locally against your own emulator or simulator (the same runner
script and scenario; on a proxy lane the proxy started after the needle
directory was rotated, on a host lane nothing more than the checked-in
constants) and run `haven-logscan scan … --disclose-values` there to read the
matched text; that flag is banned from every workflow and runner by
`check_wire_proxy_test_only.sh`, and must stay so. Then fix the log site
(CLAUDE.md, Log anonymity: the value is the leak, whatever the level; use a
`log_alias` handle, a bucket or a relative offset). Do not re-run: the needle
set is re-declared on every run and the match is deterministic.

**rc 3 — `positive control missed …`, `absent`, `empty`, `unparseable`, a
segment-count or ledger mismatch.** UNUSABLE: fix the capture, not the app. On
a proxy lane every run plants a per-run token at the start and the end of the
drive (`logscan-plant-dart-open-…` / `…-close-…`, declared over the proxy) and
the app's own start-up plants (`logscan-plant-rust-open-…`, `…-kotlin-open-…`,
`…-swift-open-…`), and the scanner requires each in the sink class it must
reach; on a host lane only the shape plants are required, and only in the
classes the policy names (`declared_plants_expected` in
`tooling/logscan/policy.toml`). An `ios` sink's plants prove less than
Android's: the Swift plant is a fixed literal and `log collect` spans the
whole simulator boot, so a found plant says the backend reached this capture
at some point in this boot — not that THIS run's process did, which is what
Android's per-run token says. Both iOS plants were silently unreachable until
CI run 35280144455, and each for its own reason, so if one goes missing check
these first. The Swift plant sits inside `#if DEBUG`, which is a Swift
compilation condition rather than the `DEBUG=1` preprocessor macro the project
sets for C/ObjC: it is true only while the Runner target's
`SWIFT_ACTIVE_COMPILATION_CONDITIONS` names DEBUG, and while that setting was
absent the plant — and every other `#if DEBUG` in the target, the two wake
handlers' diagnostics included — compiled to nothing. It is also an `os_log`
under the `haven_ios` subsystem rather than an `NSLog`, for two reasons: an
`NSLog` record's emitter is Foundation's, so the scanner could not own the line
it proves reached the capture, and `os_log` with no `type:` is
OS_LOG_TYPE_DEFAULT, which logd persists. The Rust plant is a
`log::debug!`, which the `oslog` crate maps to OS_LOG_TYPE_INFO, which logd
keeps in a wrapping MEMORY buffer and never persists: in that run it survived
`log collect` in the two lanes whose app lived 15 s and 24 s and was gone from
the two that ran for minutes, while the same launch's `warn!`/`info!` lines
survived in all four. `boot-ios-sim.sh` now marks the `frb_user` subsystem
persistent right after boot; if that `log config` call warns, expect the Rust
plant to be duration-dependent again. A missing plant means the sink was not read end
to end — the capture died, rotated, or was never flushed, or the file scanned
is not the file the run wrote — so the "no leak" it would otherwise report is
a statement about nothing. Check the logcat capture (`adb logcat -c` and the
background `adb logcat` in the runner), the final-attempt slice, and whether
the drive reached its `close` plant; a run that failed before the end of the
drive fails here too, and that is the intended second signal, not noise. On an
`ios` sink (`sim-unified.log`, `sim-unified-full.log`) every line is parsed as
`log show` output into process, pid, emitting library, `[subsystem:category]`
and body, in the rendering the lanes capture
(`<date> <time+tz>  <host> <process>[<pid>]: (<library>) [<sub>:<cat>] <msg>`)
or in the `<<Type>>:` and columnar variants. Ownership is the record's EMITTER
— its subsystem, else its library, else its process — because inside the app's
own process every Apple framework logs as `Runner` too, so a process test would
put libxpc's, UIKitCore's and CoreLocation's output under Haven's structural
rules. Haven's emitters are `frb_user` (the Rust core's oslog subsystem),
`haven_ios` (the subsystem every Haven Swift log call names — `NSLog` would
carry Foundation's emitter instead, and `Foundation` is the library on tens of
thousands of vendor lines per capture), `rust_lib_haven` and `Runner` (Haven's
images), and `Flutter` (the engine's image, which carries Dart's own
`flutter: <msg>` output; the loopback VM-service URL on it is forgiven by the
endpoint exemption the lane already claims for its own relay). A line that does not parse is un-owned (needles still searched, rules
skipped), and a capture in which **every** line is unparseable is rc 3 — the
file is not a `log show` export (a truncated or binary capture, a `--style`
change in the diagnostics step), not a clean device. A LEAK line from this sink
carries `tag=<process>/<subsystem-or-library>` owned or not, so a hit in the
device-wide export names the program to go and read; that export also holds
HOST processes (`CoreSimulatorBridge` alone is a quarter of a boot window), so
the emitter is not necessarily inside the simulator.

**rc 4 — a floor unmet: `declaration floor`, `line floor`, `no manifest`.**
META-FLOOR: fix the scenario. The seal requires the lane to have declared at
least what its shape implies — on the Android core-flow lane `--expect
pubkey=3 --expect coordinate=4 --expect circle_name=1 --expect petname=1
--expect nostr_group_id=1 --expect mls_group_id=1 --expect event_id=3` (three
roles, the three role fakes plus the canary coordinate, one circle name, one
petname, at least one circle, three deterministic event carriers); on a host
lane the library's own floors over the host needles — and the scan requires
each sink to be at least its line floor. A floor is the anti-vacuity check: it
turns "the scan read an empty or truncated file and found nothing" into rc 4
instead of a green, so it is calibrated to the smallest COMPLETE capture of its
class and never to what would make a lane pass. `tooling/logscan/policy.toml`'s
per-class `min_lines` are the class defaults — 2000 for a logcat or a
unified-log export, 100 for a drive transcript, 20 for a test transcript, 5 for
a proxy log, 1 for a relay log (the hermetic host relay prints one listen line
for a whole run) and 1 for a diag. A lane whose captures are legitimately
smaller passes its own `--floor <class>=<n>` at its seal rather than lowering a
default, with its basis and the runs it came from stated beside it: integration
and relay-management take `drive=18` (each target is gated as
`--sink drive=<final>,<full>` and a floor sums its class's files, so it is twice
the 9 lines the host prints per slice), `logcat=300` (logcat is captured per
target, not per scenario) and `relay=7`; background-catchup and FGS-publish take
`drive=9 relay=7` (both keep the app running, so both carry the ninth line),
KeyPackage-rotation, real-GPS, provider-toggle, clock-skew and network-reconnect
`drive=8 relay=7`, and permission-revocation `drive=7 relay=7`
— that lane alone drops the verdict line from its count, because ACT 1's green
shape is the app dying under the driver, which ends the transcript in a
`DriverError` instead.

For a **`drive` sink the line count is not what proves a test ran** — a
transcript's length is the tool's own output plus whatever logcat furniture the
device happened to forward, so the floor that clears the shortest COMPLETE one
also clears a transcript in which nothing ran, which is how a complete 19-line
capture went rc 4 under a floor of 20 in CI run 35464818348. The proof is a line
the test reporter itself wrote, which the scanner demands of every `drive`
capture through `policy.toml`'s `proof_of_run`; its absence is rc 4 saying "no
test ever started", and no `--floor` can remove it. Which line that is depends on
the reporter `flutter` picked, so the pattern is an alternation: the compact
reporter's progress line (`HH:MM +N: <name>`, forwarded by logcat as
`I/flutter ( pid): 00:00 +0: …`), and the **github** reporter's per-test
`✅ <path>: <name>` / `::group::✅ …`, which `test_core` selects whenever
`GITHUB_ACTIONS == 'true'` — i.e. every hosted `flutter test`, whose transcript
has no progress line at all, which is what made CI run 35478132251's Flutter
coverage job rc 4 over 4 673 passing tests. An ANDROID drive floor is
therefore calibrated to the lines `flutter drive` prints on the HOST alone — the
`Installing …` line (there is no already-installed shortcut in
`AndroidDevice.startApp`), the six `VMServiceFlutterDriver:` connect lines, the
verdict and `Leaving the application running.` where the lane keeps
the app alive — and never re-measured from a transcript that also carries
forwarded device chatter. That skeleton is 8, or 9 with `--keep-app-running`,
in EVERY drive transcript of four green runs (35311161479, 35376588206,
35397118356, 35524002720) while the transcripts themselves swing by half their
length, so every Android lane's floor is now derived from it and each runner's
`--self-test` reds if its floor exceeds its own skeleton fixture.

Four of the six connect lines are unconditional — `Connecting to Flutter
application at …`, `Isolate found with number: …`, `Isolate <n> is runnable.`
and `Connected to Flutter application.` — and two are not: `Isolate is paused at
start.` and `Attempting to resume isolate` sit inside
`if (isolate.pauseEvent.kind == kPauseStart)` in `flutter_driver`'s
`vmservice_driver.dart`, whose sibling branches print `Isolate is paused
mid-flight.` or `Isolate is not paused. Assuming application is ready.` and
whose own comment names the race — another tool, "usually a debugger", having
resumed the isolate first. Counting them is still honest here, and that is the
whole reason the floor stays a lower bound: `flutter drive` defaults
`--start-paused` to `true` (`drive.dart`'s `startPausedDefault`), and in drive
mode flutter_tools launches the app, starts DDS and hands the VM to the driver
script without resuming anything, so a freshly launched app IS at `kPauseStart`
and the other branches are reachable only when something outside the lane
resumed it. Nothing in these lanes does, which is why both lines are in every
measured transcript — three of three drives in the background-catchup lane of
run 35524002720, to name the capture that is cheapest to re-read. If a lane ever
attaches a debugger, its floor drops by two before that lane lands, not after.

That proof has a second half, `proof_of_run_excludes`, because both reporters
render the SUITE they are LOADING through the very shape above and a load is not
a run. The expanded reporter opens every iOS transcript with
`00:00 +0: loading <path>` — **before** the Xcode build, not after it — and the
github reporter renders a suite that failed to load as
`::group::❌ loading <path> (failed)`; a third exclusion covers
`HH:MM +N: Some tests failed.`, which `_onDone` writes as a progress line for a
run whose suite never loaded. Each is anchored on the reporter's prefix to its
left and the suite path's `.dart` to its right, so a test whose NAME says
"loading" is still proof. Until they existed an iOS capture of a build that
never launched read as a run, which is why the iOS floors were measurements.

An iOS capture carries no forwarded device chatter, so its host skeleton is the
four lines a `flutter test -d <udid>` transcript always has: the reporter's
`HH:MM +N: loading <path>` and its first test-start line, and flutter_tools'
`Running Xcode build...` / `Xcode build done.` pair, which an incremental build
prints exactly as a cold one does. Every iOS lane's floor is now that **4**, and
`run-ios-sim-scenario.sh` refuses a `HAVEN_LOGSCAN_DRIVE_FLOOR` outside `1..4`
at SCRIPT START — before the arguments are read, before the build, before
anything can have been captured — so no iOS lane can be re-pinned from a
transcript's length, and every iOS lane is covered because every one of them
(b4, b7, the profile lane's iOS job, background-publish) reaches the gate
through this script. The refusal deliberately does NOT live on the gate path:
one that did meant a mis-set floor skipped the key-material floor and the
scanner both, leaving the transcript uncontained while the `if: failure()`
upload still ran. What
the old numbers caught and 4 does not — a drive that built and never launched —
is the fixed `proof_of_run`'s job, at any floor.

The core-flow iOS lane keeps the default of 100 and clears it a different way:
it drives TWO scenarios through the one fixed transcript path, which the runner
truncates per invocation, so each invocation preserves its own as
`/tmp/flutter-ios-test.<scenario>.log` and both the second gate and the
workflow's scan step weigh them together — without that, the
mirror check's ~14 lines would be rc 4 on every green run. The four
single-scenario iOS lanes all take `drive=4`, the host skeleton above — iOS
real-GPS, the profile lane's iOS job, iOS auth-tier (per tier) and iOS
background-publish, whose belt sums two copies of the one transcript and passes
the same number, a floor being a minimum. They replace 22, 24, 27 and 56, each
of which was half a transcript measured in CI run 35280144455 (45, 49, 54 and
112 lines) and each of which would redden a lane that printed less than it did
that day. Every strfry lane takes `relay=7`
for the same reason: strfry's `docker logs` dump opens with a fixed 9-line
startup block and grows only with traffic (9-49 lines across the fleet's green
runs, exactly 9 where the relay serves nothing it logs), while the same command
against a container the runner has already torn down prints ONE line of error
text, and with the structural rules off for this class the floor is the only
thing that tells a dead capture from a live one. Below
either kind of floor, the scan proved too little to be called clean. `no manifest` on a device lane means the
seal never ran or refused — read its error above; on a rules-only lane it is
the summary line, not a failure.

rc 2 (`GUARD BROKEN`) is the instrument, not the run: the scanner binary
absent or not executable (`Build the runtime log scanner` failed, or
`HAVEN_LOGSCAN_BIN` points elsewhere), a usage error in the wrapper call, an
iOS lane whose `HAVEN_LOGSCAN_PROFILE` is neither `proxy` nor `host` (refused
before the build), a mis-shaped manifest, an expired or dangling allowlist
entry (`check_logscan_policy.sh` catches the allowlist's shape on every push,
without the crate). It is never a skip: an absent scanner reds the lane, and
the key-material floor has already run and contained by the time it is
reported.

The declaration sidecars, the sealed manifest and the wire-canary manifest hold
the run's identifiers verbatim. They are never uploaded, never read into a job
log (`check_wire_proxy_test_only.sh` bans every read of them from a workflow or
runner), and are removed by every lane's final `Discard needle manifests` step
on every outcome, after its last upload (`check_logscan_wired_everywhere.sh`
requires the step, and the pre-capture rotation, of every recording or sealing
lane). The scanner's findings reports (`/tmp/logscan-report*.ndjson`,
`/tmp/<lane>-logscan/*.ndjson`, `/tmp/ios-logscan/*.ndjson` — sink:line and
class only) are not uploaded either — the same guard bans every `.ndjson` from
an upload path — so the LEAK lines in the scanning steps' logs are the record.

## Failure mode 14 — `soak-core-pr` is red

The soak lane (`soak-core.yml`, driven by `tooling/e2e/ci/run-soak-core.sh`) is
not an app lane: there is no emulator, no simulator and no APK. It builds a
whole Haven world in ONE process — several devices with real MLS stores and
real live-sync engines, against hermetic relays it breaks on a seeded schedule
— and grades `haven-core`. So the "diagnose first" rule above does not apply
here in its usual form: there is no unhealthy emulator to rule out. What there
is instead is an rc that already says which half is at fault.

**Read the exit code first. It is the diagnosis.**

| rc | It means | Where to look |
|---|---|---|
| 1 | a declared invariant broke, OR a capture carried a declared identifier | `VIOLATION.marker` vs `LEAK.marker` in the uploaded tree. A violation keeps its first-violation snapshot; a LEAK deleted the tree on purpose and left one line saying so, with the class/encoding/`sink:line` in the job log and no value anywhere |
| 2 | **the rig is broken, not the subject** | the rig leaked an `Arc` and the session stayed live; `allow_ws_loopback_for_test` was called twice; S13's key set-difference was not exactly one, i.e. the upstream schema moved under the pinned engine. Do not open a product issue for an rc 2 |
| 3 | the run proves nothing | a scheduled fault never fired, an expectation floor was unmet, a shape plant was missed. The world, not the subject |
| 4 | the run proves too little | a manifest with no searchable term, or a declaration floor unmet. Also the rig, not the subject |

Then the **banner**, which is the first file in the uploaded tree and is
written BEFORE the run starts precisely so an rc-3 run still has its seed on
record. It carries the profile, the seed, the short commit, the rustc version
and the 8-hex schedule tag — enough to reproduce:

```
scripts/run_soak_local.sh core --profile pr --seed <seed> --count 3
```

3/3 is a defect. 1/3 is a race in the rig, which is itself a bug to fix in the
rig — never a retry and never a loosened bound.

Two failures that look like the product and are not:

* **An anonymous 124 with no rc line.** The inner deadline
  (`run-with-deadline.sh 6m`) fired. The rig carries exactly one inner bound by
  design (docs/SOAK_LANE.md explains the arithmetic), so this says only THAT it
  hung; the timeline in the uploaded tree is what says where.
* **`if-no-files-found: error` on the upload step.** The evidence tree was
  empty, which after a LEAK it is not (containment leaves one file). An empty
  tree means the rig never reached the point of writing its banner — look at
  the redirected stdout capture, which is in that same tree and is scanned like
  every other file.

Everything else — what green does and does not prove, which of PLAN §2.1's
S1–S9 this actually grades, and which scenarios have lane execution, and where — is
in `docs/SOAK_LANE.md`, and is worth reading before concluding that a green
soak lane covers a behaviour.

## Failure mode 15 — "Android SDK provisioning failed" (infrastructure; no test ran)

**Symptom.** An Android lane reds on the step **Provision the Android SDK**,
with one annotation:

```
Android SDK provisioning failed for package system-images;android-34;google_apis;x86_64
after 3 attempt(s) or a spent 360s budget. This is INFRASTRUCTURE, not a product
failure: sdkmanager could not install a package the emulator needs, and no test
ran in this job.
```

**What it means.** Exactly what it says. The step runs before the lane's first
use of `reactivecircus/android-emulator-runner` and installs the four packages
that action needs — `platform-tools`, `platforms;android-<api>`, `emulator` and
the system image — retrying each and **verifying it on disk** rather than
trusting sdkmanager's exit code. A red here is a download that did not land, or
a package that landed unusable. Nothing was built, nothing was driven, no
assertion was evaluated: it is never a product regression, and the artifacts
hold no drive log because there was no drive.

The step's own exit code separates the two ways it can end:

| rc | It means |
|---|---|
| 2 | the step is broken, not the lane: bad arguments, or no `sdkmanager` under `$ANDROID_HOME/cmdline-tools/latest/bin` **and none on `PATH`**. Look at the runner image, not the network |
| 3 | provisioning failed — infrastructure. The `::error::` names the package |

**Why the step exists.** Without it the action installs the packages itself,
with bare `sdkmanager --install` calls it tries exactly once. In CI run
35524002720 (`e2e-relay-customization`, now the `relay-management` row) the emulator's download failed
(`Warning: Failed to download package!`), `sdkmanager` exited non-zero and the
action stopped at the install — no AVD was created and nothing was booted. The
LAST thing the job printed, though, was the action's unconditional teardown:

```
error: could not connect to TCP port 5554: Connection refused
```

— a message about the emulator, from a job whose real fault was a transient
download, which is why triage goes to the wrong place. CI run 35280144455
(network-reconnect) had the other shape of the same class: a corrupt emulator
zip, where the package directory is complete and the binary does not run. The
retry answers the first; grading each attempt by what is on disk (never by
`sdkmanager`'s exit code, in either direction) answers the second.

**Read the reason before blaming the mirror.** Every rejected attempt prints why
under its `did NOT verify` line: no directory, no sdkmanager manifest, no
launcher, or the emulator probe's exit code and last lines. The probe is
`emulator -no-window -version`, because `-no-window` is what selects the
headless qemu binary the lanes boot; the windowed one links desktop libraries a
runner does not have. CI run 35536892150 is the case where the fault was the
verifier: the probe then omitted `-no-window`, the launcher printed its version
and exited 255, and a sound emulator was rejected and deleted in all thirteen
lanes with `sdkmanager rc 0` on every attempt. The same package failing in every
lane at once, with rc 0, is that signature — a mirror outage is not that tidy.

**If it recurs.** Three attempts per package (10 s then 30 s apart), each capped
at 180 s, under a 360 s whole-step budget — so a red means three failures or a
genuine stall, not one unlucky request. Re-running the job is reasonable exactly
once; a second red in a row is an SDK-mirror outage, not a flake. One package is
deliberately still un-hardened: the action's own `build-tools;<latest>`, whose
version it resolves at run time and which ships on the runner image. A "Failed
to download package!" naming `build-tools` therefore still fails the old way —
inside the action, with the emulator's adb-port message.

**What keeps it wired.** `scripts/ci/check_android_sdk_provisioned.sh` fails the
repo-guards job if any job that uses the emulator action lacks the step, places
it after the action's first use, gates it on an `if:`, or passes api/target/arch
that differ from what that job's action steps declare. It also fails any
emulator step whose `emulator-options` lacks `-no-window` (or is absent): the
step verifies the headless emulator binary, so that is the one a lane must boot.

## Failure mode 15b — "the Android NDK (or CMake) … could not be installed and verified" (infrastructure; no test ran)

**Symptom.** Any Android build step — an E2E lane's APK build or `build-check.yml`
— reds before Gradle starts, with one annotation naming the NDK version, saying
INFRASTRUCTURE and that no test ran. Each rejected attempt above it says why
(`no source.properties`, `names another revision`, or `its clang is missing or
does not run`, `no package.xml`) followed by sdkmanager's last lines.

**What it means.** The `ubuntu-26.04` runner image ships NDK 30 alone, and the
build needs the version Flutter's Gradle plugin asks for (`flutter.ndkVersion`,
28.2.13676358 on Flutter 3.47.9), so on CI `scripts/ci/build_apk_with_retry.sh`
installs that version first and grades every attempt on disk. Before it did,
Flutter's plugin made that install itself with one unretried `sdkmanager` call,
and in CI run 41546262596 (`e2e-relay-customization`, now the `relay-management` row) a truncated download ended
the build as `Error reading Zip content from a SeekableByteChannel` with nothing
compiled. A red here is therefore a download that did not land after the
retries the build budget allowed (they share its 180 s with the Gradle retries).
Re-running is reasonable once; the same red in every Android job at once is an
SDK-mirror outage.

CMake 3.22.1 is provisioned the same way, after the NDK and under the same
budget, with its own annotation ("the Android CMake 3.22.1 …"; a rejected
attempt says `its cmake is missing or does not run`). AGP used to install it
itself for the empty CMake project Flutter's `forceNdkDownload` points it at —
and an OFFLINE AGP cannot: `[CXX1300] CMake '3.22.1' was not found in SDK,
PATH, or by cmake.dir property`. `scripts/build_release.sh` provisions both
through `build_apk_with_retry.sh --provision-only` when it builds offline (the
Android launch gate's build mode). Each `sdkmanager` call that script makes
runs with `ANDROID_USER_HOME=$HOME/.android`: on a runner that sets
`XDG_CONFIG_HOME`, sdkmanager (cmdline-tools 20.0) otherwise creates
`$XDG_CONFIG_HOME/.android`, AGP then signs with
a debug keystore there, and the launch gate stops at `no debug keystore at
…/.android/debug.keystore` (CI run 45801715777).

| rc | It means |
|---|---|
| 2 | the script is broken, not the lane: no `FLUTTER_ROOT`, no SDK root, no `sdkmanager`, Flutter's `val ndkVersion` line moved, or `haven/android/app/build.gradle.kts` stopped taking `ndkVersion = flutter.ndkVersion` — teach `ndk_required_version` the new source |
| 3 | with that annotation: the NDK or CMake did not install and verify — infrastructure (without it, rc 3 is the build's own) |

## Failure mode 15c — `…-LANE-INFRA: the emulator's location stack is not ready within 120 s` (infrastructure; no drive ran)

**Symptom.** One of the lanes that feed the emulator a GPS fix — FGS publish
(B1), real GPS (B3), permission revocation (B5), provider toggle (B6), Android
resume — ends rc 75 before its drive, with a line such as

```
B5-LANE-INFRA: the emulator's location stack is not ready within 120 s: on the last read the fused provider read disabled; the location switch was already on
```

**What it means.** Since commit 24de3ce every emulator job boots a never-booted
AVD, and boot completing says nothing about location. geolocator asks for the
platform's `fused` provider whenever it is enabled, else `gps`, and errors at
once when no provider is enabled; on the google_apis image `fused` is served by
Play services, which binds it some time after boot. So before anything waits
on a fix, `tooling/e2e/ci/location-ready-lib.sh` turns the location switch on
if it reads off and reads `dumpsys location` (one bounded round trip a second)
until the switch reads `true`, `gps` reads `enabled=true` and `fused`, where the
image has one, reads `enabled=true` and is not a test provider. The line names
what was not ready on its last read: `adb brought back no answer`, `the
location switch read off`, or `the <gps|fused> provider read
<disabled|mock|absent|unread>`. No drive ran; it is never a product finding.

On a green run the same step prints `location stack ready after N s; the
location switch was already on` (or `read off and was turned on`), which is the
evidence to read when a location lane misbehaves later in the run.

**B1, B3 and B5 first wait for Play services to restart.** It makes one
restart in the first two minutes of a fresh AVD's life, and one that lands in
an open GPS session can kill `system_server` (failure mode 15e). So before the
read above, `location_ready_after_gms_restart` polls `dumpsys activity
exit-info com.google.android.gms` for an exit of
`com.google.android.gms.persistent`, for at most 120 s, and prints one line:

| Line | Meaning |
|---|---|
| `HAVEN-GMS-RESTART: SEEN — Play services had restarted after N s` | the restart is behind the lane |
| `HAVEN-GMS-RESTART: NOT SEEN — …` | the records were read and hold no such exit: it did not restart in time, and may yet |
| `HAVEN-GMS-RESTART: NOT READABLE — … (<no-answer, no-header or bad-record>) …` | the dump did not come, or is not in the form `lr_gms_verdict` reads: fix the parser, since every run then pays 120 s |

None of them is a verdict; the lane goes on. The record's form is taken from
AOSP 14's source (`AppExitInfoTracker`, `ApplicationExitInfo.dump`).

**Why it exists.** It is a precondition, not the fix for a known failure: a
location stack that is not up yet should fail fast as named infrastructure
rather than surface as a drive's product findings. Before this gate only B6
read the switch back, and no lane looked at the providers. The fresh-AVD
location reds that prompted it are NOT shown to be readiness failures. In B5
(PR run 46201642229, job 141190017299) the position stream errored with
`LocationServiceDisabledException` while every probe read location as on, and a
later one-shot fix succeeded; with the switch on, geolocator reaches that error
through `onProviderDisabled` on the provider it already chose, which is what the
Play-services reap of failure mode 19 produces. The foreground stream was then
never re-subscribed, because `LocationAccess` restarted it only on a blocked →
available transition — a product gap since fixed (failure mode 19, "The
foreground map recovers too"). B3 (job 141158115196)
shows a `system_server` death, not a readiness failure, which that lane now
reports as infrastructure (failure mode 15e).

**What it does not cover.** A provider can still go away after the gate: a
Play services process can die again, taking the `fused` provider with it
(failure mode 19; B1 prints those deaths as context), and on the api-34 image
the GNSS HAL can still deadlock and the platform Watchdog then kills
`system_server` (B6's `b6_android_system_died`; `system_server_restarted` in
B1, B3 and B5, failure mode 15e). Neither is a readiness question.

**If it recurs.** A provider that never comes up in 120 s on a booted emulator
is the image or the runner, not Haven: re-run once. `scripts/ci/
check_location_lanes_ready.sh` fails the repo-guards job if a lane that seeds
`adb emu geo fix` stops sourcing the library or calling
`location_ready_after_gms_restart`; the lanes that call `location_ready`
instead are listed there, each with its reason.

## Failure mode 15d — provider toggle (B6): `the probe relay refused all 3 dials`, or `B6-LANE-INFRA` about the guest network (infrastructure; no app assertion ran)

**Symptom.** Before this entry's change, the B6 drive died 14–20 s in with

```
Bad state: HARNESS, not product: the probe relay refused all 3 dials (last: SocketException). No app assertion ran.
```

(jobs 150977714911, 147936802155 and 146337776487). Now the lane ends rc 75
before its drive with one of

```
B6-LANE-INFRA: the guest network did not settle: <which step did not take> ...
B6-LANE-INFRA: no TCP connect from the guest to the relay completed within 30 s: <what the last pass read> ...
```

followed by the guest's networks as ids, transports and flags; or, if a drive
still meets it, the harness error now ends `(last: SocketException,
errno=<n>)`.

**What is proven.** In each of those three jobs the egress guard's report
(`Report egress observations`) counts exactly 1 connection to the relay
container — the host's own `nc -z` health probe — where every one of 13
passing runs of the lane counts 5. None of the drive's three dials reached
the host: they failed inside the emulator. In every run, failing or passing,
the drive started 19–32 s after boot completed; in the failing ones it died
14, 16 and 20 s after it started. Those counts predate the barrier below: its
connect from the guest adds one connection for every pass that leaves the
guest, so from this change on a passing run counts at least 6 (exactly 6 when
the first pass connects).

**What is inferred, not proven.** That the dials failed with ENETUNREACH on a
guest network that had not settled: the races `run-single-avd-scenario.sh`'s
guest-network note documents (Wi-Fi's default route lost, CI run 31667128290)
and the network the egress guard leaves unvalidated (`guest-net-lib.sh`, "THE
SETTLED GUEST NETWORK"). B6 was the one Android lane that installed the guard
and dialled the relay without the settle the core-flow runner does (the
Android launch gate installs it too, and dials no relay). The harness printed
only the exception type, and the failing runs' logcat was not read.

**What the lane does now** (`run-b6-location-provider-toggle.sh`, Phase 3).
It runs `guest_net_settle` — the core-flow runner's settle, now one definition
in `guest-net-lib.sh` — then the location-stack gate (after the settle, since
cycling Wi-Fi and data can disturb the fused provider), then `guest_net_reach`:
a TCP connect from the guest to the relay with toybox `nc`, one bounded pass a
second for up to 30 s. A settle that does not take, or a connect that never
completes, is rc 75 with no drive. A guest whose cellular network never came up
keeps Wi-Fi (a WARN), as in the core-flow runner, and the connect decides.
`connectProbeRelay` now names the OS error number: 101 is ENETUNREACH (no
route in the guest), 111 ECONNREFUSED (nothing listening), 110 ETIMEDOUT.

**What stays unproven.** That the settle removes the cause: a run of greens,
or a failing run whose errno or logcat says otherwise, decides it. And that
toybox `nc` exists on the api-34 google_apis image and behaves as modelled
(`-w 3 -q 1`, exit 0 on a completed connect, `connect: …` on a failed one):
nothing in this repository had run it in a guest before, and the toybox
behaviour is unverified. So the barrier fails the lane only on that positive
answer, `connect:`. A `Timeout` is deliberately not one: on a toybox build
where `-q` ends the session through the same alarm as `-w`, a connect that
completed prints it, and the failure the barrier is for is an immediate
connect error (all three dials failed within about 3 s in each failing job).
A guest with no `nc`, or an `nc` that fails any other way (a `Timeout`
included), gives no verdict: the lane prints `WARN: no reachability verdict
from the guest (…); driving without the barrier.` and drives as it did
before. On a green run the step prints `a TCP connect from the
guest to the relay completed after N s`, which is the evidence that the probe
works on the image; the first runs after this change should be read for which
of the two lines they print.

**If it recurs.** An rc 75 here is the emulator's network, not Haven:
re-run once. Read the guest networks block: a default network that is not
cellular, or `validated=0`, is the settle's subject. A drive that still fails
its first dial with `errno=101` behind a settle and a completed connect would
mean the network changed between the barrier and the drive.

## Failure mode 15e — `B1-LANE-INFRA` / `B3-LANE-INFRA` / `B5-LANE-INFRA: the Android system process (system_server) restarted …` (infrastructure)

**Symptom.** The FGS publish (B1), real-GPS (B3) or permission-revocation (B5)
lane ends rc 75 after its drive with

```
B3-LANE-INFRA: the Android system process (system_server) restarted across the drive, so this run could not observe the product. Re-run the lane; the logcat artifact holds the system's own death record.
  system-death markers in the captures: DeadSystemException
  What would have been reported as the finding, kept as EVIDENCE only:
    <the oracle's finding>
```

**What it means.** The lane read `system_server`'s pid and
`sys.system_server.start_count` just before the drive and again after it
(`tooling/e2e/ci/system-server-lib.sh`; after it, read again for up to
`SYSTEM_SERVER_SETTLE_SECS`, 20 s, while no `system_server` is running yet),
and the two reads prove a new process: a changed pid or a higher start count.
The OS died under the app, so the oracle's finding, still printed as evidence,
is a consequence and not a product defect. B5 drives twice, so it
reads the identity once before ACT 1 and again only when it fails: a new
process stays new. The markers line names which of
`WATCHDOG KILLING SYSTEM PROCESS`, `FATAL EXCEPTION IN SYSTEM PROCESS` and
`DeadSystemException` the captures hold, by name only; neither the pid nor the
count is ever printed (Security Rule 15).

A `DeadSystemException` with no restart proved is NOT this verdict: the
framework also throws it when binder-buffer exhaustion in the app fails a
transaction, so such a run stays a product red (`B1-LANE-FAIL` /
`B3-LANE-FAIL` / `B5-LANE-FAIL`). So does a failure before the first read, and a read that
brought nothing back.

**Why it exists.** In B1 (run 44532048143) and B3 (job 141158115196) the
system process died during the drive and the oracle blamed the app for it.

**Cause.** On the api-34 image the emulator's GNSS HAL reports back to
LocationManagerService while holding its own lock, and LocationManagerService
calls the HAL while holding the lock that report needs. A change to a running
GPS session at the wrong instant deadlocks the two, and about 100 s later the
Watchdog kills `system_server`. One job shows Play services' one restart after
a fresh boot making that change (job 152703712305: `binder thread pool (2
threads) starved` right after it, then a Watchdog stack in `native_stop`); for
the other B3 and B5 deaths it is inferred, from sessions that never delivered a
fix. The restart met an open session in 11 of 114 captures read, and only that
one deadlocked. The three lanes therefore wait for it before their first session
(failure mode 15c). B1's deaths fit the same two locks, but no capture shows
what triggered them, so there the wait may not be enough.

**A deadlock inside B3's stream-loss leg reads as a product red.** Each wait of
that leg is 60 s and the Watchdog takes about 100 s, so the lane ends
`B3-LANE-FAIL`, rc 1, before `system_server` has restarted: look for `binder
thread pool (2 threads) starved` in the logcat before suspecting the app.

**If it recurs.** The lane is still red, and rc 75 is special-cased nowhere: it
is never retried and never read as a pass. Re-run it, and read the logcat
artifact for the system's death record; one that recurs on the same image is
the image or the runner (failure mode 15c, "What it does not cover"). B6
(provider toggle) reaches its own verdict from the logs
(`b6_android_system_died`) and is not covered here.

## Failure mode 16 — `Bad state: no wire-journal sentinel ack within 15s` on a run with no recorder

The `E2E Flakiness Stress` lane this entry first described has been removed;
the number is kept so later entries keep theirs. It drove `e2e_combined.dart`
straight at strfry, with no recording proxy in path, and from 2026-08-12 it
failed every iteration with this message for a month: the scenario sent the
wire-journal sentinel, a harness verb only the proxy answers, to a real relay.

So everything that speaks the proxy's control vocabulary is gated on
`wireRecorderDeclared`: the needle declarations, the MLS-group-id announcement
(Security Rule 4), the canary manifest and the sentinel. If the message appears
on a run with no recorder, the cause is a CALLER that lost its gate, never the
relay. `TestRelay.emitWireJournalSentinel` refuses the compiled-default token
before anything reaches the socket;
`haven/test/lints/wire_sentinel_recorder_gate_test.dart` fails on a PR when the
scenario's `if (wireRecorderDeclared)` no longer covers EVERY emit; and the
"recorder gate" group in `haven/test/e2e/test_relay_transport_test.dart` pins
that an undeclared build writes no frame at all. On the WIRED lanes
(`core-poll`, `core-live`, `ios-core-poll`, `ios-core-live`) the same message means the app was pointed
past the proxy or the proxy stopped recording, and a missing sentinel there is
a META-FLOOR at every host oracle, never a pass.

On any `HAVEN_LOGSCAN_PROFILE: host` lane, **rc 2 "…but a `*.needles.decl`
sidecar sits in /tmp/haven-soak/needles"** means the lane ran the recording
proxy while sealing `host`: fix the profile (`HAVEN_LOGSCAN_PROFILE` /
`WIRE_UPSTREAM`), never the manifest.

Standing rule: a nightly-only run (`E2E Nightly`, `Soak Nightly`) is invisible
to a push. After any change to the scanner, the gate or the shared harness,
read the next morning's nightly results, or replay their uploaded artifacts.

## Failure mode 17 — iOS bg-publish: the drive "did not complete" right after `BACKGROUND_SHARING_DISABLED`

The transcript ends at the disable, the test AND its `tearDownAll` are reported
as `did not complete`, the drive exits 79, and `ios-flake-lib.sh` correctly
refuses to retry it (the verdict is `genuine`, which is not the one retryable
signature). **This is normally not a failure at all** — it is iOS reclaiming
the app inside P3's settle window, and P3 is the phase that takes the app's
right to run in the background away.

What actually happens, measured on CI run 35622556197 (`when-in-use-live-sync`,
`sim-lifecycle.log`): the disable drops every CoreLocation claim ~0.2 s after
`BACKGROUND_SHARING_DISABLED`; `runningboardd` invalidates the assertion
`locationd` held on the app one second later; the shared `FinishTask` grace
that replaces it expires ~30 s on; RunningBoard suspends and then terminates
the process for not invalidating it — `OS_REASON_RUNNINGBOARD`, code
`0x2182bad2`. **No jetsam, no crash report, no watchdog** (`0x8badf00d` appears
nowhere). The assertion nobody ended is the DEBUG Flutter engine's own
`Flutter debug task`, which UIKit warned about in every run of this lane
before 2026-11-28 (`"was created over 30 seconds ago … this creates a risk of
termination"`). Whether the process gets to acknowledge the suspension in time
is an OS scheduling race, which is why the same leg is green on most runs.

Since the UIScene migration (2026-11-28) the engine no longer starts that task:
it begins its debug keep-alive only in an app with no scene delegate
(`FlutterPluginAppLifeCycleDelegate.mm`'s `handleDidEnterBackground`). So the
debug E2E lanes no longer get it, and a debug app that drops its last location
claim is now suspended about 1 s later instead of being killed about 30 s
later. The wire oracle below reads the relay, so it holds either way.

Since run 35622556197 the wrapper does not end there. It holds P3's window open from the
host and asks the relay — `tooling/e2e/ci/bgp-wire-probe.dart`, run against
the lane's own `haven-local-relay` — whether any kind-445 was created inside
it, and prints one of four verdicts. Read the log for them:

| Line | Meaning | Who to blame |
|---|---|---|
| `P3 HOLDS on the wire` | silent for the whole window, process stayed gone, disable applied in-process | nobody — the lane goes green with the two markers the dead process could not print excused BY NAME |
| `ERROR: P3 — kind-445 event(s) reached the relay INSIDE the settle window` | publishing outlived consent, from the app or from a background relaunch | the product (privacy Rule 10) |
| `ERROR: P3 — the settle window ended with the app RUNNING again` | something re-armed a background wake after consent was withdrawn | the product |
| `ERROR: P3 has NO verdict on this run` / `could not read the relay` | the oracle failed, not the promise | the harness — fix the probe, never the expectation |

Two things make that green trustworthy, and both are pinned by check 19 of
`scripts/ci/check_ios_background_publish.sh`: the host counts EVERY kind-445 in
the window, which is only an answer because the drive disposes the synthetic
peer **before** P3 (the host cannot tell two authors apart — ephemeral
per-message keys, one shared `h` tag); and the probe carries a control question
whose answer cannot be zero, so an unread relay is never reported as a silent
one. The probe runs its own `--self-test` in the wrapper's preflight, so an
instrument that stopped reading fails the lane at minute two instead of
passing P3 for free at minute forty. When it does, a `FAIL` line of that
self-test is followed by what the probe printed in that case's run (for an rc 3
its fixed-text reason, e.g. `the relay never finished answering` or `the relay
accepted no connection`; the run L1 and L2 share prints under L1 only); a
passing case prints nothing more.

If the same message appears with the app `running` or `unknown` instead of
`gone`, none of the above applies: the drive died with its app still there, and
that is the drive's own failure to explain from its transcript.

## Failure mode 18 — iOS: `No tests ran.` + `Error waiting for a debug connection` after the build

**Symptom.** Any iOS lane. The step log stops dead at `Xcode build done.`, prints
nothing for the rest of the attempt, and ends on
`##[warning]Attempt 1 failed. Reason: Timeout of 1800000ms hit`. Attempt 2 then
refuses immediately: *"The previous attempt's verdict is 'unproven' (attempt did
not reach classification), which is NOT the one retryable signature"*. The
uploaded `flutter-ios-test.log` is the only place the reason appears, and it is
19 lines long:

```
00:00 +0: loading /Users/runner/work/.../e2e_profile_sharing.dart
… build output …
Xcode build done.                                           647.3s
No tests ran.
Error waiting for a debug connection: The log reader failed unexpectedly
```

**What happened** (measured: run 35690725254, job 106630995666
`e2e_profile / e2e_profile_ios`, 1 red of 42, nothing in the commit touching
iOS). 05:55:26 attempt 1 starts · 06:10:54 `Xcode build done. 647.3s` · 06:11:30
the app launches on the simulator (`Runner[…]` in `sim-unified.log`) · the app
never publishes a VM-service URI, so flutter_tools gives up waiting, prints those
two lines and — having nothing to attach to and nothing to tear down cleanly —
does not exit · 06:25:37 the outer `nick-fields/retry` `timeout_minutes: 30`
kills the attempt. No test code ran at any point. The green run of the same job
for comparison (35664400984): first test 43 s after the build.

**Why the watchdog did not save it.** It could not fire at all, on any run. The
first-test watchdog arms at `Xcode build done.` and stands down as soon as the
suite "spoke", and "spoke" was matched over the WHOLE log — but the expanded
reporter's first line, `00:00 +0: loading <suite>.dart`, is printed while the
suite is being LOADED, minutes *before* the build (green run: `loading` 23:37:55,
`Xcode build done.` 23:51:37). It matched the progress-line rule, so on the first
poll after arming the watchdog concluded a test was running and exited. The
classifier's "no test ran" clause was unsatisfiable for the same reason. Second
defect, independent: `No tests ran.` was itself in the set — the line the
reporter prints when ZERO tests ran counted as a test running.

**What happens now.** "The suite started" means *a test-start line in the part of
the log after the `Xcode build done.` marker*, and a suite LOAD is not a start
(`IOS_TEST_STARTED_RE` / `IOS_SUITE_LOAD_RE` in `tooling/e2e/ci/ios-flake-lib.sh`,
mirroring `tooling/logscan/policy.toml`'s `proof_of_run_excludes`). So the
watchdog fires at build-done + `FIRST_TEST_WATCHDOG_SECS` (300 s), kills the
hung process, leaves its marker, `.stall` flag and `.prekill` snapshot, and the
attempt is classified instead of timing out anonymously.

**The retry classifier admits three spellings of this one signature**, and each
still has to satisfy every other clause (the build finished, no test started, no
failure reported anywhere):

| Evidence | When you see it |
|---|---|
| our watchdog's `.stall` flag / `IOS-WATCHDOG: no on-device test started` marker | flutter_tools hangs after the failed attach (the measured case) |
| flutter_tools' own `Error waiting for a debug connection` after the build | flutter_tools gives up and exits on its own |
| `flutter test`'s `Failed to load "<suite>": Connecting to the VM Service timed out.` after the build | the app launched and published its VM service, but flutter_tools' hard-coded 5 s connect timed out (run 42456694728, job 128661186537: the launch came right after a reinstall the simulator had been refusing launches for, `LaunchServicesDataMismatch`; the app came up with no crash and its VM service listening; no test started) |

All three end as verdict `launch-stall` → the one sanctioned retry. A run that
reached test code cannot reach any of them: it carries a test-start line, which
vetoes. The third form is reported as a failed suite LOAD, so the reporter
counts it as one failed test (`+0 -1: loading … [E]`, then `+0 -1: Some tests
failed.`). For that form only, the classifier sets those two lines aside before
asking whether a test started or anything else failed. A second failure, a
passed test, a skip or a load that failed for any other reason still vetoes.

**The log gate's refusal of a stalled attempt is the stall, not a finding.**
The transcript is gated before the retry is classified, and a stalled attempt
ran no Dart code, so its gate refuses it on every stall: `META-FLOOR (rc 4)` on
a host-profile lane (the `drive` class's proof of run finds no test-start line),
`UNUSABLE (rc 3)` on the proxy-profile core flow (`no needle declaration
sidecar`: nothing reached the proxy, so nothing was sealed). Until CI run
41924298176 both were recorded `genuine`, and attempt 2 refused with *"verdict
is 'genuine' (log-privacy gate failed the test log (rc=4))"*: `e2e_profile_ios`
and one bg-publish leg went red on two watchdog-caught stalls (app launched,
`The Dart VM service is listening` in `sim-unified.log`, no Dart code ran).
`ios_record_gate_failure_verdict` now classifies a refused transcript: rc 3 or 4
on an attempt the classifier proves is the stall is the sanctioned retry, and a
leak (rc 1), a broken guard (2), or either refusal on a suite that ran stays
`genuine`. The gate ranks 1 > 2 > 3 > 4, so rc 3 and 4 carry neither of the
first two, and attempt 2's gate scans attempt 1's preserved transcript against a
sealed manifest.

**So: is a red here infrastructure or a bug?** Read `flutter-ios-test.log`. No
test-start line after `Xcode build done.` = the app never attached, i.e.
infrastructure — the lane retries once, and if the retry also fails to attach,
the simulator or the runner is the suspect, not the commit. Any line of the form
`HH:MM +N: <something other than loading>` after the build = a test ran, and
whatever follows is the product's failure to explain.

**Not this mode: the build ate the attempt.** Same timeout warning, same refusal,
but `Xcode build done.` carries a cold build's duration (CI run 41492770461:
1492 s, then the timeout 52 s later, before the watchdog's 300 s could pass), and
the scan step then fails `META-FLOOR (rc 4)` because nothing was sealed. Every
iOS job makes the cold build in its `Pre-build the iOS app` step
(`tooling/e2e/ci/prebuild-ios-app.sh`), so the attempt's build should be
incremental (~2-4 min). A cold-sized number there means that step stopped
building what the attempt builds: check that its target and flags still match
the attempt's build, and don't raise the attempt timeout.

## Failure mode 19 — B1 step 7: "not one publish in the window was delivery-driven"

**Symptom.** Lane `fgs-publish`, oracle step (7):

```
FAIL: not one publish in the window was delivery-driven, so the spacing this step
exists to measure was never measured. 2 publish(es) reached the relay, none of them
behind a '[BackgroundTask] cycle trigger=delivery' …
```

Two publishes DID reach the relay, so nothing looks broken at a glance — which is
the point of the step. It says the cadence was not the one P2a promises.

**Read the CONTEXT block under the verdict first.** Step (7) now prints, verbatim
and in one pass so capture order is preserved, every Play-services process death
and every `[BackgroundTask] fix stream error:` / `fix stream closed` line inside
the proof window. It has no effect on the exit code:

```
  CONTEXT (not a verdict): the platform's location provider was disturbed inside
  the proof window. Verbatim, in capture order:
    … ActivityManager: Process com.google.android.gms.persistent (pid …) has died: fg  BTOP
    … flutter : [BackgroundTask] fix stream error: LocationServiceDisabledException
```

**What that combination means** (measured: run 35950857266, and its green
predecessor 35690725254). Haven's one background registration lives in the process
that serves the `fused` provider. Play services reaps that process on its own
schedule — `TimedProcessReaper: Scheduling killing of process to refresh
configuration` — and the registration dies with it. geolocator's platform
`LocationManagerClient` (the only client in Haven's patched copy) reports the
provider going away as `LocationServiceDisabledException`, whose name is
misleading: **location was never disabled, the provider process
died**. The replacement starts almost at once (+0.066 s) and `ServiceWatcher`
picks the new `fused` implementation at +0.318 s, but the provider is only
`connected` at **+2.306 s** — 1.3 s *after* Haven's error handler ran, which is
why the recovery waits 5 s rather than re-listening on the spot. In 35950857266
the reap landed 17 s into a 62 s interval and the window closed 67 s later with the
cadence on the watchdog; in 35690725254 the same reap landed 1.115 s BEFORE the
first registration, which therefore bound to the new instance, and the lane was
green. Same build, opposite verdicts.

**What the product does now.** `onError` and `onDone` schedule ONE recovery cycle
`kStreamErrorRearmDelay` (5 s) later — `[BackgroundTask] cycle trigger=stream-error`
— which re-arms the registration at the unchanged due-time, below the same consent,
ownership and disclosure gates as every other cycle. `onDone` raises no error, so it
prints `[BackgroundTask] fix stream closed` to leave the same evidence. It is bounded
to one recovery per registration that has not yet delivered: a provider the USER
switched off errors again on the next listen, and then the 72 s watchdog owns it
(B6's contract is that publishing stops and is surfaced, not that the service re-arms
forever). If the disturbance lands *during* a cycle, past the registration step, the
recovery waits for that cycle and then runs — it does not stand down.

**The foreground map recovers too.** The same reap kills the UI isolate's own
1 Hz registration (lane E2E Permission Revocation, job 141190017299:
`[LocationAccess] position stream error: LocationServiceDisabledException` right after
`Geolocator position updates started`, then five `probe disagreed with a stream
fault` lines because location was on). That stream used to be re-subscribed only on
a blocked → available edge, which a reap never produces, so it stayed dead until the
next resume. `LocationAccessNotifier` now re-subscribes it `kStreamErrorRearmDelay`
later if the verdict is still `available` — `[LocationAccess] position stream
re-armed (N left)` — at most three times before a fix proves a subscription works.
It never re-arms while paused, past a blocked verdict (a real revocation or a
disabled provider stays surfaced), or on iOS. Each re-arm repeats the
`[MapShell]` / `[MapPage] position stream error:` lines once without a new fault:
Riverpod carries the old error into the re-subscribe, and only `[LocationAccess]`
tells the two apart (it prints no error line for it). For the same reason a fix
carried into a re-subscribe is not a fix: it no longer clears a blocked verdict, and
only a fix the new subscription delivers does. A re-arm is also skipped while
`available` only means access was never held (no fix and no granted read this
session), and a recovery edge that re-subscribes first cancels it. In a capture: a stream error with
`available` probes and NO `re-armed` line ~5 s later means the re-arm did not run
(check the allowance and whether the app paused); `re-armed (0 left)` followed by
another error means the platform refused all three re-listens and the map waits for
the next resume.

**A foreground stream dropped without an error recovers at a one-shot.** Android 14+
(`SystemPackageResetHelper`) drops every location registration of a package when it
handles `PACKAGE_REMOVED` (an update's included) or `PACKAGE_RESTARTED`, which can be
seconds after the updated app was opened again, and tells the client nothing: no
`position stream error:` line, every probe `available`, the map's own dot frozen.
Scheduled sends go on, from the one-shot `getCurrentLocation` makes once the last
stream fix is older than `kStreamPositionMaxAge` (168 s). When the platform serves that
one-shot and the registration is more than 30 s old with still no fresh fix,
`GeolocatorLocationService` replaces the registration under the same stream. In a
capture that is `Geolocator position updates stopped` then `started` with no pause
around them; Haven prints no line of its own. It never happens while paused, after a
loss of access seen during the one-shot, for a stream that errored (above), for the
foreground service's registration (its watchdog owns it) or on iOS. Until that one-shot
the dot stays frozen: up to 168 s plus one publish interval and the one-shot's own time
(30 s at most), or until the next resume;
with no circle to publish to, only the recenter button makes one.

**Where a lane meets this now.** B1, B3 and B5 wait for Play services'
start-up restart before their first GPS session (failure mode 15c), so the
reap should no longer land in one. The background stream's loss is still made
in every B1 run, whose step (8) replaces the `fused` provider, and the map's in
every B3 run: its stream-loss leg replaces `fused` for a moment and gives it
back, and requires the map's own stream to report the loss and to deliver the
injected point again. In B3's logs that reads `[b3] AWAITING_STREAM_LOSS`,
`[b3] STREAM_LOST`, `[LocationAccess] position stream re-armed (N left)`,
`[b3] STREAM_RECOVERED`. A red after `STREAM_LOST` with no `re-armed` line is
the app not re-subscribing; with one, the platform did not deliver to the new
subscription. No lane kills the process itself: that is what can deadlock the
image (failure mode 15e).

**So, triage** ("a disturbance" = a reap, a `fix stream error:` or a `fix stream
closed`; all three are in the CONTEXT block):

| What the capture shows | Verdict |
|---|---|
| a disturbance, then `cycle trigger=stream-error` within ~5 s, and still no delivery-driven publish | the recovery ran and the platform still did not deliver — look at the emulator's GNSS feed and at `dumpsys location`, not at the FGS |
| a disturbance, the `stream-error` cycle, then a `trigger=delivery` cycle more than `kRegistrationSlack` (5 s) after its arm that publishes nothing and prints NO `registration re-aimed (delivered Ns after the arm)` (the lane's `KEPT` finding) | the PR #112/#113 shape, a product defect, never infrastructure and never re-run to green: the restarted provider measured the recovery's registration from the fix taken before the reap and delivered it before anything was due, and the FGS kept it. `_ensureRegistration`'s off-arm re-aim did not run — start there |
| a disturbance and NO `stream-error` cycle after it | the recovery did not run. Check `_scheduleStreamErrorRearm`'s two callers, the one-per-registration allowance (`_streamErrorRearmSpent`, restored only by a NEW fix) and whether `onDestroy` had already started |
| two `stream-error` cycles under `kMinFixRequestInterval` apart (step 7 fails on this by itself) | a re-arm loop, or an allowance being restored by something other than a delivery |
| no disturbance at all (the CONTEXT block says so explicitly) | the provider was up throughout, so this is a cadence defect in the FGS itself — start at the `registration armed (Ns, fix …)` lines and the interval they asked for |

**A recovery registration is legitimately shorter than 62 s**, because it asks for
the REMAINDER of the interval the platform killed. Steps (5) and (7) attribute that
per sample, **by the cycle that ARMED the request** — not by whichever cycle was
running when the sample was taken. A registration outlives its cycle: a delivery
landing more than `kBackgroundFixHorizon − kBackgroundFixLeadTime` before the aim
publishes nothing and re-arms nothing, so a recovery's request is still the live one
under a later `trigger=delivery` cycle — but only one within `kRegistrationSlack`
of the arm, the registration's own first fix. Below 62 s is allowed only for a
`stream-error`-armed or a `re-aimed`-armed request (next paragraph), never below `kMinFixRequestInterval` (31 s), and the
delivery after such a registration is measured against 90 % of what THAT
registration asked for, counted from the fix it followed rather than from the arm,
and never above 55 s. On S+ the platform measures a new request's first delivery
from its last location (`docs/POWER_EFFICIENCY_PLAN.md` §2.2); a steady-state arm
follows its fix by under a second, but a recovery arms at least
`kStreamErrorRearmDelay` after the stream died — run 46116377002's recovery asked
for 53 s, ~13 s after its fix, and was delivered, correctly, 43.6 s after the arm, which the
arm-anchored floor (47 s) failed. (That age is inferred, not logged — that build
printed none — from when the UI's 1 s registration ended, ~08:09:37.5, so the line
would have read `-12s` or `-13s`; the run passes the anchored floor either way.) The arm line carries that age as `fix -Ns`
(`none` with no fix in hand, which leaves the arm as the anchor); a recovery arm
without the field fails step (7) as a grammar change rather than fall back to a
floor the platform does not apply. On every other cycle the 62 s / 55 s floors are unchanged —
including the 40 s registration run 34511084722 produced from a delivery-driven
cycle, which stays a failure even with a fix age on its line (self-test fixtures
`(34c)`, `(34e)`, `(70)`, `(71e)`, `(71q)`; the recovery's anchor is `(71m)`–`(71p)`).

**A re-aimed registration is the other short one.** A disabled provider's restart
can measure the recovery's registration from the fix taken before the reap
(`LocationProviderManager`'s delay is `interval − age(last location)`), so it
delivers before the aim with nothing due. The FGS therefore keeps a registration
only while its last delivery came within `kRegistrationSlack` of its arm, on its own
clock; a later one prints `[BackgroundTask] registration re-aimed (delivered Ns after
the arm)` and re-registers from that delivery — 31 s when the aim is near. The marker
licenses the arm of ITS cycle only, and steps (5) and (7) hold it to four rules (self-test
fixtures `(96)`–`(96n)`): it appears only in a `trigger=delivery` cycle that started
between `kRegistrationSlack` after the live arm and `kRegistrationSlack` before that
arm's aim (1 s of slop each way); that cycle publishes nothing (true for the lane's
one circle — with several, a burst that defers a circle due at the aim re-aims while
publishing, host-tested); two markers need a publish or a stream disturbance between
them; and a `trigger=delivery` cycle past the slack that publishes nothing, arms
nothing and prints no marker is the `KEPT` finding above. What the lane cannot see,
the host tests prove: the ask measured from the delivery (`nextFixRequestInterval`'s
anchor in `background_fix_request_test.dart`, and the handler passing it in
`background_location_task_delivery_cycle_test.dart`'s first re-aim case, whose plan
runs 6 s after its delivery and still asks 37 s from it), and the predicate read on
the FGS's clock rather than the fix's (that file's ±6 h skew case).

**One shape is deliberately NOT carved out**, so it is not rediscovered as a
regression: a *watchdog* re-aim on a suspect registration with nothing due asks for
the remainder too, and step (5) still fails it. That is pre-existing — it is the
second-failure path the recovery hands back to the watchdog (B6) — and it has never
fired inside a proof window. If it ever does, it is a finding to file, not a floor
to widen.

## Failure mode 20 — a soak slot is rc 3: the faults did not fire

`Soak Core (nightly, <slot>)` or `soak-core-pr` red with the rig's rc 3
(`unusable`), filed as `soak(nightly): no-faults-fired`. **This is a statement
about the world the rig built, not about the app.** A scheduled fault that
never fired, an arm's expectation floor that was unmet, or a recorded
expectation (S03, S14, S22) that went stale all fold to rc 3, because a bound
derived from a fault that did not happen is a fiction and grading it green
would be a vacuous pass. So read the evidence in this order:

1. `banner.log` — profile, seed, commit, toolchain, schedule tag. It is written
   BEFORE the run, so an rc-3 run always has it.
2. `schedule.log` — what the schedule was going to do, tick by tick.
3. The timeline's `applied` records against that schedule: the op that is
   scheduled and never applied is the one that did not fire. For an arm, its
   first-violation snapshot names the floor term (`floor-unmet`) that was short.

Do not open a product issue from an rc 3, and do not widen the floor to make it
pass: a floor is the arm's own declaration, and the fix is the arm or the rig.
A stale recorded expectation is the one rc 3 that is GOOD news — the product
improved under a canary — and is replaced by a graded assertion in the same
commit (docs/SOAK_LANE.md, "The first recorded expectation").

## Failure mode 21 — the scanner is rc 4, or the slot left no verdict

Two shapes that both read as INFRASTRUCTURE until shown otherwise.

**Scanner rc 4** (`META-FLOOR` in `scan-logs:`'s last line): a line or
declaration floor was unmet, or no manifest resolved — the scan proved too
little to call the capture clean. The evidence is **withheld by design**:
nothing was proven to be a leak, so the sinks are kept on the runner and
uploaded (rc 2, 3 and 4 keep them; only rc 1 deletes), but no line of them is
echoed into the job log, and the scanner never prints a matched value in any
case. Diagnose from the artifact and from the class/encoding/`sink:line` of the
findings — never by re-running the lane with a triage flag.

**No verdict** (filed as `soak(nightly): no-verdict`, whose body carries only
the profile, slot, run URL, run attempt and artifact name): the slot's
artifact had no `verdict.log`, or there was no artifact at all. The commonest
cause is a failed rig build — the soak step is skipped, the upload is gated on
it, and nothing is uploaded — so read that slot's job log for the build step
first. A runner loss is the other cause (failure mode 10); check `run_attempt`
in the body against the run's latest attempt before acting on the issue.

## Failure mode 22 — reproducing a soak red, and what "not reproducible" means

Everything needed is in the issue body (or on the slot's banner): the profile,
the seed and the 8-hex schedule tag. The body's `repro` line is the command:

```
scripts/run_soak_local.sh core --profile nightly --seed <seed> --count 3
```

The seed materialises the schedule, and the schedule tag printed on every one
of the three banners must equal the one in the issue — if it does not, the
commit or the toolchain differs from the night's (both are in the body), and
the comparison is void until they match. Then:

* **3/3 red at that seed** — a defect. File or fix it against the scenario the
  body names.
* **1/3 or 2/3** — "not reproducible" does NOT mean "flaky, ignore it": the rig
  is deterministic in its schedule, so a verdict that varies across runs of one
  seed is a race IN THE RIG, and a race in the rig is a rig bug to fix. Never a
  retry and never a loosened bound (CLAUDE.md, test reliability).
* **0/3** — record the three banners in the issue and look at what the night
  had that the laptop did not (load, the runner's clock, a slower build):
  still a rig finding, because the harness is not allowed to depend on that.

To replay the whole night in CI, dispatch `Soak Nightly` with `seed` pinned
(every slot runs it) and `slots` 1–4. A dispatch files nothing (failure
mode 23).

## Failure mode 23 — acting on an auto-filed soak issue

The issue's `invariant` and `finding_class` say WHAT the oracle saw — a probe
not delivered, a roster not converged, a send refused — and never WHY. They
are a classifier HINT, not an attribution to one of the causes in
docs/BACKGROUND_SHARING_FAILURE_ANALYSIS.md §5. Before attributing a soak red
to a cause, run that table's single highest-value experiment: does the wedge
survive a process restart? In the rig that means giving the failing arm a
`restart-hard` of the stuck device after the break (the S05 and S14 arms show
the shape) and re-running the seed; on phones it is force-stopping both apps
and relaunching.
Recovers → an in-process cause (C1/C3). Does not → a persisted one (C2/C4/C5,
and C5b, which a reboot does not clear either).

How the filing works, so the issue itself is read correctly:

* ONE issue per key per night (the invariant id; else the finding class; else
  `violation-or-leak`, `rig-broken`, `no-faults-fired`, `ungraded`,
  `leak-contained`, `no-verdict`, or `lane-red` — a slot whose rig said rc 0
  but whose JOB is red, because the lane's own scan or a later step reddened
  it; `file-issue` reads the slot jobs' conclusions for exactly that),
  titled `soak(nightly): <key>`, labelled `soak` + `soak:core`, never assigned.
  Four slots on one key are four blocks in one body; a later night on the same
  key COMMENTS on the open issue. The seed is in the body, never the title.
* The body is the allowlisted fields and nothing else — no log line, no path,
  no host, no name. `scripts/ci/file_soak_issue.sh` refuses the whole night
  (exit 2, nothing filed) if ANY field is off its shape, so a red `file-issue`
  job with no new issue means a verdict it would not vouch for. The refusal
  line is in the job log — it names a slot, a field NAME or a key, never a
  value — while the script's stdout went to a file nothing uploads; to
  reproduce, download the night's artifacts with
  `gh run download <run> -p 'soak-core-nightly-*' -D <dir>` (one directory per
  artifact, which the script requires: a slot's files at the top of the tree
  are refused as a flattened download), save the run's job listing with
  `gh api 'repos/<owner/repo>/actions/runs/<run>/jobs?filter=latest&per_page=100' > <jobs.json>`
  and run
  `GITHUB_SERVER_URL=https://github.com GITHUB_REPOSITORY=<owner/repo> GITHUB_RUN_ID=<run> GITHUB_RUN_ATTEMPT=<n> bash scripts/ci/file_soak_issue.sh --profile nightly --tree <dir> --out <empty dir> --slots s1 s2 s3 s4 --jobs-json <jobs.json>`
  — without `--file` it makes no API call of its own.
* Only a SCHEDULED night files. A `workflow_dispatch` repro composes and scans
  the same body and files nothing.
* `gh` cannot label an issue with a label the repository does not have, so
  `soak` and `soak:core` must exist before the first scheduled night (a
  missing label reds `file-issue` with "do the labels soak soak:core exist?").

### The one-time live proof of the filing path (owner action, OQ-G)

The self-test proves the script against a stubbed `gh`; only a real run proves
the real `gh` and a real `issues: write` token behave the same. Once, before
relying on the nightly issues:

1. Create the two labels if they do not exist yet:
   `gh label create soak` and `gh label create soak:core`.
2. On a scratch branch, mutate ONE derived bound so exactly one nightly arm
   fails on every seed — every slot then goes red on the same invariant — and
   push the branch. Change nothing else. Pick a bound only S01's
   `single-relay-outage` reads: it is the first arm the nightly walks after the
   background phase, and `verdict.log` keeps a run's FIRST violation only, so
   the first-walked arm's red is the one every slot reports. (A bound the
   background phase also reads would make its `nemesis` round the reported
   violation instead.)
3. Because a dispatch never files, temporarily make the `--file` condition in
   `soak-nightly.yml`'s `file-issue` step true for this dispatch on the scratch
   branch only (for example `github.event_name == 'workflow_dispatch'`), then
   dispatch `Soak Nightly` on that branch ONCE, with a pinned `seed` and
   `slots: 4`: `gh workflow run soak-nightly.yml --ref <scratch branch> -f seed=0x<16 hex> -f slots=4`.
4. Verify: exactly ONE new issue, titled `soak(nightly): <that invariant>`,
   labelled `soak` and `soak:core`, unassigned, whose body is the fenced block
   of allowlisted `key: value` lines, four slot blocks, and nothing else — no
   log line, no path, no host, no name. Dispatching the same branch a second
   time must add a COMMENT to that issue, not a second issue.
5. Cite the run id and the issue number in the commit that closes the Phase-2
   issue path, then close the issue and delete the scratch branch. The change
   to the `--file` condition must never reach `main`.

This has been run once, with a scenario mutation in place of step 2's bound —
runs 36380550952 (filed the issue) and 36381827460 (commented on it) — and `docs/SOAK_LANE.md` "When a night goes red" records it.

## Failure mode 24 — a soak slot is rc 1 on `LEAK: …soak-<profile>-run.log:2 [S2]`

A structural S2 hit (a run of 32–63 hex) at LINE 2 of the run transcript is a
value echoed by cargo, never by the rig: line 2 is cargo's own `Running
\`target/soak/haven-soak …\`` line, which prints the rig's argv into the
redirected capture before the rig has run a single instruction, so nothing the
rig truncates can reach it. The first `Soak Nightly` dispatch (run 36375782567)
went red in all four slots this way, because the runner handed the rig the
40-hex `GITHUB_SHA`; every local verification ran with `GITHUB_SHA` unset and
passed `--commit ''`. The control is the runner's cut, not the rig's:
`run-soak-core.sh` passes `${GITHUB_SHA:0:SOAK_COMMIT_HEX}` (12, equal to
`tooling/soak/src/banner.rs` `COMMIT_MAX_HEX` and pinned to it by the runner's
self-test fixture 20c), and fixtures 20/20b drive a fake `cargo` that echoes its
argv the way cargo does and assert the run log carries no 20-hex run. Any new
rig argument must obey the same rule: cargo publishes the argv verbatim.
Reproduce locally with a 40-hex `GITHUB_SHA` set and `HAVEN_LOGSCAN=true`
(`RUNNER_TEMP=<dir> bash tooling/e2e/ci/run-soak-core.sh pr`).

## Failure mode 25 — `File the night's soak issue` red with `jq: error: syntax error, unexpected as`

The first `Soak Nightly` dispatch (run 36375782567) reached the compose step and
died at exit 3 before the filing script ran: the step's inline jq bound an
`if … end` with `as $jobs`, which the runner's jq rejects ("unexpected as,
expecting end of file"). jq 1.8 accepts the same program — it printed
`s1,s2,s3,s4` for that run's job listing on a workstation — so a local run would
not have caught it. The review had already flagged that the step's red-slot read,
the download fallback's artifact count and the summary line had no fixture of
their own; this was the consequence.

The rule, for every workflow: **no inline workflow shell that transforms data
without a fixture.** A listing is saved raw by the step and parsed by a
checked-in script whose `--self-test` holds a fixture for each shape it accepts
or refuses. `file_soak_issue.sh` now reads the job listing itself
(`--jobs-json`: a slot whose job is absent or not `success` is red, a full page
or a malformed file is exit 2, fixtures J1–J9) and decides whether a failed
download is an empty night (`--assert-no-artifacts`, D1–D5). And in any jq that
remains: **a bound expression that is not a simple term is parenthesised** —
`(if … end) as $x | …`, never `if … end as $x`. A step red at exit 3 with a jq
compile error is this class; re-running cannot help.

## Failure mode 26 — `launch-gate-android` is red

`Release APK: launch, relaunch and upgrade (API 34, no Google APIs)` and `(API 35)`
(`.github/workflows/launch-gate-android.yml`, docs/LAUNCH_GATE.md) run the
RELEASE APK the way a user does; `Release APK: build or fetch the candidate`
before them builds it, and a red there is a build red, not a launch one. Read the one
`::error::launch-gate-android <class>: …` line first: it names the leg
(`fresh`, `upgrade (from vX)`, `baseline (from v0.1.13)`), the state reached,
the last observation (visible label keys, foreground package, EditText count),
whether that observation is fresh (a dump succeeded after the last tap, BACK
or launch) or stale (none did: it shows the screen from before), with the
dumps read, unchanged and failed since, and the class. The uploaded artifact holds `launch-gate-summary.log` and, only
when the device held crash evidence, `crash-summary.log` — never logcat, never
a UI dump.

| Class (rc) | Typical line | Meaning | Action |
|---|---|---|---|
| product (1) | `the app crashed (…); Caused by: java.lang.NoSuchMethodException: …_Impl.<init> []` | a class lost the constructor it is created through — the v0.1.14 shape; the dex-check step names it too | fix the keep rules / R8 config; never re-run |
| product (1) | `did not progress: the screen did not change in the window after onboardingWelcomeCta was tapped (input focus on com.oblivioustech.haven/…MainActivity)`, evidence `since the tap on onboardingWelcomeCta, accepted by the device: <n> dump(s) read, all unchanged, …; the last observation is fresh, taken after it` | a tap the device accepted had no effect on a screen two dumps agreed on, for the whole window (60 s, 120 s for the create tap); the focus says whether Haven's window held input when the window closed | a real responsiveness defect |
| product (1) | `did not progress: no dump of the screen succeeded in the window after <key> was tapped, though adb answered (…)`, evidence `… 0 dump(s) read, <m> failed (<m> the dump is empty); the last observation is stale: no dump has succeeded since` | the tap was accepted, then uiautomator brought back nothing usable while adb answered — what a Haven whose main thread stopped answering accessibility queries gives; the last observation shows the screen from BEFORE the tap | product until shown otherwise; never read the stale observation as the screen the tap left |
| product (1) | `a cold launch after onboarding showed the intro again` / `a cold launch did not show the display name the first launch saved` | onboarding state was lost, or (SETUP_HELD's create screen, or after an upgrade into MAP the Settings › Identity page, state `after settingsIdentityTitle`) the keystore identity or the SharedPreferences name keyed by it was lost across a restart or upgrade | product |
| product (1) | `state: …, settling` | the app died or ANRed within 30 s of reaching a terminal screen | product |
| product (1) | `com.android.permissioncontroller held the foreground …` | a system window the app opened covered it until the deadline | product (a permission the flow should not request offline) |
| product (1) | `a debug-only log plant (logscan-plant-*) reached logcat` | the APK logs like a debug build | product |
| product (1) | `the create screen never showed exactly one non-empty name field` | the gate cannot read the name it must later compare | check Flutter's EditText semantics in release; product until shown otherwise |
| usage (2) | `'<dir>' has no app_en.arb` / `… has no usable commonSettings` | a launch-gate input is missing, or a required ARB key was renamed | fix the workflow, or the key list in run-launch-gate-android.sh |
| product (1) | `photo round (identity): the photo save was refused after the crop (avatarPickerUpdateError): root cause A's class …` | with background sharing on, uCrop stopped MainActivity, MapShell handed the MLS session off, and the crop result (delivered before the app is resumed) could not be saved | product: the 2026-11-16 photo bug; never re-run |
| product (1) | `photo round (…): did not progress: the photo tap opened no picker …` / `… a picker other than the system Photo Picker opened (<component>) …` (DocumentsUI, the GET_CONTENT alias or the Play services picker on API 33+) / `uCrop did not return a result …` / `the photo did not show within 40 s …` / `the photo saved at MapShell was gone after a cold restart` / `uCrop, Haven's own activity, was resumed but its window never took input focus …` | the photo trip broke on the shipped build — the picker not opening, the scoped Photo Picker promise broken on API 33+, uCrop stuck, a save slower than the product's worst case, or the photo not persisted | product |
| product (1) | `the app crashed (photo round …); NoClassDefFoundError: … AppCompatActivity` | uCrop could not load an androidx class the release build lacks (hnvn/flutter_image_cropper#573's shape) | fix the androidx dependencies in `haven/android/app/build.gradle.kts` |
| product (1) | `background sharing did not turn on through Settings > Location with notifications granted and the battery exemption read back` | the enable path failed with nothing to excuse it | product |
| harness (2) | `photo round (…): harness: the system picker was resumed but its window never took input focus …` | the system picker never became ready for input (`dumpsys input` named no picker window as focused); no input was sent to it | fix the harness for that system image; never re-run to green |
| harness (2) | `photo round (…): harness: no thumbnail selector matched the picker … (rids: …)` / `… uCrop's crop action was not found … (rids: …)` / `… an activity the picker rules do not know took the front … (<component>)` | a system image whose picker or uCrop the selectors do not know; the resource ids or the component it DOES have are listed | update the selectors in `photo-picker-lib.sh` (and the `ui-dump.py` self-test) for that image; never re-run to green |
| harness (2) | `harness precondition: background sharing did not turn on, and Android showed the battery or notification snack …` | the grants or the battery exemption did not take on this image | fix `photo_at_map`'s preconditions |
| harness (2) | `no leg reached MapShell, so the photo save under background sharing … went untested` | no upgrade source onboarded to the map (the baseline leg skipped, or v0.1.13 unusable on this API level or image) | restore the baseline leg; the release is blocked until it runs |
| harness (2) | `the job declares a device without Google Play services (LAUNCH_GATE_NO_GOOGLE=1) and booted one with them: its system image is not the AOSP one` | the API 34 job booted a Google image, so it no longer proves the de-Googled launch it is named for; no leg ran | restore its `target: default` and the SDK step's `34 default x86_64`; never re-run to green |
| harness (2) | `gallery (API …): the device refused a gallery fixture's push …` / `… the media store refused the gallery query …` / `… the media store answered but never listed both gallery fixtures …` | the device answered, but the seeding method did not work on that system image | fix `pp_seed_gallery` for that image; never re-run to green |
| infrastructure (3) | `emulator-5554 went offline (…)`, `the device locale is …`, `did not go offline within 30 s`, `no read of the activity manager's processes within 30 s showed none in an error state (last read: …), after <n> CLOSE_SYSTEM_DIALOGS broadcast(s)` (an "isn't responding" or "keeps stopping" error the boot raised before `hide_error_dialogs` was set, which the broadcast did not end), `input focus was on another app's "isn't responding" dialog … when its window closed`, `the device refused the tap on <key> (adb rc <n>): the input never reached Haven …` (or `the back key`), `adb reached no dump in the window after <action>: all <n> failed at adb itself …`, `gallery (API …): adb gave no answer …` / `… the media store had no shared storage attached within 60 s`, `pm grant … did not read back as granted`, `pm list packages named no package, so whether Google Play services is installed is unknown`, `no proof that the app came up: …` ending in `The device is struggling …`, `adb did not answer the read of the crash evidence at the end of the leg …` | nothing about the app is known | re-run the job |
| infrastructure (no rc: the `Build release APKs` step is red) | Gradle: `Could not resolve all artifacts for configuration 'classpath'` / `Could not find …` / `Received status code 429` | dependency resolution failed on this runner's egress before anything compiled | a 429/403/5xx: re-run the job; an in-job retry has never cleared this class (`scripts/ci/build_apk_with_retry.sh` header), a warm Gradle cache removes it. A `Could not find` searched only on `plugins.gradle.org` is the 404 variant the Maven Central fallback init script exists for (failure mode 6): check that this step installed it |
| product (1) | `no proof that the app came up: am start -W gave no answer within 60 s; its process: …; its furthest activity event: …; input focus …` (or `… answered 'Status: timeout'`, `… answered with an error`) | the candidate's launch never reported a drawn frame, and the reason says how far it got | product until shown otherwise; never re-run to green |
| upgrade source unusable (4) | any failure while the PREVIOUS release was running, with crash evidence of it | the release users would upgrade from is itself broken | add `<tag> android <reason>` to `scripts/ci/launch_gate_yanked_releases.txt` |
| upgrade source failed, cause unproven (4) | any failure while the PREVIOUS release was running, with no crash evidence | the release, the emulator or adb: this run cannot say which | do not yank it on this run alone; read how far it got in the reason line, and yank it only once the release itself is shown to be at fault |

`check_apk_loadable.sh` red without a launch red is the v0.1.14 ML Kit shape: a
class created by name only when a feature runs (then, a QR scan) — or `FAIL N1/N2/N3`: a native
library stored compressed, off a 16 KB boundary, or with a segment aligned
below 16 KB, which devices with 16 KB pages refuse to load (product: packaging
or NDK flags; the arm64 APK is never launched here). `launch-gate-previous-apk.sh`
reds before the emulator starts: rc 1 is a real upgrade break (certificates
differ, versionCode not above the previous release's); rc 2 is an input it
cannot vouch for (no eligible release, a sidecar mismatch, a yanked-list line
that is not `<vMAJOR.MINOR.PATCH> <android|ios|all> <reason>`).

## Failure mode 28 — a public-profile photo job is red

Three release gate jobs (`scripts/ci/check_ci_verdict.sh`): the API-level
scenario on Android (`E2E Android Lanes / lane (profile-android)`) and on iOS
(`E2E iOS (profile batch) / batch`), and the Android photo UI trip (`lane
(profile-android-ui)`). One re-run policy holds for all three: re-run a job only
when its logs attribute the failure to infrastructure — the photo UI job's verdict rc 3;
for the two API-level jobs, which print no verdict class, a red step outside
the drive (an image pull, a host server that never started, Gradle
resolution, the emulator or simulator boot) or a device lost mid-drive
(`emulator-5554 went offline`, the iOS batch's result `infra`, failure mode 35). A
harness red (rc 2) is fixed in the harness, never re-run to green. Any other
red is product and blocks the tag.

**`profile-android` / `ios-profile-sharing`** (the API-level scenario). The
primary is the Primal mimic (`tooling/e2e/local-blossom --profile primal`):
its log (`blossom-primary.log`) holds fixed phrases only — `upload: ok` and
`refused: <reason>` (`bad_b64` = a token not in padded standard base64,
`bad_id`/`bad_sig`, `expired`, `x_missing`/`x_mismatch`, `fault` = the
scenario's own injected 503). A step names what broke:

| Step | Red means |
|---|---|
| 3b `Bob's download must have FOLLOWED the 302 …` | the download refused or did not follow the redirect blossom.primal.net answers with: root cause B, a Primal-hosted photo never loading on another device |
| 6 fallback | a primary answering 503 kept the photo from publishing, or the next server was not tried, or the primary was asked more than once |
| 7 clock skew | an upload token whose expiration does not outlive a 90 s skew (the 60 s token of before) |
| 8 / 5 `one distinct kind-0 per edit` | a pass signed a new kind-0 for an edit already published |

A pass whose upload FAILS on every server is the Rust sync tests' to prove; no
device step provokes one.

**STEP 5 (blank retraction republish): a pool relay `never served a matching
kind-0`** (fixed 2026-12-14). The relays served no kind-0 at all after the
delete. The deletion's kind-5 names the kind-0 coordinate, and a relay that
applies it deletes every kind-0 of the account dated up to and including the
kind-5, then refuses those deleted events if offered again. The blank was
dated `now` and the kind-5, built after it, `now` too, so the kind-5 deleted
the blank: always, unless the previous kind-0 and the kind-5 fell in one second
(which floors the blank a second ahead). Seen in jobs 147904453783
(2026-12-09), 151225582807 and 151258316753 (2026-12-14), all `e2e_profile_ios`:
its relays are `tooling/e2e/local-relay` (`nostr-database`'s `MemoryDatabase`,
which applies the coordinate to kind 0). The Android lane's strfry: strfry's
source at master ignores an `a` tag outside kinds 30000–39999 (`src/events.cpp`,
`golpe.yaml`); the lane image's version was not checked. Now
`build_profile_retraction` dates the kind-5 a second before the blank, never
after the device clock (`the_blank_outlives_the_profiles_deletion_via_real_ffi`). The
failure line now names every pool member that did not serve the kind-0, with
`TestRelay`'s own diagnostic of what that relay holds: a red here again is
product.

**`profile-android-ui`** (`run-photo-ui-scenario.sh`). Read the
`::error::photo-ui rc <n>: …` line, then the echoed `--- photo sidecar ---`
block (`photo-sidecar.log`, uploaded on failure): one line per round,
`round=<n> act=<pick|cancel> picker=<selector> ucrop=<selector>
pause=<yes|no> grace=<cause> dwell=<s> focus=<s>` (a failed round:
`… failed class=<product|harness|infrastructure> focus=<s>`), then
`drive rc=… sidecar rc=…`. `focus` is how long the system picker took from
resumed to holding input focus: no input is sent to the picker or uCrop
before its window holds it (`dumpsys input`), because a key sent earlier is
dropped by the input dispatcher — the lane's first device run lost its cancel
BACK that way. System error dialogs are hidden before the first round, as in
the launch gate, so another process's "isn't responding" dialog cannot take
that focus; with none to show, Android kills a foreground app that stops
responding, so Haven's own ANR still fails the drive (product). A dialog the
boot decided before the setting applied is waited out first, as the launch
gate does (`pp_settle_errors`: no process the activity manager holds in an
error state, `CLOSE_SYSTEM_DIALOGS` sent while one is; job 137248796793 lost
its picker's 60 s to such a dialog).

| rc | Line | Meaning | Action |
|---|---|---|---|
| 1 | `round <n> (pick): … a picker other than the system Photo Picker … (<component>)` / `uCrop did not return a result` | the system trip broke: a KNOWN wrong picker (DocumentsUI, the GET_CONTENT alias, the Play services picker) on API 33+, or uCrop stuck | product |
| 1 | `the cancelled picker left the front but Haven did not resume …` / `uCrop, Haven's own activity, was resumed but its window never took input focus …` | the picker DID go after its BACK and Haven did not come back, or Haven's own crop screen never became ready | product |
| 1 | `the excursion grace expired though Haven was away for at most <s> s` | the grace that keeps the session through Haven's own photo trip ran out inside its own window. `<s>` runs from just before the thumbnail tap to MainActivity seen resumed, an upper bound on the excursion, so a slow runner cannot fake this | product (Area A's grace anchoring) |
| 1 | `the drive failed (rc 1), with the sidecar's <n> round(s) all played` | the Dart side failed after the sidecar did its part: read the drive log — `the photo save was refused after the crop` is root cause A, a lifecycle timeout names the sequence it saw | product |
| 1 | `the drive hung past HAVEN_DRIVE_TIMEOUT and was killed (rc 124\|137)` | the drive did not finish inside its bound | product unless the drive log shows the runner or the device stalled; then infrastructure |
| 2 | `harness: the system picker ignored the BACK sent while its window held input focus …` / `harness: the system picker was resumed but its window never took input focus …` | the system picker (MediaProvider's, not Haven's) never became ready for input, or ignored a BACK it was given while focused — AOSP's PhotoPickerActivity finishes on one BACK at its root, so this is a picker build behaving otherwise | fix the harness for that system image; never re-run to green |
| 2 | `MapShell never took its Android pause branch …` | background sharing was not on at the pause (or the C6 marker moved): root cause A's precondition was not exercised. The marker is read only after the round's grace marker was waited for, so `pause=no` beside a grace cause other than `none` means the capture held the grace marker and not the pause marker, which MapShell prints before it opens the grace: the marker's text or its place in `_onPaused` changed. `pause=no grace=none` is also what a capture more than the 10 s wait behind the app reads; the drive log holds the markers then | fix the scenario or the marker; never re-run to green |
| 2 | `harness: no thumbnail selector matched …(rids: …)` / `harness: an activity the picker rules do not know took the front … (<component>)` / `the marker sequence broke …` / `round <n>: run-as could not record the round on the device …` / `the drive passed but reported … round count` / `run-single-avd-scenario.sh refused its configuration (rc 2)` | the selectors or picker rules (a newer Photopicker module, say), the Dart↔sidecar protocol (the drive arms nothing, and prints no END, before the sidecar's `files/pp_recorded_<n>` exists, so a refused `run-as` holds it until its own bound), or the lane's configuration | fix the harness; never re-run to green |
| 2 | `gallery (API …): the device refused a gallery fixture's push …` / `… the media store refused the gallery query …` / `… the media store answered but never listed both gallery fixtures …` | the device answered, but the seeding method did not work on that system image | fix `pp_seed_gallery`; never re-run to green |
| 3 | `gallery (API …): adb gave no answer …` / `… the media store had no shared storage attached …` / `emulator-5554 did not come online …` / `hide_error_dialogs did not read back 1` / `no read of the activity manager's processes within 30 s showed none in an error state (last read: <whose> process held as …)` / `emulator-5554 was gone when the drive ended …` | infrastructure | re-run |

**`MapShell never took its Android pause branch` on a pick round recorded
`pause=no grace=resumed`** (fixed 2026-12-15). Run 49494517604 (job
152381878966): round 2's sidecar line read `pause=no grace=resumed`, yet the
drive log holds `[MapShell] pause: background handoff branch`, then
`[MapShell] handoff grace: ended by resumed` and `ROUND 2 — photo replaced`
after round 2's ARM. The sidecar read the pause marker once, as soon as it saw
MainActivity resumed, and only then waited up to 10 s for the grace marker;
both reach its capture (`/tmp/adb-logcat.log`) through `adb logcat`.
Established: MapShell prints the pause marker in the synchronous run of
`_onPaused` that opens the grace (`map_shell.dart`), and the grace marker
prints only while a grace is open (`system_activity_excursions.dart`), so a
capture that holds the grace marker holds the pause marker before it.
Inferred: the capture lagged the app on that runner (the drive log shows
frames of 1–4.6 s and `Background idle wait timed out`); its logcat artifact
was not read. The drive then armed round 3, which the stopped sidecar never
played, so it timed out after 465 s having seen only `inactive`: a consequence,
not a second failure. The sidecar now reads the pause marker after the grace
wait, so a capture up to that wait (10 s) late costs nothing and a round
without the marker is still rc 2 (self-test: `markers that reach the capture
after Haven is seen back still prove the pause`, and the same late delivery
with no pause marker). Residual: a capture more than 10 s late holds neither
marker when the wait ends and reads `pause=no grace=none`, as a round that
never paused does; the drive log tells the two apart.

A sidecar failure reds the job even when the drive passed. When the sidecar's
verdict is harness and the drive failed too, the line ends `; the drive also
failed — …`: read the drive log, because a failure the harness did not cause
(root cause A under a moved marker, say) is the product's. One residual: on the
device the 302 to the media host is an `http` hop the debug loopback exemption
admits; the release build's `https`-only hop is proven in-process
(`haven-core` redirect tests) and on no device. `HAVEN_E2E_NO_BACKGROUND`
is read only by `lib/main.dart`, which no integration target runs, so it is
inert on every Android integration lane; this job leaves it out for clarity,
and sets `kBackgroundSharingKey` itself so MapShell starts the foreground
service.

## Failure mode 27 — `launch-gate-ios` is red (or green with a notice)

`Simulator launch, relaunch and upgrade` (`.github/workflows/launch-gate-ios.yml`,
docs/LAUNCH_GATE.md) starts the production `main()` in the Release native
configuration on a simulator, offline. The Verdict step names the class; the
uploaded `launch-gate-ios-summary` holds only the summary the runner's
log-privacy gate vouched for and the workflow scanned again — never the
`.xcresult`, which carries UI hierarchies with the pseudonym.

| Class (rc) | Meaning | Action |
|---|---|---|
| product (1) | the app crashed (the summary's crash fields and frames come from `~/Library/Logs/DiagnosticReports/Runner*.ips`; every leg whose test started and failed first says whether the app was still running — with its process state in fixed words and its main thread's heaviest path when it was, or why `sample` gave none — then waits for a report and gives its fields, or says none arrived within the settle window, and last lists the simulator's termination records for the app, or why the log read gave none, so a stall reads as a blocked main thread and a vanished process as the terminator's namespace and reason), a CTA did not progress, the relaunch or the upgrade lost the saved name, the installed executable is not the candidate, or the log-privacy gate found a leak in the summary | product; reproduce with the same build commands as the workflow |
| misuse (2) | a runner argument is wrong, or `scripts/ci/launch_gate_yanked_releases.txt` is missing or has a line that is not `<vMAJOR.MINOR.PATCH> <android\|ios\|all> <reason>` | fix the list or the workflow |
| infrastructure (no rc: `Build the candidate simulator app` is red with `network failure on every one of 3 attempts`) | the config pass (`pod install` and its fetches) failed on a network-level cause — name resolution, connect, reset, timeout, a 5xx, or CocoaPods' trunk setup — in all three attempts on this runner | re-run the job. A red build step without that line failed for another reason, which is not retried (an earlier attempt may have been, with a `::warning::`) |
| infrastructure (3), no test case started | the XCUITest runner never began (a simulator launch/attach stall); one automatic retry runs only in this case | re-run the job |
| infrastructure (3), `the simulator could not launch its own Settings either` | the app's launch never came up, with its process there and no crash report, and the simulator then failed to launch Settings; no automatic retry, because a test case had started | re-run the job; if it repeats, the build may be taking the simulator down: read the leg's process state and `sample` notes |
| infrastructure (3), before the legs | the release list could not be read, the predecessor's download did not match its checksum, its ARB could not be fetched, the simulator would not install it, or the keychain could not be reset | re-run the job |
| infrastructure (3), egress | pf could not be armed (no enable token, the `com.apple/*` anchor is not evaluated) or a probe connected, before the first leg, around an opening or after the last leg; or an opening between legs was refused: after the uninstall the simulator would not list its apps, still listed a Haven build or still ran one, or the rules would not lift or reload | re-run; if it repeats, the runner image changed pf, `simctl listapps` or `pgrep` — the verdict line says which check refused (docs/LAUNCH_GATE.md "Offline") |
| upgrade source failed (4) | the previous release's or the baseline's simulator asset does not unpack to one simulator `Runner.app`, its ARB lacks a journey label, or it installs but does not onboard offline; or its launch never came up (`cause unproven`) | `cause unproven`, or any launch error without a crash report: re-run the job, and yank or re-pin nothing on that run alone. An unusable asset, a crash report, a failed journey, or the same failure again on the re-run: yank the previous release's tag for `ios` in `scripts/ci/launch_gate_yanked_releases.txt` with a reason, or re-pin `BASELINE_TAG` (docs/LAUNCH_GATE.md "The baseline") |
| RunnerTests (`Report the app's XCTest bundle` is red) | the report's `RunnerTests: build <outcome>, run <outcome>, …` line says which step did not succeed: a build that failed shows its `: error:` lines, one killed at its 35-minute cap whatever it printed before; a run that failed shows each case, and one killed at its 10-minute cap ends on a case that started and never passed or failed | a failed case or a compile error is product; a cap reached is a budget to re-measure from the step durations (docs/LAUNCH_GATE.md "The app's XCTest bundle"), never a retry |
| cancelled (no rc: `Launch the candidate offline` is `cancelled`, the runner's `The operation was canceled.`) | the runner lost the job inside the pf block, not a verdict (failure mode 31) | nothing re-runs it by itself; follow failure mode 31 |
| no predecessor (5, job GREEN with a `::notice::`) | no eligible release carries `app-ios-simulator.zip` and its `.sha256` yet | expected until the first release that attaches them; the fresh and relaunch legs still ran |

Reading a product line: a wait that timed out or met a wrong screen ends
`on screen: keys [<ARB keys>], <no element | no labelled element | labelled
elements>; app <state>`. An empty key list with no labelled element and the
app `runningForeground` means the process is in front and no text was drawn
(the launch screen before Flutter's first frame, or a frame with none). A key
list names the screen it
reached instead (`onboardingFinishSetupError` at a relaunch: the held error
came back; `commonSettings`: the map). `restored name differs: the field is
empty` or `not empty` follows the `LAUNCH-GATE-RESTORE <word>` line that names
the miss (`LATE`, `EMPTY`, `REPLACED`, `UNCHANGED`; docs/LAUNCH_GATE.md "The
legs").

A leg can also fail inside XCTest's own `app.launch()`, before any journey
assertion: `Application 'com.oblivioustech.haven' does not have a process ID`
or `Timed out attempting to launch app`. It has been seen in the fresh, the
upgrade-source, the baseline-source (the released builds) and the upgrade leg.
With no crash report and the app's process still there, the runner asks the
simulator to launch its own Settings: if that fails or hangs the class is
infrastructure (3); if it works the class stays product (1), or rc 4 for a
source, and the verdict line says `cause unproven`: re-run the job once, and yank
or re-pin nothing on that run alone. The same failure on the re-run is the
build's, the candidate's included (docs/LAUNCH_GATE.md "A launch that never came
up"). The leg's notes say what happened to each read: `sample was still
running after 25 s`, `sample exited <status>` or `sample wrote nothing`, and
`the simulator's log was still being read after 25 s` or `the simulator's log
read exited <status>`. Both reads still running at their bound point at the
simulator host rather than the app, which is a hint and changes no class. The
likely cause is a host still busy with the simulator's boot, so the legs start
only after the RunnerTests build has given it time (docs/LAUNCH_GATE.md "A
launch that never came up"); `leg <leg>: host load before <test>: …` says how
busy it was. A failure at a load below about 100 speaks against that cause.

## Failure mode 28 — the `relay-management` row's status target is red

The last runner invocation of the lane's `Drive` step
drives `integration_test/relay_management_status_test.dart` alone (its own 27m
drive bound, evidence under `relay-mgmt-logs/status/`). It runs whatever the
four customization targets before it ended on, and the step is red if either
invocation was. It runs the real app against R1, R2 and the `haven-fault-relay`
processes
(`tooling/e2e/local-relay/src/fault.rs`), named by `HAVEN_E2E_FAULT_RELAYS` as
`<role>=<mode>@<port>` on host loopback, which the emulator dials at
`10.0.2.2`:

| Role | Mode | What the page must end on |
|---|---|---|
| `green`, `lookup` | `store` — keeps and serves what it is sent | current; `lookup` is never offered a kind 30443 |
| `refuse` | answers every event `OK false "blocked: …"`, keeps none | refused |
| `drop` | swallows every event (no `OK`), keeps none | unconfirmed, after rendering publishing for the 6 s `OK` wait |
| `stall` | swallows every frame, so no `REQ` ends and no event is answered | no answer, after rendering checking for the 10 s `REQ` wait; never current. It took the connection, so it is offered every kind it lacks (kinds 10050, 10002, 30443), keeps none, and only its `OK` could make it current (L1: `haven-core/tests/relay_management_e2e.rs` `a_relay_that_never_ends_its_req_is_offered_and_reads_current_only_on_its_ok`) |
| `hole` | accepts TCP, never completes the handshake | no answer; no frame can reach it |
| `closed` | nothing listens (the runner checks the port is free) | no answer; no frame can reach it |

Haven skips only a relay proven current; every other relay it reaches is
offered what it lacks. So the test expects no new offer only of relays proven
current (`green` after its removal from the inbox list, the removal scrub
aside, and `green` and `lookup` across the relaunch), and at least one of each
kind for `refuse`, `drop` and `stall`.

Every relay dropped from the inbox list, by the removal (D) or the restore
(E), is sent one NIP-09 kind 5 naming the last inbox list Haven published and
its coordinate. The deletion is built before the smaller list is republished,
so it names the old list, and its build floors the new list's date after its
own, so a relay holding both keeps the new list; it is delivered without
holding the edit, which republishes at once, and the relay is disconnected
once that delivery settles unless either list then holds it or it is a lookup
relay (every relay D and E drop stays on the KeyPackage list, so none is, and
none is a lookup relay). Each step's wire evidence includes the end of
that delivery (`droppedRelaysRetired`), so the counts below are final when
read. `green` (D) keeps exactly one deletion and serves no inbox list, and
is offered it one to three times (once, unless its `OK` outruns the pool's
wait and the ladder asks again); R2 (E) keeps exactly one deletion and
serves no inbox list; `refuse`,
`drop` and `stall` (E) are offered it one to three times: an attempt whose
send outlasts its 10 s bound is retried even though R2 took the event, and
whether the pool's own 10 s wait for a silent relay's `OK` ends first is a
race. A relay the edit kept, `lookup` and R1, is sent no deletion. At D and
E, `wire evidence seen: false` can also mean the dropped relay still serves
the old inbox list (the scrub was not sent, or the relay ignored it), or that
the scrub's delivery had not ended: its ladder is at most 49 s, inside the
step's settle bound.

The test reads each fault relay over its own socket with control verbs
(`HAVEN_FAULT_OFFERS`: events offered per kind, the app's sockets only;
`HAVEN_FAULT_KEPT`: the store; `HAVEN_FAULT_MODE`, `HAVEN_FAULT_WIPE`), never
from a log: each fault relay's log (`haven-fault-relay-<role>.<target>.log`) is
a fixed startup block and nothing else.

Reading a red:

- `[<step>] the board did not settle within 156s (wire evidence seen: …;
  board: …)` lists every row as `<role> <kind>=<state>`. `wire evidence seen:
  false` means the step's list never reached the lookup relay (the pass never
  ran or never offered); a row still `checking`/`publishing` names the relay
  whose bound was not met; a row `unknown` is a relay the test did not add.
- `the page never rendered <state>` — the board reached a state the page never
  drew, or never reached it; the step lines before it say which.
- `fault relay <role> …` — the test's control socket to that relay could not
  be opened, closed, or did not answer a verb within 15 s (after which that
  socket is retired, so a late reply cannot answer a later verb).
- `the stopped app still held the session after 104s` — at the relaunch, the
  first app's database session (Security Rule 14) was still registered after
  the pass running and the one queued behind it could have returned; the
  second app would have failed to open it.
- `fault relay(s) <roles> did not report listening` in the runner — the
  binary was not built (`Build the fault relay`) or its port was taken.
- Steps A–E and C are the launch, the adds (healthy first, the slow relays
  last), the removal of `green` from the inbox list, the inbox restore, and a
  relaunch. Each waits at most one settle bound (three maintenance passes of
  at most 52 s each). The relaunch first waits for no pass to be running,
  then for the session registry to read the database free, each at most two
  passes.

## Failure mode 29 — a core lane's `app-egress-verdict` is red

`tooling/e2e/ci/app-egress-gate.sh` counts, inside the guest, every packet
sent by an app UID that no package held when it armed (the app's, across
`flutter drive`'s reinstalls), and allows only guest loopback and TCP to
`10.0.2.2` on the ports of the lane's own `HAVEN_E2E_*` endpoints. It rejects
nothing: the drive runs exactly as without it. The drive step's own result is
the product's; this oracle is the egress verdict alone. `Finish the lane` runs
it with the wire oracles, each whatever the others said, and the diagnostics
and the scan after them, so a red verdict skips no proof (the gate's self-test
pins that order). Read its line and the job summary:

| rc | Line starts | Means | Do |
|---|---|---|---|
| 1 | `app egress: the app sent N packet(s) to destinations outside the lane's own endpoints: v4 tcp/443 3, …` | the app (or code in its process) reached something other than the lane's relays and loopback — a product finding | no destination is recorded (Rule 15). Reproduce with the same build and read the guest's own logs for what dialled; the family and port class narrow it (`tcp/443` a wss or https dial, `udp/53` a lookup the app made itself, `udp/123` NTP) |
| 3 | `app egress check could not be installed or read: …` (an arm that failed also printed `[app-egress] ERROR: the app egress check could not be installed: …` in the drive step, which ran on) | the gate could not prove anything: `adb root` refused or adbd not back as root, no `-m owner` match, a chain or rule set refused, a counter unreadable or not balancing, the jump no longer first in OUTPUT, a package other than the app on a judged UID, the guest's package list refused (the reason gives `pm`'s exit code and a fixed phrase or an exception's class, never the rest of what it said), no allowed packet counted at all; or no verdict written, which says which: `the gate was never armed: the drive step did not start` (an earlier step failed, so the job is already red for that) or `the gate armed, but the drive step ended before the counters were read` (its deadline, a cancelled step) | infrastructure, not the app: the reason names which. If it repeats, the image changed one of the assumptions in the script's header ("Platform") |
| 2 | `[app-egress] ERROR: …` in the drive step | a lane endpoint (or any element of a comma-separated list of them) is not a URL on the host alias or loopback, has no port, or there is none; or `collect` ran without the drive's rc | a workflow edit broke the lane's config |

**`the guest's package list could not be read`** was seen once (`core-live`, run
52781931728, attempt 1, 2026-12-30): `pm list packages` refused eight seconds
after the emulator reported its boot, and the app installed normally a second
later. The cause is not known, because the gate then dropped what `pm` said. It
keeps it since: `no package service` means Android's system server was away.

What it cannot see is listed in the script's header: lookups netd makes on the
app's behalf (the connection to the address they return is counted), UIDs the
app hands work to, and a send the kernel refuses for want of a route.

## Failure mode 30 — iOS `IOS-SIM-INFRA` / `IOS-SIM-UNREAD` / `IOS-SIM-LOST`

The B7 auth-tier, B4 real-GPS and background-publish lanes build on the host
and then install on the simulator `boot-ios-sim.sh` booted. Twice the simulator
died during that first build, before any app had run on it (jobs 148051403237
and 141021681153): the install failed with CoreSimulator error 405, "current
state: Shutdown", and both attempts were spent on a device that was gone.
`tooling/e2e/ci/ios-sim-lib.sh`'s checkpoint now runs between each build and
its install. The iOS launch gate makes the same checkpoint between its
RunnerTests build and its legs, since job 162649235472 (2026-12-29) found its
simulator dead after that build and spent both attempts on "the simulator is not
booted":

| Line | Means | Do |
|---|---|---|
| `::warning::IOS-SIM-INFRA: the simulator was '<state>' at the lane's first checkpoint … and was booted again` | the lane's first checkpoint found it dead before any app of the lane ran, and the one re-boot it gets succeeded (each step bounded, 300 s in all, priced into the lanes' overhead); the lane went on | nothing; the `service restarted since boot` and `host memory free` fields are the evidence if it recurs |
| `::error::IOS-SIM-INFRA: … did not boot again within …` or `… one re-boot was already spent` or `… is no longer listed by CoreSimulator`, rc 3 | the re-boot failed, the one re-boot was already used, or the device is gone | infrastructure: a human re-runs the job, which gets a fresh runner. Attempt 2 is refused (the wrapper's exit trap records the failure) |
| `::warning::IOS-SIM-UNREAD: the simulator's state could not be read …` | `simctl list` did not answer within 20 s, or answered in a shape that did not parse | nothing is judged and the lane goes on; if the device really is gone, the install fails on its own, as before this check existed |
| `::error::IOS-SIM-LOST: the simulator is '<state>', not Booted …`, rc 1 | a later checkpoint (B7's second tier, or attempt 2) found it dead after an app may have run on it | treat it as a product failure first: an app that kills its own simulator is never re-booted into a green. Read the previous drive's transcript |

In a batch (failure mode 35) a lane has its own first checkpoint, before its
reset, and B7, B4 and the background-publish legs have another after it, for
their own build. So the re-boot line can appear twice in one lane.
`IOS-SIM-LOST` still means that an app may have run since a checkpoint handed
the simulator over, but not always this lane's: if the state could not be read
at the end of the lane before (`IOS-SIM-UNREAD`), a loss shows at this lane's
first checkpoint, before its reset. This lane is then `infra`, and the lane
before is the one to look at.

A drive that fails also prints `iOS E2E — the simulator after the failed drive:
<state>` (`run-ios-sim-scenario.sh`). It is evidence only and decides nothing.

Since the same change, these three lanes keep their own verdict: a failure
their wrapper finds after the drive (B7's tier discrimination, B4's proof
marker, the background-publish wire probe's `WIRE_LEAK`) is recorded
non-retryable by the wrapper's exit trap, so attempt 2 refuses it instead of
re-rolling it. That includes an attempt `nick-fields/retry` killed at its
timeout: its SIGTERM becomes exit 143 through the wrapper's TERM trap, and an
attempt that ended before it could record (the next one starts 10 s after the
kill, without waiting) is refused by the running mark its gate left. Only the
launch/attach stall `ios-flake-lib.sh` admits is still retried.

## Failure mode 31 — a lane inside a host-wide egress block ends `cancelled`, no verdict

**Symptom.** The step that holds the runner host offline is `cancelled`, not
failed. The steps affected are the iOS gate's `Launch the candidate offline`,
the Android gates' `Run the launch gate on the emulator`, the other emulator
steps that run `setup-network-guard.sh install`, and the `Drive` step of each
`tooling/e2e/lanes.json` row with `egress-guard`. The job shows the
runner's `##[error]The operation was canceled.` and no rc. Nothing else in the
run was cancelled, and the run may conclude `cancelled` or `failure`.

The iOS gate has a second form: the job ends `failure`, with no log and the
annotation "the hosted runner lost communication with the server". That is
failure mode 10, and the automatic re-run below never takes it.

**Cause.** The runner agent shares the host the block covers. A starved
job-lock renewal makes the listener abandon the job. The mechanism, what was
measured (19 jobs from 2026-11-16 on) and what is still unproven are in
docs/LAUNCH_GATE.md, "When the runner loses the job inside the egress block".

**What to do.**

* Nothing re-runs such a job by itself: it stays red until a person re-runs it
  (owner decision D7, docs/CI_RESTRUCTURE_PLAN.md §7).
* First tell it from a cancelled run and from a job that ran out its cap:
  docs/LAUNCH_GATE.md, "Telling such a loss apart".
* If a newer run for the same ref exists, read that run instead. Re-running
  this one would join the newer run's concurrency group and cancel it.

## Failure mode 32 — B1 step 2b: the first background cycle was left to the watchdog

**Symptom.** Lane `fgs-publish`, oracle step (2b), one of:

```
FAIL: the cycle the pause prompted declined to open the released session
(reclaim declined: main isolate alive), and the session was acquired only by a
later cycle N s after the pause: the prompt met the session still held. A product
defect, never infrastructure.
```

```
FAIL: no cycle was prompted: MapShell never reported the released session free
('[MapShell] handoff: session free=true' absent), so the session was acquired only by
a later cycle N s after the pause. A product defect, never infrastructure.
```

**What it means.** A pause releases the UI isolate's MLS handle, but a call already
sent on that handle keeps the Rule-14 guard until it returns. MapShell therefore asks
the registry to report the session free (`NostrCircleService.untilSessionReleased`,
waiting at most `kHandoffReleaseWait`, one `kBackgroundRepeatInterval`), logs
`[MapShell] handoff: session free=<bool>`, and only on `true` sends the paused signal
that starts the service's first cycle (`trigger=paused-signal`). Either verdict means
the first background publish waited for the 72 s watchdog instead.

* **DECLINED**: the signal was sent and its cycle still found the guard held. The
  wait answered free while something held the session, or something opened it again
  between the answer and the cycle. Start at `_promptWhenSessionFree` in
  `map_shell.dart` and at what ran in the UI isolate between the release and the
  `cycle trigger=paused-signal` line.
* **UNPROMPTED**: MapShell logged `free=false` or nothing. `free=false` means the wait
  ran out or failed: look for a call that outlived the bound. No line at all means
  the pause was superseded during the wait (look for a resume in the capture), the
  process ended during it (a detach), or the hand-off was declined
  (`announce:false`), which steps (1) and (2) report on their own.

Never re-run either to green. Neither is reported when the service took the session at
`onStart` (nothing to acquire after the pause), or when the prompted cycle was dropped
because a cycle was already running and that cycle took the session; the verdicts are
pinned by `--self-test` fixture `(98)`. Step (7)'s cadence failure on a window with one
publish adds a note when the hold ran less than one `kLocationPublishMaxInterval` past
that publish; the drive anchors the hold on `[b1] FIRST_BACKGROUND_CYCLE t+Ns`, so read
that line first.

## Failure mode 33 — resume lane W and K: `the … job is not registered.`, or K: `no catch-up run reached its Dart …`

### Leg W

**Symptom.** `E2E Android Lanes / lane (resume-stop)`, leg W:

```
[W] reopened: the user's start, both latches clear.
RESUME-LANE-FAIL: W: the catch-up's job is not registered.
```

The watchdog's job was still registered; the catch-up's was not. Seen in run
49440033904, 4.8 s after `reopened`. In the three passing runs compared, the
next visible line, `guest clock moved…`, came 0.8–1.9 s later than that, and it
is printed after `expect_jobs`, a new capture and the clock reads, so those
runs reached the read itself at most that much later. Seen earlier in run
49080125421, after which W was made to wait for the watchdog's first run only.

**Established.** The read is `expect_jobs W 1 1`, right after Task Manager's
Stop, and the same job passed on six other runs. The job aborted at that read,
and its logcat is not in the job log. A scheduled job that is missing can only
mean fewer background runs, the safe direction for the user's Stop, so no
product defect was found.

**Inferred, not proven from logs** (the leg's logcat was not in the job log
and its artifact could not be fetched). In W the network is on at the reopen,
so the catch-up's first run, due at once, runs in the app's process, and
WorkManager registers its job again only when that run ends. W then turned the
network off and stopped the app without waiting for that run, so the Stop (or
the network's constraint stop) could land between the run and the
re-registration. Leg F waits for both first runs for a related reason (run
49191000605: a job dispatched while a force stop was in flight cleared the
stopped state), not the same mechanism; C avoids the race by turning the
network off before its start.

**From source, on the JobScheduler paths read** (AOSP `android14-release`
`JobSchedulerService`; the ActivityManager side of `cmd activity stop-app` was
not read). A job running at Task Manager's Stop is marked `USER_UI_STOP` and,
when the process dies, rescheduled under the same id with the job's own
initial backoff; it is dropped only if `isUserVisibleJob`, which WorkManager's
jobs are not. A job not running is demoted and taken out of the pending queue,
not cancelled (`notePendingUserRequestedAppStopInternal`). That both jobs
survive the Stop is shown by W's own read: `expect_jobs W 1 1` passed on the
six other runs. So a job missing at W's read comes, as far as read, from
WorkManager's own end-of-run window (K's S1); a network-off constraint stop
that ends a run is one such window, not a separate cause. That it happened
stays inferred. The wait below lets the first runs end, and their jobs come
back, before the Stop.

**What the lane does now.** W waits for both first runs
(`wait_for_start_runs_over W`: both jobs held again past the reopen plus
`REARM_MIN_SECS`) before its Stop. `expect_jobs` reads the job dump once and
judges both jobs from it; a read that failed or holds no `Registered N jobs:`
list fails as `the job list could not be read`, never as a job absent; and a
mismatch prints Haven's job lines from that dump (`job <id>`, its
constraints and run time) and shows the leg's capture through the log-privacy
gate.

**If it recurs**, read the job lines `expect_jobs` printed (which job is
absent, and the other's constraints and run time), then `logcat.w.log`'s
context lines in the job log. The only W capture that has reached a job log
(run 49134578180) carried the `[CatchupWorker]` Dart lines and the Stop's
process death (`ActivityTaskManager: Force removing ActivityRecord{… haven …}:
app died`): a `[CatchupWorker] wake:` line a few seconds before that death
says a catch-up run was in flight or had just ended at the Stop. It carried
not one `WM-` line, although the context filter selects them, and the
catch-up's job survived that Stop. Why WorkManager's own lines are missing
from a reopened process's capture is unknown, so their absence proves nothing
about a re-registration. Unverified: a `Could not create Worker` with no
`[CatchupWorker]` line would be `CatchupStopGate` declining the run, which
happens when the verdict it reads is not NONE, and latches that verdict and
cancels both works in the same run.

### Leg K

**Symptom.** The same job, leg K, on a branch based on main before this
entry's W fix (run 49509346722, job 152431208133):

```
[K] PASS: system start, published, no notice.
[K] guest clock moved 1860s ahead for the catch-up's run.
RESUME-LANE-FAIL: K: the resume watchdog's job is not registered.
```

**Established from the job logs.** There is no `[K] force-run round` line: the
control's two markers were already in `logcat.k.log` when `force_run_job` first
checked, so the jobs were read within 0.6 s of the clock move, under a second
after the restarted service was seen publishing. In the two runs compared,
#150's head and main `bf3fb5e3`, K forced one round, and its PASS, printed just
after the read, came about 4.4 s after the move. `logcat.k.log` starts before
the kill, so the run that printed the markers may have been setup's first run,
in the killed process, or one in the restarted process; that capture is not in
the job log. In ten runs of this job (49080125421, 49134578180, 49141388260,
49413622180, 49427145490, 49440033904, 49444997826, 49471762279, 49485451916
and this one), among the last lines of the setup drive's transcript, its task
start registers the watchdog as job 0 and the catch-up as job 1 and WorkManager
starts both first runs; K's kill follows a few adb calls later. In the nine
that forced K's round, the catch-up was job 3 in six, job 2 in two and job 1 in
one (49440033904). In run 49141388260's C the catch-up came back under a new
id after each of 30 forced rounds. Runs that execute do the same: `Worker
result SUCCESS`, `… executed on JobScheduler`, `WM-GreedyScheduler: Cancelling
work ID`, then `WM-SystemJobScheduler: Scheduling work ID … Job ID <new>`, for
the watchdog (job 1 to 2) and the catch-up (0 to 3) in run 49494517604 and the
catch-up (0 to 1) in run 49144431863 (job 151258316741), both the profile UI
lane. In run 49440033904 K's round found the catch-up still job 1 about 86 s
after K began, and the run it forced printed the control's markers within
4.6 s, so no catch-up run had reached its Dart since K's capture began.

**S1, a run's end leaves a gap, from the job logs.** In the lines above, a
run's end takes the work's job out of the list until the work is scheduled
again. The id it comes back under is sometimes new and sometimes the same,
both seen on 2.11.2: new in the runs above, and the same in run 49546436401's
K, where the forced catch-up's run ended (`Worker result SUCCESS`, `… executed
on JobScheduler`) and was scheduled again as `Job ID 3`, its old id, while in
the same pass the watchdog ran in the app's process and was scheduled as
`Job ID 4`, an id no earlier line of the run shows. No
`WM-SystemJobScheduler: Cancelling work ID …, Job ID N` line
appears in either kind of log. Why the id differs is not established for
2.11.2, whose own sources were not read. On `androidx-main`,
`SystemJobScheduler.cancel` drops the work's `SystemIdInfo` only when it finds
a pending JobScheduler job for the work, and prints that line when it does;
`SystemJobInfoConverter` builds a periodic work's job as a one-shot
(`setMinimumLatency`), and AOSP `android14-release`'s `onJobCompletedLocked`
stops tracking a completed job that is not periodic and asked for no
reschedule (WorkManager's success: `reschedule = false`). By that source the id
would be kept exactly when JobScheduler had already dropped the finished job,
but the 2.11.2 logs with a new id lack the line that source's cancel prints
when it finds the job. Either way the id tells nothing about whether a run has
ended. What the dump does say is each registered job's own queued and running
state: AOSP `android14-release` `JobSchedulerService.dump` prints, on the job's
`Ready:` line, `!pending=` (`!mPendingJobQueue.contains(job)`) and `!active=`
(`!mConcurrencyManager.isJobRunningLocked(job)`, which is
`mRunningJobs.contains(job)`). That the dispatch ends (`jobFinished`) before
the reschedule is the order the lines show, not one the source read
guarantees. A run that `GreedyScheduler` starts in the app's process also ends
with the work scheduled again (run 49546436401's watchdog, as `Job ID 4`),
with no `jobFinished` involved.

**From source.** Read from androidx `androidx-main` work-runtime; the app
then resolved 2.11.2, whose own sources were
not read, so where the two could differ the job logs above are the evidence.
JobScheduler from AOSP `android14-release`.

- *S2, the kill leaves no gap.* A SIGKILL while a job runs:
  `JobServiceContext.onServiceDisconnected` →
  `closeAndCleanupJobLocked(reschedule=true)` →
  `getRescheduleJobForFailureLocked` keeps the job under the same id. It is due
  now while the job has no counted failures and this is its first or second
  system stop (backoff attempts are failures plus system stops over three,
  rounded down). WorkManager starts on demand
  in the restarted process (the manifest removes `WorkManagerInitializer`),
  and `ForceStopRunnable.cleanUp()` sets RUNNING work back to ENQUEUED and
  schedules it again under the same `SystemIdInfo` id, replacing the job in
  place; a job replaced while it is executing has that dispatch stopped, and
  that dispatch's end then opens S1's gap.
- *S4, the clock move starts runs, indirectly.* Moving the wall clock changes
  no registration by itself: JobScheduler's delays count elapsed realtime, and
  neither Haven's manifest nor its plugins' declares a `TIME_SET` receiver.
  On `androidx-main`, WorkManager's manifest declares none either
  (`RescheduleReceiver`, disabled by default, filters only `BOOT_COMPLETED`);
  2.11.2's was not read. But
  `GreedyScheduler` and `WorkerWrapper` judge whether a run is due by the wall
  clock. After K's 1860 s move, any `Schedulers.schedule` pass, such as the
  one at the end of a catch-up run, hands `GreedyScheduler` the watchdog, now
  due, and it runs in the app's process at once, while its JobScheduler job
  still shows `earliest=+` about 13 minutes out; that run's end then opens
  S1's gap.

**From the product code and WorkManager's API documentation.** *S3, the
arming left no gap.* When these runs were read, both jobs were armed at every
task start with `KEEP` (`ResumeWatchdog.arm`; `_registerCatchupTask`, which
the workmanager plugin maps to `ExistingPeriodicWorkPolicy.KEEP`), which leaves
pending work as it is. Since 2026-12-24 both arm with `UPDATE` (read in
2.11.2's `WorkerUpdater.kt`): work running in the app's process is left to
finish, the update applying from its next run; otherwise the arm cancels the
work's job and schedules it again under the next generation, so under a new
`SystemIdInfo` and job id, from the same next run. `KEEP` left for good a job
that a kill between WorkManager's two scheduling transactions had lost (CI run
51654857302: the work enqueued and marked scheduled, with no `SystemIdInfo` and
no job, which neither `reconcileJobs` nor `ForceStopRunnable` repairs); the
arm now registers it again (`ResumeWatchdogArmTest.kt`). The arm itself opens
a gap of one serial-executor task between that cancel and that schedule; a
kill inside it leaves the same orphan, which the next task start's arm
registers again.

**Inferred, not proven.** That S4 is what happened in run 49509346722: a
catch-up run (setup's, or one in the restarted process) ended after the move,
the watchdog then ran in-process, and the read fell in its gap. A failed read
is not ruled out either: main's check reported one as "not registered". That
the job run 49440033904 found still job 1 was a run S2 left owed, due now. A
missing job is the safe direction for the user's Stop; no product defect is
indicated.

**A second symptom, from the id.** The first version of the wait below also
refused the job a round had forced until it was back under another id. Run
49546436401 failed K on that criterion alone:

```
[K] force-run round 1: job 3
RESUME-LANE-FAIL: K: after 90s, the catch-up's job (job 3) is the one forced, not yet registered again under a new id.
```

Its job lines at the deadline show both jobs registered, each with
`earliest=+13m27s…` and `Ready: false (… !pending=true !active=true …)`, and
its capture shows the forced run ended and the catch-up scheduled again as
`Job ID 3` (S1). The product state was what K requires; the criterion was
wrong.

**What the lane does now.** K's verdict on the jobs is one polled wait,
`wait_for_jobs_held K`, in place of `expect_jobs K 1 1`, with no job read after
it: it passes on the first dump in which each job is registered once, neither
queued nor running by its own `Ready:` line (`!pending=true` and
`!active=true`), and held to run later (`earliest=+`), whatever its id. A forced
run's job keeps its future `earliest` while it runs (`cmd jobscheduler run -f`
overrides the constraints and leaves the run time, AOSP `android14-release`
`executeRunCommand`), so the `Ready:` fields, not the id, keep the wait from
passing on a job whose run is still queued or in flight. A job whose
`Ready:` line is absent or lacks either field is never accepted: the wait polls
on and fails at its deadline saying its queued or running state could not be
read. A job that never comes back fails K at the deadline, with the last
dump's verdict, Haven's job lines from it and `logcat.k.log` through the gate;
a dump that failed or holds no job list fails as `the job list could not be
read`, never as a job absent. A dump in S1's gap, or one showing a job queued,
running or due now, does not pass, so the wait polls again; a dump taken while
S4 runs the watchdog in-process still shows its job held and not active (by
`androidx-main`'s source that run is `GreedyScheduler`'s, not a JobScheduler
dispatch), which is what the list holds at that read, and nothing reads the
list after it. A job registered once, neither
queued nor running, but not held to run later is run (`run_job`) on each pass
that finds it so, since an owed run can sit undispatched past the wait (run
49440033904 above); forcing a run already owed changes nothing K proves, and
the success condition stays "held", which shows the job came back after its
run. A missing, duplicated, queued, running or unreadable job is never run.
The control still needs both markers, from whichever run printed them. The
wait adds 132 s to the job's worst case (8655 s to 8787 s), within its
147-minute deadline.

**If it recurs**, the message names the job and what the last dump showed:
missing, queued or running, its state unreadable, or not held to run later.
`Ready:`'s fields are read from AOSP `android14-release` source only; an image
that prints the line otherwise reads as unreadable, never as held.

### Leg K: no catch-up job for the whole control (S5)

**Symptom.** Main's K, runs 50846762331 (job 156942876384) and 51880956028
(job 160417619638, PR #208):

```
[K] guest clock moved 1860s ahead for the catch-up's run.
[K] force-run round 1: job <rescheduling>
… 30 rounds, every one <rescheduling> …
RESUME-LANE-FAIL: K: no catch-up run reached its Dart through the CI dispatcher within 120s; W's and C's "no catch-up Dart" could not fail.
```

`<rescheduling>` is `job_id 1` finding no constrained job of Haven's in
`dumpsys jobscheduler`. In both runs it found none in any of the 30 dumps,
each read in well under a second (rounds 4.07 s apart against
`FORCE_RUN_ROUND_SECS=4`), so this is not S1's gap of tens of milliseconds:
the catch-up had no job at all. Since K's current verdict (6c1e19fb,
2026-12-15) the job completed 86 times: 83 passed, one failed on
infrastructure (the strfry pull, run 49890861026) and these two on this.

**Established from the captures** (run 51880956028's artifact; four passing
runs' artifacts, 51818299850, 51817294543, 51764249926 and 51764246546, for
comparison). Setup's drive ends just after its task start, which arms both
works; WorkManager starts both first runs at once, and the catch-up's
(`Starting work for dev.fluttercommunity.workmanager.BackgroundWorker`) came
2.3–2.9 s before K's SIGKILL in all five runs, about as long as such a run
takes (K's forced runs: 0.6–2.9 s from `Starting work` to `Worker result`).
In the passing runs the catch-up's job was there at K's first round, in two
(51818299850, 51817294543) under an id other than setup's, so there its first
run had ended and its job had come back before the kill. In the failing run
the restarted process's WorkManager logged `Performing cleanup operations.`
and then nothing of its own:
neither `Found unfinished work, scheduling it.` (a run killed while RUNNING)
nor `Reconciling jobs` (a work whose `SystemIdInfo` has no JobScheduler job),
and after it only `UnfinishedWorkListener`'s `Skipping component enablement
for …RescheduleReceiver`: no `WM-` line through the clock move and all 30
forced rounds. Run 50846762331's job log shows the same in the capture's
context lines, which select those tags (`LEG_CONTEXT_RE`); its artifact could
not be fetched.

**From source** (androidx `work-runtime` 2.11.2's own sources jar, the version
the app then resolved; 2.12.0's keeps this order for a work not yet
scheduled again). *S5, a kill in S1's gap can
orphan the work.* A finished run's end, `Schedulers.registerRescheduling`,
first cancels the work in every scheduler — `SystemJobScheduler.cancel` drops
its JobScheduler job and, when it found one, its `SystemIdInfo` — then calls
`Schedulers.schedule`, which commits `schedule_requested_at` in one
transaction and only then has `SystemJobScheduler.schedule` insert a new
`SystemIdInfo` and register the job, in another. A SIGKILL between the
cancel and that second commit leaves the work ENQUEUED with no job and no
`SystemIdInfo`. In the restarted process `ForceStopRunnable.cleanUp()` cannot
see it: `reconcileJobs` checks only works that have a `SystemIdInfo`, and
`getRunningWork` only RUNNING ones; the task start's `KEEP` re-arm
(`EnqueueRunnable.addToDatabase` returns false for ENQUEUED work) schedules
nothing. The work gets a job again only at a later `Schedulers.schedule`
pass in a live process (any other run's end: `GreedyScheduler` then tracks it
in that process, and `SystemJobScheduler` registers it only if
`schedule_requested_at` was not yet committed) or at a full reschedule
(`ForceStopRunnable`'s `rescheduleEligibleWork`: a `REASON_USER_REQUESTED`
exit record newer than the last it saw, as a force stop or Task Manager's
Stop leaves, or a database migration that asks for one).

**Inferred, not proven.** That both failing runs' kills landed in S5's
window of the catch-up's first run in setup: the captures show the
precondition (the run due to end just then) and the consequence (no job, no
reconcile line), not the instant itself, which fell between setup's capture and
K's. No dump of the failing runs shows the job list; from this fix on, a
forced run that never has its effect fails with Haven's job lines from one
last dump.

**Product residual, for the owner.** S5 is not the lane's: a low-memory kill
in that window, after any catch-up or watchdog run, leaves that work with no
JobScheduler job until one of the passes above. For the watchdog that means no
`ResumeWatchdog` run for a sharing service killed later with no sticky
restart. The window is tens to hundreds of milliseconds after a run's end
(K's forced runs: 12 ms from cancel to the new job; setup's busy process:
about 190 ms), so a kill chosen by the system lands in it only by rare chance;
the lane hit it because K's kill follows setup's task start by a fixed few
seconds, as long as the first run takes. The two works start within about
20 ms of each other, so one kill can orphan both, and then neither one's
run end heals the other. On main a task start's KEEP arm schedules nothing
for an ENQUEUED work, so Haven does nothing about it; re-registering a work
whose job is missing would be a product change and needs an owner decision.
PR #201's UPDATE arm would re-register an orphan at the next task start, but
a kill that also ends the sharing service with no sticky restart has no task
start until the user opens Haven.

**What the lane does now.** Setup ends with `wait_for_start_runs_over setup`
(`REOPENED_AT` read just after the drive, whose task start arms both works):
K's kill comes only once both jobs are registered again and held past that
start plus `REARM_MIN_SECS`, so their first runs have ended and WorkManager
has registered their next jobs. What K proves is unchanged: the sticky
restart after a SIGKILL, its publish, and a catch-up run reaching its Dart,
which now can only be one in K's own capture, since setup's first run has
ended before it starts. `force_run_job` fails, when its effect never shows,
with `--- Haven's WorkManager jobs at the deadline ---` and the job lines of
one last dump. The wait and that dump add 242 s to the job's worst case
(8787 s to 9029 s); the deadline is 151 minutes.

**If it recurs**, read the job lines at the deadline: no constrained job of
Haven's is S5 again, from a kill this wait did not cover; a job listed and
never dispatched by the forced rounds is something else.

## Failure mode 34 — B5 ACT 1: `APPOPS_ARMED streamAgeMs=-1`

**Symptom.** Lane `permission-revocation` waits its whole arming
window and prints `[b5] APPOPS_ARMED streamAgeMs=-1 eligible=1 readMs=-1`; the
app-op phase after it reports `APPOPS_GPS_REFUSED … streamAgeMs=-1`. `-1` means
the position stream never delivered a fix in ACT 1, not that one went stale.
The capture shows one `Geolocator position updates started`, no stream error,
no `[LocationAccess]` line, and `[LocationPublish] GPS fix acquired` lines
still answering: one-shots were served, the stream was not.

**Cause** (runs 51838002719 and 51818299850, against ten green captures).
`flutter drive` force-stops and reinstalls the app just before it launches it,
and Android 14's LocationManagerService answers that install's
`PACKAGE_RESTARTED` / `PACKAGE_REMOVED` by deleting every location registration
the package holds, silently (`SystemPackageResetHelper` →
`LocationProviderManager.onPackageReset`, `android14-release`). On a freshly
booted emulator whose broadcast queue is backed up (both red captures carry
two to five times the usual `PACKAGE_CHANGED` traffic, from Play services'
post-boot configuration) the broadcasts reached their receivers 11 s and 17 s
after the launch — after MapShell's stream had registered — so the stream was
deleted and nothing re-subscribed it, since nothing told the app. A one-shot
registered after the reset was served. In every green capture the same
broadcasts landed before `ActivityTaskManager: START`. Read it in logcat as
`CarrierSvcBindHelper: onHandleForceStop: [com.oblivioustech.haven]` and
`onPackageUpdateFinished` AFTER `Geolocator position updates started`.

**What the lane does now.** As in B1, the drive target prints
`[b5] AWAITING_BROADCAST_BARRIER` in each act before it mounts anything that can
register location, and waits up to 150 s for `files/b5_broadcast_barrier`. The
runner (`answer_broadcast_barrier`) answers only a cue printed after that act's
drive started, drains the package manager's handler, runs `am
wait-for-broadcast-barrier --flush-broadcast-loopers` and only then creates the
file, printing `broadcast barrier: flushed` (or why not). The last in-process
hop of the reset (FgThread) cannot be waited on from outside, so the app's
bootstrap is a margin, not a barrier; losing it can only redden the lane.

**If it recurs**: a barrier line other than `flushed` names the cause. With
`flushed` and the same symptom, check whether the force-stop lines still follow
the stream's registration; if they do not, the stream was lost some other way —
start at `dumpsys location`.

## Failure mode 35 — an iOS batch (`E2E iOS (core batch)`, `(location batch)`, `(profile batch)`, `(background publish batch, …)`) is red

One job runs several lanes, one after another, and a red lane does not stop the
next. The step `Batch verdict` says which lanes are red, as annotations and as a
table in the run's summary. Read that first, then the lane's own three steps;
the lane's logs are in the artifact `e2e-<batch>-…`, in a directory of its name.

| Result | Means | Do |
|---|---|---|
| `product` | the drive failed on a test, or an oracle or the log scan found a violation, or the simulator was lost while the lane ran (`IOS-SIM-LOST`, failure mode 30) | as the failure mode of that lane says (28 for the profile lane, 17 for the background-publish legs); `LEAK_DETECTED.txt` alone in the directory is failure mode 12 |
| `infra` | the runner itself recorded an `IOS-SIM-INFRA` verdict, or the simulator was gone before any app of the lane ran and did not boot again | re-run the job |
| `harness` | the runner refused its arguments, its environment or a step of its own preparation, such as a grant (exit 2) | fix the row in `tooling/e2e/lanes.json` or the script |
| `unproven`, "the reset before it was not proven done" | a `reset:` line in the lane's first step says `refused` or `could not tell`; nothing was driven | below |
| `unproven`, otherwise | the app never started a test in two attempts (failure mode 18), an attempt was killed, an oracle or the scan could not see, or the simulator's log was not read whole (below): its code is in the line | the drive's transcript, or the oracle's own message |
| `not-run` | an earlier setup step failed, the job was cancelled, or an earlier lane lost a simulator that did not boot again (`IOS-SIM-INFRA … no further lane`); "it left no result" is a third step that was killed, at its 20-minute cap or with the job | what stopped it; then re-run the job |

**`NOT_SCANNED.txt` alone in a lane's directory**: the logs could not be
searched for identifiers and are withheld, because the scanner did not finish (its
exit code is in the lane's third step) or its needles could not be sealed. That no
attempt sealed any is not enough: `finish` then seals what the test declared, or
the constants, and keeps the logs if they are clean. The build and the drive
print to the lane's step as they run, so read that; only the simulator's log and
the servers' are missing.

**A background-publish leg.** Its runner gives one of the four P3 verdicts
(`holds`, `leak`, `relaunched`, `unproven`) only when iOS reclaimed the app
inside P3's settle window; an ordinary pass prints none, and an event that
reached the relay inside the window is red either way. They are in the leg's
first step's log. The table says `product` for every red leg of these, also where
nothing was shown about the app: `P3 has NO verdict` after a reclaim, and `could
not read the relay` where the app survived and the probe failed. In
`sim-lifecycle.log`, what comes after the runner's last line is `ios-batch.sh`
ending and removing the app.

**A `reset:` line.** Each step of the reset before a lane prints exactly one:
`done`, `refused (exit N)`, or `could not tell (…)`. For `Haven ended`,
`Settings ended` and `Haven removed` a refusal is normal: the app was not
running or not installed. What proves the removal is the line `Haven and its
container gone`. Any other step that is not `done` makes the lane red without a
drive, and the retry step's second attempt refuses as well: a lane that may have
met the last one's keychain or grants proves nothing about its own. Seen on
every run after an Xcode change, it is that `simctl` command's behaviour that
changed. The next lane resets for itself and can still pass.

**Location permission.** `simctl` cannot say whether an app has it, so the reset
reads the location daemon's store. `the canary granted location` and `the
canary's location permission seen` are about Maps, which is granted location so
that the store is known to show a grant; `the canary's location permission
reset` takes it back by name, because a `simctl privacy … reset all` that names
no app exits 0 and leaves every location answer; `location permission not
determined` then means that the store shows none, for Maps or for Haven. If the
canary's lines are red in every lane, the store moved or changed its form, or
Maps can no longer be granted: fix the probe (`location_permission` in
`ios-batch.sh`), no lane is at fault. If only the last is red, Maps' reset or
Haven's uninstall left a grant.

**`… was cut off: …` / `… failed (exit N)`**: reading the simulator's log
did not finish. What was read is scanned and kept, but it may lack the lane's
last lines, so a clean scan of it proves nothing and the lane is `unproven`. On
every run after an Xcode change, `simctl spawn … log collect --start` is the
first suspect.

**`… is empty or holds entries from before this lane`**: the export of the
simulator's log did not start at the lane's start. It would be judged by one
lane's needles while holding another's lines, so it is not kept.

**`the platform did not put the app in front within 60 s`** in a target's
`(setUpAll)`: iOS started the app and gave its view a size, and `resumed` never
came, so no test of the lane ran and the scan is red as well for want of the
app's log lines. Seen once (`ios-bg-publish-when-in-use-poll`, run 52689278962,
attempt 1, 2026-12-30); in every other run looked at, the state came within a
second, so a longer wait would not have helped. The cause is not known. The
line names the last lifecycle state: after `inactive` a scene was there and
never became active, for instance because a system alert lay over it; `null`
means that no scene ever reported. The simulator's log, in the job's artifact,
has SpringBoard's side of it.

## Failure mode 36 — an iOS job ends in `No Xcode build settings have been found`

Before it builds for a simulator, Flutter asks Xcode several things:
`xcodebuild -list`, then `-showBuildSettings` for a device, then
`-showBuildSettings` for the simulator. Only the last one can end the build with
this message: Flutter allows the answer 60 s, asks once more, and gives up; both
numbers are fixed in the tool. On a Mac that has just booted a simulator the
answer can take longer. B7 lost both tries this way (job 161464269967) before
any test had started: the boot ended at 04:31:42, the build command started at
04:33:37, `-list` and the device query were done by 04:35:02, and the simulator
query's two tries ran out at 04:37:05. So an earlier, different query is not
enough to make the host quick.

Seconds a build spends outside Xcode's own build step, in the simulator jobs of
2026-12-20 to 28. The simulator query is part of that, and can be at most 120 of
them:

| Build | Builds | Median | Over 60 s | Longest |
|---|---|---|---|---|
| before the boot | 259 | 6 | 0 | 22 |
| first after the boot | 258 | 38 | 59 | 198 |
| second after the boot | 220 | 17 | 0 | 48 |

Waiting is not what helps: a first build that started 82 to 300 s after the boot
took 36 to 40 s at the median in every minute of that span. A build before it
does: of those that started 300 to 420 s after the boot, 14 first ones took 18
to 44 s and 12 second ones 5 to 12 s. A whole build lies between the two, so
these figures cannot say whether an earlier query alone, the same one, is enough.

So `boot-ios-sim.sh` ended, until the old iOS lanes went (2026-12-29), by asking
the simulator question itself, in a step no test ran in and which it never
failed. Each question might take 120 s, and it asked again until an answer took
at most 45 s or 415 s had passed. In a log of that time, each line `Xcode build
settings: exit 0 after N s (host load …)`, or `… no answer in N s …`, is one
question.

The wait made the message rarer and did not rule it out. In four Mac runs with
it (52233607283, 52411703706, 52456968957, 52458163552; the 45 jobs that had
ended by 2026-12-29, two more were running) the first build after it spent these
seconds outside Xcode's own step, counted from Flutter's notice about Swift
Package Manager. `-list` and the device query come before that notice, so of the
three only the simulator query is in these figures:

| First build after the wait | Seconds |
|---|---|
| `flutter build ios --simulator`, 33 jobs | 10 to 37 in 27 of them; 56, 59, 73, 112, 170; and one that lost both tries |
| `flutter test -d <udid>`, 12 jobs | 15, 15, 20, 21, 25, 50, 62, 76, 86, 95, 145; and one that lost both tries |
| Any later build of these jobs, 69 | 29 at most |

Two jobs of run 52458163552 lost both, on 2026-12-29, one with each command and
before any test had started:

- e2e_profile_ios (job 162287550220). In the boot step Xcode gave no answer in
  120 s, then answered after 61 s and after 14 s, at a 1-minute host load of 626,
  666 and 576. `flutter test` started at 07:27:38 and reached the notice at
  07:29:28, so `-list` and the device query were in those 110 s. It gave up at
  07:31:34, 126 s later: the simulator query's two tries and 6 s of other work.
- The background-publish batch for while-using, live-sync (job 162287550172), in
  its `Pre-build the iOS app` step. No answer in 135 s, then answers after 51 s
  and 16 s, at a load of 483, 538 and 546. `flutter build` was at the notice at
  10:34:43, 72 s after its step began, and gave up at 10:36:53, 130 s later.

Nothing the wait could see would have told those two from the 43 that passed. The
builds of 62 to 170 s that passed followed answers of 10 to 18 s too, and 25
builds of at most 60 s followed answers no slower than 16 s; the load at the last
answer was 375 to 753 in the jobs that passed; and the two reached the notice 300
and 546 s after the boot, the others 137 to 544 s after it. So no longer wait or
stricter answer is supported by what was measured. What Xcode does in the time,
the logs do not say. `flutter test -d` names the simulator as the destination
where the wait's question and `flutter build` name any, and it was over 60 s in
six jobs of 12 against four of 33, but its later builds were as quick as any
other's.

**So the batches do not ask under Flutter's limit while the host is slow**
(since 2026-12-29), and there is no wait any more. `e2e-ios.yml` configures the
app before the boot, where that query took 22 s at most in 259 builds. After the
boot it makes the cold build with `xcodebuild` itself (`prebuild-ios-app.sh
--build-only`), which nothing cuts short but the step's cap. Flutter asks next
in the first lane, with a whole build done since the boot: the row "second after
the boot" above, and 20 s at most in the 14 such builds that these runs' batches
made. The launch gate needs no wait either: what it builds after the boot it
builds with its own `xcodebuild`.

In a batch the message therefore means that a query after a whole build was too
slow, or that a lane's simulator had to be booted again just before it: re-run
the job, and record both steps' figures here.

## Known coverage gaps

What the app proves through its own UI, beyond the main scenario: in
`e2e_combined.dart`'s INV group, on all four core-flow lanes, a fresh install
is invited and joins (`INV-ui`); declines, and a re-read of every inbox relay
does not bring the invitation back, no circle is joined, nothing is sent into
the circle and its KeyPackage is not replaced (`INV-decline`); and, removed by
its admin, sends nothing into the circle when asked to, and the relay holds
nothing of its own from the window watched, while on the poll lanes its map
keeps no location sealed after the removal, and the verdict Circle details
shows for the circle is the removed card, read afresh from the core
(`INV-removed`; on the live lanes the map's absence rests on the core's
`removed_member_cannot_decrypt_post_removal_location`). In
`e2e_profile_sharing.dart` (row `profile-android` and `e2e_profile_ios`), a peer's name, then a
new name with a photo, reach the app's member tile and member sheet through
the cold-start and resume refreshes, with no test-side fetch (`PROFILE-peer`).

Left to lower layers, on purpose or for now:

- **Admin-handoff fork reconciliation through a remaining member's production
  poller.** The main scenario's `_reconcileHandoff` proves it through the
  synthetic FFI path (`applyArrivalOrdered`); the app is the admin who leaves,
  never a remaining member. A device proof needs a four-member circle or an
  admin-grant flow.
- **`INV-removed`'s map half on the live-sync lanes.** The poll lanes read the
  map after a location fetch begun after the removal; the live plane hands no
  completion for an event the device cannot open, so there the absence holds
  by the core's proof (`removed_member_cannot_decrypt_post_removal_location`).
- **The removed card on screen.** `INV-removed` asserts the verdict and the
  copy the card resolves to, not the card in the opened sheet: after the
  accept the Invitations page still covers the map.
- **The other profile tiers.** `PROFILE-peer` drives the one-minute
  foreground tier; circle select (15 min) and the anti-entropy tick (45 min)
  are not driven on a device.

## What these lanes do NOT cover

The iOS simulator keeps the app alive and the VM-service attached, so it does
**not** reproduce real-device background **suspension**. A "background execution
stops" bug will not surface here — that class needs a physical device, which is
out of scope for GitHub-hosted runners. The one exception is the window after
`BACKGROUND_SHARING_DISABLED`, where the app deliberately holds no claim and
the OS does take it (failure mode 17) — proving that publishing has stopped, not
that background execution survives.

## Feature flags seen in these lanes

| Flag | Meaning | Default |
|---|---|---|
| `HAVEN_LIVE_SYNC` | M11 persistent live-sync engine (vs the retained poller) | `true` (LIVE since M11 Phase B); every e2e lane forces it explicitly |
| `HAVEN_E2E_NO_BACKGROUND` | skip M7 FGS/background init (single-engine for `flutter drive`); read only by `lib/main.dart`, so inert for integration targets, which pump `HavenApp` directly | `false` (prod), `true` on e2e_combined only |
| `backgroundCatchupEnabled` | M7-E background catch-up (Dart const) | `true` (LIVE) |
| ~~`enablePeriodicSelfUpdate`~~ | M5 hourly self-update | **REMOVED (Unit E)** — the flag and `self_update_provider.dart` are deleted; nothing re-keys on a timer |

## Pointers

- Migration state: memory `project_wn_relay_epoch_migration_plan`,
  `docs/M11_ROLLOUT.md`, `docs/M7_BACKGROUND_SHARING.md`.
- REV-1 (distributed SelfRemove fork): `docs/M11_ROLLOUT.md`.
- The `check_m7_native_wake_guards.sh` guard pins the M7-E released state; its
  check 14b pins `liveSyncEnabled`'s `defaultValue: true` (M11 Phase B shipped
  the engine ON), so a silent re-inert to `false` turns it red. An intentional
  live-sync rollback (M11 plan §8) reverts 14b together with the default it
  pins — it correctly fails first.
- No job is re-run automatically (owner decision D7,
  docs/CI_RESTRUCTURE_PLAN.md §7). Re-running a `Soak Nightly` slot the runner
  lost re-runs `file-issue` with it; re-running a lost `prepare` re-runs the
  whole night with the same seeds (they come from the run's `created_at`).
