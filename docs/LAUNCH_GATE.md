# Release launch gate

v0.1.14 for Android crashed at every process start, fresh install and upgrade
alike: AGP 9 turned on R8's strict full mode for keep rules
(`android.r8.strictFullModeForKeepRules`), Room's member-less
`-keep class * extends androidx.room.RoomDatabase` stopped keeping
constructors, R8 stripped `androidx.work.impl.WorkDatabase_Impl.<init>()`, and
WorkManager's startup provider died in `newInstance()` before any Dart ran
(CI run 43588108447). The same change stripped ML Kit's `ComponentRegistrar`
constructors, which breaks QR scanning. The fix is
`android.r8.strictFullModeForKeepRules=false` in
`haven/android/gradle.properties`.

CI missed it because no lane had ever launched a release build: every Android
lane builds a debug APK of an `integration_test` target, so production
`main()` never ran on a device, nothing upgraded from a previous release, and
`release-build.yml` published without launching anything. The launch gate
closes that gap.

## Android

### What runs, and where

`.github/workflows/launch-gate-android.yml` is four jobs: `Release APK:
build or fetch the candidate` (the build, the upgrade sources, one
short-lived artifact of the run carrying the APKs and the prepared
directories — no log), `Release APK: launch, relaunch and upgrade (API 34,
no Google APIs)` and `(API 35)` in parallel, and `Release APK: tested
digests`, which needs both. API 34 boots AOSP's `default` image, which has no
Google Play services, as the de-Googled devices Haven ships for have none;
API 35, Haven's targetSdk on Android 15, where edge-to-edge is enforced, boots
Google's `google_apis` image, so the app is also launched beside Play
services (`check_android_sdk_provisioned.sh` allows one image per job). It is
called from:

| Caller | Candidate | Signing | Previous release |
|---|---|---|---|
| `ci.yml` (pull requests, main) | built here with the unchanged `scripts/build_release.sh apk` (R8, obfuscation, three ABIs), `STADIA_API_KEY=ci-launch-gate-no-tile-key` | debug key of the job's runner | re-signed with that same debug key |
| `release-build.yml` | `candidate_artifact`: the exact signed APKs about to be published | release key | as published; certificates must be equal |
| a validation run | `candidate_release_tag`: a published release's APKs | release key | as published |

When both launch jobs pass, the workflow outputs `tested_sha256` (from the
`tested` job): `sha256sum app-*-release.apk`
run inside the candidate directory (`<sha256>  <basename>` per line), sorted,
joined with `;`. `release-build.yml`'s publish job compares its own download
of the artifact against it, so the bytes published are the bytes tested.

### 1. The dex and native-library check — `scripts/ci/check_apk_loadable.sh`

Runs on all three APKs, after the launch and whatever it found, with `dexdump`,
`aapt2` and `zipalign` from the newest `$ANDROID_HOME/build-tools`, and
`unzip` and `readelf` from the runner. A class instantiated by name must exist, be
neither abstract nor an interface, and declare the constructor it is
instantiated through:

| Check | Classes | Constructor |
|---|---|---|
| E1 | every manifest component: application, appComponentFactory, activity, activity-alias target, service, receiver, provider | `<init>()V` |
| E2 | every `com.google.firebase.components:<class>` meta-data valued `ComponentRegistrar` (ML Kit's, until mobile_scanner left in 2026-11; none ships now, and zero is a pass) | `<init>()V` |
| E3 | every `androidx.startup` Initializer meta-data | `<init>()V` |
| E4 | every `X_Impl` whose direct superclass is `X` (Room's own lookup) | `<init>()V` |
| E5 | every concrete class below `androidx.work.Worker`'s superclass (the R8-renamed `ListenableWorker`) | `<init>(Context, WorkerParameters)V` |

R8 renames `RoomDatabase`, `ListenableWorker` and `Initializer`, so the checks
key on names R8 keeps. A manifest component that is both absent from the dex
and declared `android:enabled=false` is exempt (the platform never
instantiates a disabled component; the GMS `ModuleDependencies` marker v0.1.13
and v0.1.14 shipped was one).
Each check except E2 must find at least one subject (no Firebase registrar has
shipped since ML Kit left, so E2 checks any that come back), and E1 must find
`MainActivity` and `HavenApplication`, or the run is rc 2: a check with nothing to look at is
never a pass. Output that does not parse into class blocks is rc 2 too.

On the shipped APKs: v0.1.13 passes (E1 31 components, E2 3, E3 4, E4 1,
E5 3); v0.1.14 fails E4 on `WorkDatabase_Impl` and E2 on `BarcodeRegistrar`,
`VisionCommonRegistrar` and `CommonComponentRegistrar` — the crash and the QR
break, the second of which no launch can see. The self-test's fixtures are
real `dexdump`/`aapt2` excerpts of those two APKs (their headers say how each
was cut).

Only the x86_64 APK is launched, so the check also reads every APK's native
libraries, which the platform maps straight out of the APK
(`extractNativeLibs` is false):

| Check | What |
|---|---|
| N1 | every `lib/<abi>/*.so` is stored uncompressed (`unzip -Z`: `stor`) |
| N2 | its data starts on a 16 KB boundary in the zip (the offsets `zipalign -c -v -P 16 4` prints) |
| N3 | for arm64-v8a and x86_64, every `PT_LOAD` has `p_align` of at least `0x4000` (`readelf -lW`), as devices with 16 KB pages require |

An APK with no library or no `librust_lib_haven.so`, a library `zipalign` did
not list, a missing verdict line and a library with no `PT_LOAD` are rc 2. The
shipped v0.1.13 and v0.1.14 APKs (arm64-v8a and x86_64, build-tools 36.1 and
37) pass all three; the self-test's fixtures are real `unzip`/`zipalign`/
`readelf` output of v0.1.13's arm64-v8a libraries.

### 1b. No Google services — `scripts/ci/check_no_google_services.sh`

The same APKs' dex and manifest may define no class and name no component or
meta-data under Google Play services (`com.google.android.gms`), Firebase,
ML Kit, Google's datatransport uploader, ODML or Play Core: those are the
classes Zapstore's catalog reads to label an app "Google services". Guava,
Tink and androidx are open-source code under `com/google` and pass. No name is
exempt: image_picker's disabled `com.google.android.gms.metadata.ModuleDependencies`
marker, which asks Play services to install a back-ported photo picker, is
removed in the app manifest. Any finding is rc 1; a dump that lists no class
or no manifest is rc 2. `repo-guards.yml` runs `--self-test` (the
v0.1.13/v0.1.14 dumps, which shipped ML Kit and that marker, fail) and
`--static` (no Gradle file names such an artifact, `geolocator_android`
resolves to the patched `third_party/geolocator_android`, the manifest still
removes the marker, and the QR scanner is still registered on both platforms).

### 1c. Boot/update resume wiring — `scripts/ci/check_apk_resume_wiring.sh`

Added 2026-11-26 (owner-directed, OD-R2). Guard 14c of
`check_m7_native_wake_guards.sh` holds the SOURCE manifest; what ships is the
manifest the merger produces, so the same step that reads every release APK's
merged manifest (`aapt2 dump xmltree`) and resource table
(`aapt2 dump resources`) checks: R1, `com.oblivioustech.haven.BootResumeReceiver`
is declared, not exported, and filters exactly `BOOT_COMPLETED` and
`MY_PACKAGE_REPLACED`; R2, no `flutter_foreground_task` `RebootReceiver`
survived the merge (`tools:node="remove"`); R3, the four string resources the
receiver and the resume notice read by name (`fgs_notification_sharing`,
`android_resume_notice_title`, `…_body`, `…_channel_name`) are in the APK. A
violation is rc 1; an input that proves nothing is rc 2. `repo-guards.yml` runs
its `--self-test`. What the receiver then DOES on a device is the
`resume` and `resume-stop` lanes'.

### 1d. Foreground-service declarations — `scripts/ci/check_apk_fgs_declarations.sh`

Added with workmanager 0.10.10, whose `workmanager_android` declares
`FOREGROUND_SERVICE_SHORT_SERVICE` and types WorkManager's
`SystemForegroundService` `shortService` for expedited and long-running
workers. Haven runs neither, so the app manifest removes the permission
(`tools:node="remove"`) and the type (`tools:remove`). The same step reads
every release APK's merged manifest and checks: M1, the `FOREGROUND_SERVICE*`
permissions, matched by name, are exactly `FOREGROUND_SERVICE` and
`FOREGROUND_SERVICE_LOCATION`; M2, the location-typed services are exactly
`flutter_foreground_task`'s `ForegroundService` and geolocator's
`GeolocatorLocationService`, and `SystemForegroundService` carries no
`foregroundServiceType`. A violation is rc 1; a dump with no service is rc 2.
`repo-guards.yml` runs the static check (both removals are in the source
manifest) and `--self-test`, over a real aapt2 dump of v0.1.19's release APK
and mutations of it that plant the permission, the `shortService` type and a
third location service, or drop one.

### 2. The launch — `tooling/e2e/ci/run-launch-gate-android.sh`

On an api-34 `default` (AOSP, no Google Play services) and an api-35
`google_apis` x86_64 emulator, one job each and every leg on each, under
`run-with-deadline.sh` and the host egress guard, the x86_64 APK is started
the way a user starts it: the launcher activity, cold (`am start -W`),
production `main()`.

**Preconditions** (rc 3 when unmet): the device boots, its locale is en-US
(asserted, never set), airplane mode is on with no default network, system
error dialogs are hidden and no process is in an error state, on the AOSP
job (`LAUNCH_GATE_NO_GOOGLE=1`) `pm list packages` names neither
`com.google.android.gms` nor the Play Store (one that does is rc 2: that job
would be a second Google image), `ro.build.version.sdk`
reads as a number, and the two
gallery fixtures (`make-avatar-fixture.py`: 800x600 PNGs, the same bytes every
run, no metadata chunk) are pushed to `/sdcard/Pictures` and listed by the
media store within 60 s (`content query`, its WHERE clause sent as one device
command string; `scan_volume` reports nothing either way, so the query
decides).

`hide_error_dialogs` stops only the error dialogs shown after it is set (AOSP
reads it when a dialog would be shown, `AppErrors.handleShowAnrUi`). An
"isn't responding" dialog the boot raised first — the emulator action's
`keyevent 82` timing out on a launcher or System UI still starting — stays in
front of every screen the legs read: the first leg stalled under one on
API 35 in CI runs 44698826899 and 44870800362, rc 3 both times. Input focus
cannot say that no such dialog is coming: in release run 44922735173 (API 35)
readiness read input focus free of an error dialog, and System UI's "isn't
responding" dialog held it from the first leg's launch to the end of its
window, rc 3 again. So the readiness loop reads the activity manager's own
record instead (`dumpsys activity processes`, read by `ui-dump.py errors`),
which marks a process from the moment its ANR is handled — before the dialog
is decided, drawn or focused — until the dialog is dismissed or the process
dies (`ProcessErrorStateRecord.appNotResponding`), and waits until no process
is so marked. While one is, it broadcasts `CLOSE_SYSTEM_DIALOGS`, which ends
such a dialog as the setting would have (an "isn't responding" dialog's
`closeDialog` force-closes its app: `AppNotRespondingDialog` overrides
`BaseErrorDialog`'s dismiss with `FORCE_CLOSE`, `killAppAtUsersRequest`); a
process still marked when the window closes is rc 3 before any leg runs. The
one residual: the setting reaches the activity manager through an asynchronous
settings observer, so an ANR first handled after readiness still shows a dialog
if that observer has not run by the time the ANR's traces are dumped.
`am broadcast` waits for the ordered broadcast to finish, which one hung
receiver stretches to 60 s, so the broadcast is bounded like an adb read and
sent in a pass of its own. The read and the wait live in
`tooling/e2e/ci/photo-picker-lib.sh` (`pp_error_state`, `pp_settle_errors`),
which the debug photo UI lane's sidecar runs the same way before its first
round.

**Legs:**

- **fresh** — install the candidate fresh, onboard, force-stop, launch cold.
- **upgrade** — install the previous release fresh, onboard it, install the
  candidate over it (a replace: data stays), launch cold.
- **baseline** — the same upgrade from v0.1.13, the last release that onboards
  to the map offline, so the candidate opens MapShell in release mode. Skipped
  when v0.1.13 *is* the previous release (true until a fixed release ships,
  since v0.1.14 is yanked). It needs no Play services: v0.1.13 asks the
  platform LocationManager for every position (`forceLocationManager`), and the
  leg declines its location disclosure before MapShell would ask at all.

**The photo rounds** (`tooling/e2e/ci/photo-picker-lib.sh`, shared with the
debug photo UI lane). Each round taps Haven's own control, then plays the user
in the system screens, judging every step by the RESUMED activity
(`dumpsys activity activities`, read by `ui-dump.py resumed`) and the screen
(`ui-dump.py find`, by anchored resource id, never by anything a node says),
and sending no tap to the picker or uCrop before its window holds input focus
(`dumpsys input`, read by `ui-dump.py focused`: an activity is resumed before
its window can take input, and a key sent in that gap is dropped):
the Photo Picker (`.photopicker.PhotoPickerActivity`; on API 33+ any other
picker — DocumentsUI, the GET_CONTENT alias — is a product failure, because
`main()` promises the scoped Photo Picker through `configureImagePicker()`),
one thumbnail (`icon_thumbnail`, a `Photo…` description as the Compose
picker's fallback), uCrop (`com.yalantis.ucrop.UCropActivity`, its
`menu_crop` action polled until the image has loaded, its `Crop` description
as fallback), and MainActivity again. Then Haven must show the photo within
`APPLY_SECS` and never `avatarPickerUpdateError`. MainActivity is also
resumed BETWEEN the picker and uCrop — the picker finishes on the tap, and
image_picker copies the photo and Dart starts uCrop only after that — so
seeing it there is the trip going on: the round waits for uCrop to its bound,
ending at once only if Haven shows `avatarPickerUpdateError` instead (CI run
44503460373 read that hand-over as "the crop editor never opened"). A window
that is no activity's holding the focus is named by kind and owner, never by
its title (`ui-dump.py focused`): the system's "isn't responding" or "keeps
stopping" dialog for Haven over the picker is a product failure, for another
process infrastructure.

- **onboarding** (fresh leg): on the create screen, before "Create My
  Identity": Add profile photo → pick → crop → *Change profile photo* and
  *Remove* shown. Proves picker → uCrop → result on the shipped build: R8, the
  androidx classes uCrop needs (a `NoClassDefFoundError` in uCrop is crash
  evidence in Haven's own process), edge-to-edge on API 35.
- **MapShell** (the first leg that reaches MAP, the baseline leg today):
  notifications and location granted and read back from `dumpsys package`
  (`pm grant` exits 0 when it refuses), the app exempted from battery
  optimisation and read back (`dumpsys deviceidle whitelist`), so the enable
  path raises no system dialog; then Settings › Location › *Share in
  background* › Agree, as a user turns it on, done when Settings says
  *Background sharing on*; then Settings › Identity › Edit Photo. uCrop stops
  MainActivity, MapShell takes its Android pause branch with background
  sharing on, and the crop result arrives before the app is resumed — root
  cause A of the 2026-11-16 photo bug, on the release build. The photo must
  show (*View profile photo* and *Remove*), and still show after a cold restart
  (read back from SQLCipher by `ownProfileProvider`).

A run in which no leg reached MAP is rc 2: the hand-off path went untested.
The labels are the candidate's own ARB values (C7: `photoHeader*`,
`avatarPickerUpdateError`, `settingsLocation*`, `locationSettingsToggleTitle`,
`locationDisclosureAgree`), required in the candidate's ARB (rc 2 without) and
read only on the candidate's screens. `onboardingPhotoNotSaved`, the create
screen's report of a picked photo it could not save, is fatal wherever it
shows.

**Offline, deliberately.** A release build trusts only its bundled roots and
production relays, so the alternative would be publishing to production from
CI. Offline, current onboarding stops at "Couldn't finish setting up"
(`onboardingFinishSetupError`, the reachability wait of owner decision OD-C):
the **SETUP_HELD** terminal, reached after the identity is created and the
display name is saved. A release from before OD-C goes on through the location
disclosures ("Not now") to the map: the **MAP** terminal. After a cold restart
or an upgrade the app must reopen at the same terminal class, never at the
intro, and show the very display name the first launch saved: on the create
screen at SETUP_HELD, and at MAP on Settings › Identity, where the gate drives
it (the map's Settings button alone proves only the onboarding flag in
SharedPreferences). That name is SharedPreferences keyed by the public key of
the identity the app loads from secure storage
(`nostr_identity_service.dart:111-117,175-177,367-368,444-449`), so an update
that loses the identity — a keystore or secure-storage regression — fails. Each
terminal screen a candidate reaches must then stay up, unattended, for 30 s
with no crash or ANR.

**The host's egress guard drops, never refuses.** `setup-network-guard.sh`
blocks TCP 80/443 for every process on the runner while the legs run, and since
2026-12-12 it drops those connections instead of refusing them with a reset,
for the reason the iOS gate's pf rules do ("Offline" under iOS below): the
runner's Listener shares the host, a refused connection fails its lease renewal
at once, and a renewal that fails after a good one cancels the job
(actions/runner#4635). A dropped connect hangs each attempt 60 s or more (about
100 s on Linux by the runner's source), so a renewal needs 320 s or more of
unbroken block (483 s or more by the source), against 437 s for the longest
block of a passing guarded job. Nothing is exempted, and the guest is in
airplane mode either way. The guard's `teardown` step then prints the shared
cancel reading described there. Revert to the reset once hosted runners ship
the #4635 fix.

**Reading the screen.** `tooling/e2e/ci/ui-dump.py` reads one `uiautomator
dump` at a time (UiAutomator sees Flutter's semantics in release builds,
FLAG_SECURE included). Labels come from the APK's *own* `app_en.arb`: the
checked-out file for a candidate built here or released from this commit, the
tag's file (`git fetch --depth=1 origin "+refs/tags/<t>:refs/tags/<t>"`, then
`git show`) for a published release. A key a build's ARB lacks removes that
state; the welcome CTA, the create CTA and `commonSettings` are required.
A tap is judged by the screen, not the label: each dump carries a digest of
our window's text (never printed). A label is tapped once per screen, only on a
screen two dumps agree on, and never retried; a tap after which the screen
stays exactly as it was for the whole window (60 s, 120 s for the create tap)
is "did not progress", a product failure, named with what held input focus
then, so a tap that never reached Haven's window can be told from a Haven that
did not answer it (an error dialog holding it is judged as below; CI run
44870800362's API-34 "did not progress" after `locationDisclosureAgree`
predates the naming and left no way to tell).
Every tap and BACK is checked as the device answers it: one the device refuses
(a non-zero exit, adb offline) never reached Haven, so it is infrastructure,
and one it takes is the action the window is judged from ("the tap on `<key>`,
accepted by the device"). From that action to the verdict the gate counts its
dumps — read, unchanged from the screen the tap was made on, failed by
`ui-dump.py`'s fixed reason or adb's — and every verdict says whether its
last observation is fresh (a dump succeeded after the action) or stale (none
did, so it shows the screen from before; CI job 136755434767's API-34 "did not
progress" after `locationDisclosureAgree` could not say which). A window in
which every dump after the action failed at adb itself saw nothing of Haven
and is infrastructure. One in which adb answered but uiautomator brought back
no usable dump stays a product stall, worded "no dump of the screen
succeeded", never "the screen did not change": a Haven whose main thread stops
answering accessibility queries without an input pending (so without an ANR)
can fail every dump this way. A frozen Flutter UI thread still serves its last
semantics tree, so it reads as fresh, unchanged dumps: "the screen did not
change", product. The same label on a different screen
is a new screen: v0.1.13 declines the background location disclosure, then the
foreground one, two dialogs with one "Not now". A reopened map under that
dialog (an upgraded user who declined it) is declined the same way before
`commonSettings`, then `settingsIdentityTitle`, are tapped; on the Identity
page — its `identityTitle` app bar ("Identity", the Settings entry's own words,
so it is never tapped) over one name field, whose "Display Name" label is a
hint no dump shows — the field is read until it shows the name.
A window that closes with another package at the root of the last dump is
judged by what holds input focus then (`ui-dump.py focused`), because the
system's error dialogs are rooted in package `android` whoever stopped
responding: Haven's own "isn't responding" or "keeps stopping" dialog is a
product failure, another process's is infrastructure, Haven's own activity
holding focus is Haven's own screen not progressing, and anything else is a
product failure naming the package and the focus (CI run 44698826899 read a
bare `android` root on API 35 as "android held the foreground", with nothing
to say whose window it was).

**Crash evidence comes first.** Before anything else is blamed, the runner
reads the crash buffer (`Process: com.oblivioustech.haven` or
`>>> com.oblivioustech.haven <<<`), the events buffer (`am_crash`/`am_anr`
for the package) and the process itself (gone or replaced while it should be
running). That is why a v0.1.14-shaped candidate's red names
`WorkDatabase_Impl`.

### Verdicts

| rc | Class | Meaning | What to do |
|---|---|---|---|
| 0 | pass | every leg passed | — |
| 1 | product | the candidate crashed, stalled, lost data, showed the intro after onboarding, kept a debug log plant, or did not replace the previous release; a photo tap opened no picker, or (API 33+) a known wrong picker — DocumentsUI, the GET_CONTENT alias, the Play services picker; Haven showed `avatarPickerUpdateError` or stayed in front instead of opening uCrop; Haven's own "isn't responding" or "keeps stopping" dialog held the picker's focus or held focus when a screen's window closed; uCrop did not return or its window never took input focus; the photo save was refused after the crop (`avatarPickerUpdateError`: root cause A's class), did not show within `APPLY_SECS`, or was gone after a cold restart; background sharing did not turn on with everything granted | fix the app; never re-run to green |
| 2 | usage or harness | a missing input (directory, ARB key); Google Play services on the AOSP job's device; a picker or uCrop screen no selector knows (the summary lists the resource ids it does have: update the selectors for that system image), a system picker whose window never took input focus, or an activity the picker rules do not know (its component is listed: a newer Photopicker module, say); background sharing held off while Android showed the battery or notification snack the grants were meant to prevent; no leg reached MapShell; the gallery fixtures could not be seeded though the device answered (a push or a media-store query it refused, or a media store that never listed them) | fix the workflow or the selectors; never re-run to green |
| 3 | infrastructure | the device went away, never booted, is not en-US, would not go offline, kept a process the boot left in an error state (an ANR or a crash being handled, or its dialog up) after `CLOSE_SYSTEM_DIALOGS`, refused an injected tap or BACK, failed at adb itself every dump of a window after an action, gave no answer while the gallery was seeded or never attached its shared storage, would not take a permission grant or the battery exemption, or showed another process's "isn't responding" or "keeps stopping" dialog over the picker or uCrop, or holding focus when one of Haven's screens' windows closed or after a launch `am start -W` did not report ok; or adb did not answer a leg's closing read of the crash evidence | re-run the job ("Re-run failed jobs" works: the launch jobs read the candidate hand-off, which is named by the run, not the attempt) |
| 4 | upgrade source unusable, or upgrade source failed | the previous release itself failed before the candidate was installed: "unusable — yank it" only with crash evidence of it (a crash or an ANR), else "failed, cause unproven" | unusable: add it to `scripts/ci/launch_gate_yanked_releases.txt` with the reason; failed: do not yank it on this run alone — read how far it got in the reason line, and yank it only once the release itself is shown to be at fault |

**A launch that does not come up.** `Status: ok` from `am start -W` is the only
proof the gate accepts that a launch drew a frame, so anything else ends the run red: never
retried, never waited on longer, never excused by a live process. The runner
first reads, once each and in fixed words, what `am` did (no answer,
`Status: timeout`, an error, no known status), whether the app has a process,
the furthest of `wm_restart_activity`, `wm_on_resume_called` and
`wm_activity_launch_time` recorded for that process (names checked on API 34
only: one not found decides nothing), one dump, and what holds input focus. It
is infrastructure only when the device itself is gone or another process's
error dialog holds focus: a process read adb did not answer is reported and
decides nothing, because a Haven that starves the device can lose it. The evidence counts from before `am start`,
so no earlier launch's screen is shown as this one's. CI job 160567173976
(2026-12-26, API 34) is why: `am` never answered v0.1.20's first launch, and
the verdict showed the fresh leg's last screen as "fresh, taken after it" and
advised yanking a release nothing had been seen of. A read of the crash evidence
that adb did not answer is said to be unread, never taken as "no crash".

The most likely cause of that job and of 162636170251 is Android 14 killing the
app just installed for the task of the one just uninstalled. Neither job kept
the system log that would prove it; a drill reproduced it and the jobs' times
fit. `install_fresh` now waits until it cannot happen
(`docs/E2E_TROUBLESHOOTING.md` failure mode 11b), so read a new unanswered first
launch afresh, not as this one again.

The step prints one `::error::` line naming the leg, the state reached, the
last observation (visible label keys, foreground package, EditText count), the
evidence since the last action (`since the tap on <key>, accepted by the
device: <n> dump(s) read, all unchanged, <m> failed (<reasons>); the last
observation is fresh, taken after it` — or `stale: no dump has succeeded
since`) and the class, plus the root cause of a crash. The summary
(`launch-gate-summary.log`, with a `photo:` line naming which rounds applied,
which picker and uCrop selector matched and, after a failed round,
`events=[...]`: the activities the activity manager created and finished
during it, a crash's exception class and an ANR's owner, in fixed words from
`ui-dump.py trace` — no URI, message, pid or process name) and, only when there is crash
evidence, the crash
summary (`crash-summary.log`: exception lines, `at` frames, native frames as
`#nn pc <offset> <library>`, random install paths removed) are the only files
uploaded.

### The previous release — `tooling/e2e/ci/launch-gate-previous-apk.sh`

`fetch` picks the newest published release (by version, not date) that is not
a draft, not a pre-release, not yanked for Android in
`scripts/ci/launch_gate_yanked_releases.txt` (`<tag> <android|ios|all>
<reason>` per line, shared with the iOS gate; any malformed line is rc 2) and
older than the candidate's own tag, downloads its
`app-x86_64-release.apk` and `.sha256`, verifies one against the other, and
fetches that tag's ARB. `prepare` then makes it installable under the
candidate: re-signed with the job's debug key for a candidate built in the same
job (and the result must carry exactly the candidate's certificate), or, for a
release candidate, both as published with equal certificates — anything else
means users could not upgrade, rc 1. The candidate's versionCode must be above
the previous release's.

**versionCode.** Flutter's `--split-per-abi` sets versionCode = ABI factor ×
1000 + build number, x86_64's factor being 4 (flutter_tools
`FlutterPluginConstants.ABI_VERSION`: armeabi-v7a 1, arm64-v8a 2, x86_64 4) —
v0.1.13's x86_64 APK is 4020 (build 20), v0.1.14's 4021. A pull-request
candidate is therefore built with `BUILD_NUMBER` = previous x86_64 versionCode
− 4000 + 1, never "previous versionCode + 1", which would stamp 8021 and break
every later release whose build number is a run number.

### Privacy

Nothing the app or the device prints is uploaded raw: no logcat, no UI dump;
the APKs travel between the run's own jobs as one artifact kept for a day.
Dumps live in a 0700 directory and are deleted after each read; nothing a
picker node says (a thumbnail's description can carry a date) is printed, only
resource ids and component names. The
display name onboarding generates is read from the screen into that directory,
compared there, declared to the log-privacy gate
(`--host-decl display_name=…`) so the scanner proves it absent from both
summaries, and never printed. The summaries pass the gate before the runner
echoes them, and again in the workflow before upload. The debug-only
`logscan-plant-*` tokens must be absent from logcat: a release build has no
debug logging.

### What it does not cover

- Runtime coverage is API 34 on AOSP's image and API 35 on Google's, x86_64
  only. Google's image on API 34 is not run: a failure only Play services
  causes, and only on API 34, ships green (held to two emulator jobs so the
  gate costs no more of every pull request than it did). The arm64-v8a and
  armeabi-v7a APKs get the dex and native-library checks; their AOT code is
  not run, nor is the picker of a device with Google Play's newer Photo Picker
  module.
- API levels 24–33, though minSdk is 24. They need a new, device-proven
  install barrier: every fresh install goes through
  `tooling/e2e/ci/app-install-lib.sh`'s, which relies on
  `am wait-for-broadcast-barrier` and `cmd package wait-for-handler`, which
  older images do not provide, so it refuses to install there (fail closed:
  launching over an unflushed PACKAGE_ADDED races an activity relaunch,
  `docs/E2E_TROUBLESHOOTING.md` failure mode 11). Until then a start-up crash,
  permission flow or picker path only an older platform has ships green.
- SQLCipher. Every value a user can see offline that an encrypted database
  holds has a fallback that hides a failed open: the circle list reads empty on
  any failure (`circles_provider.dart:36-49`), and the Identity page's name
  falls back to the name last shown or the SharedPreferences copy
  (`identity_provider.dart` `displayNameProvider`).
  On a device a database the update cannot open is caught only if it crashes
  the app or shows an unexpected screen; that the update's code opens the
  previous release's stores and keeps every circle working is proved below
  the device, by [the upgrade fixtures](#upgrade-from-the-previous-releases-state).
- MapShell on a fresh install (onboarding stops at SETUP_HELD offline); it is
  reached only through the baseline leg and the debug E2E lanes. That makes
  the baseline leg the ONLY offline route to the MapShell photo round on a
  release build: if a migration ever stops supporting v0.1.13's data, the gate
  goes rc 2 rather than silently losing root cause A, and the debug photo UI
  lane (`profile-android-ui`) still catches it.
- The onboarding photo is not checked after a restart: offline, SETUP_HELD
  never shows it again.
- Whether the photo is published: offline there is nothing to publish to; the
  debug lanes prove the kind-0 and the blob.
- **Accepted operational risk.** `sdkmanager` installs the newest revision of
  each system image, so an upstream picker UI change can turn the gate
  harness-red (rc 2, the resource ids listed) and block tags until the
  selectors are updated. That is fail-closed by design.
- Map tiles (the build carries a placeholder Stadia key) and anything that
  needs a relay.
- Reflection the five dex checks do not name.

### Bounds

Every wait polls a condition under a readonly bound in the runner (boot 60 s,
offline 30 s, the task of the app about to be uninstalled 30 s, `am start -W`
60 s, each screen 60 s, the finish wait 120 s, the settle watch 30 s, a dump 15
s, a definite process read after a launch or a stop 20 s, an adb read 10 s) or
in `photo-picker-lib.sh` (the gallery: 60 s for the shared storage to attach,
then 60 s for both photos to be listed; tap → picker, picker → thumbnail,
thumbnail → uCrop, uCrop → crop, crop → MainActivity 60 s each); nothing sleeps
for a fixed time. After the crop the photo has `APPLY_SECS` = 45 s: the
product's worst case, not its usual one — a crop that outlasts the 20 s
excursion grace hands the session over, and the save then waits up to
`kHandoffEndWait` (10 s) and the open up to `sessionYieldTimeout` (5 s) for the
foreground service to give the session back and then up to `handoverTimeout`
(20 s) for its stop — plus 10 s; the self-test pins the sum to
`mls_session_handover.dart`. A shorter bound would race a correct build's slow
path; the no-stall promise inside the grace is the Flutter fake_async tests'.
`scripts/ci/check_e2e_lane_budget.sh --explain` sums them with the install
barriers into each emulator step's 106-minute deadline (6329 s with the
allowance). A healthy run spends a few minutes in the emulator step.

### Running the pieces locally

```bash
bash scripts/ci/check_apk_loadable.sh --self-test
bash scripts/ci/check_apk_loadable.sh path/to/app-*-release.apk   # needs ANDROID_HOME
bash scripts/ci/check_no_google_services.sh --self-test
bash scripts/ci/check_no_google_services.sh path/to/app-*-release.apk   # needs ANDROID_HOME
bash scripts/ci/check_apk_resume_wiring.sh --self-test
python3 -I tooling/e2e/ci/ui-dump.py --self-test
python3 -I tooling/e2e/ci/make-avatar-fixture.py --self-test
bash tooling/e2e/ci/launch-gate-previous-apk.sh --self-test
bash tooling/e2e/ci/run-launch-gate-android.sh --self-test
```

### Proving the gate

**The photo rounds (2026-11-16, not yet run).** Dispatch the workflow on a
branch holding only the gate change over the unfixed app: the MapShell round
must end rc 1 "the photo save was refused after the crop
(avatarPickerUpdateError)" on both API levels; then green on the fixed tree.
One residual: if the foreground service's bounded stop outlasts the whole
uCrop phase, the resume supersedes the hand-off and the unfixed build passes
by luck — the Flutter fake_async test of the same ordering is the
deterministic catch. Record both runs here.

Run it with `candidate_release_tag: v0.1.14`: it must be red twice over — the
launch's crash summary naming `WorkDatabase_Impl`, and the dex check (which
runs after the launch whatever it found) naming `WorkDatabase_Impl` and the
three registrars. Run it with no tag (it builds the branch) on a tree with the
fix: it must be green on every leg. Both are by hand, from the Actions tab:
"Launch Gate (Android, by hand)" (`launch-gate-android-dispatch.yml`), which
runs the Android Gradle dependency job a branch build needs and then this
gate. Re-run a red job only when its class is infrastructure (rc 3).

Not a green proof: `candidate_release_tag: v0.1.13`. Its own fresh leg passes,
but it must upgrade from v0.1.12, whose onboarding the gate cannot drive
offline, so it ends rc 4 (upgrade source failed) — the class working as
intended. Every later candidate upgrades from v0.1.13 or newer.

Recorded on 2026-11-14, before the gate landed (one GitHub Actions run, three
jobs, run 43610601649): the shipped v0.1.14 red at launch with
`NoSuchMethodException: androidx.work.impl.WorkDatabase_Impl.<init> []` and
on the dex check (E4, and E2 for the three ML Kit registrars); the fixed
branch green — fresh to the setup screen and back across a cold restart, and
an onboarded v0.1.13 upgraded in place to the map with its name intact on the
Identity page, every APK passing E1–E5 and N1–N3; v0.1.13 rc 4 as above. The
iOS gate was green with the same fixes in run 43608781380 (fresh and relaunch
legs; no predecessor asset yet).

## iOS

### What runs, and where

| Where | What |
|---|---|
| `ci.yml` → `launch-gate-ios` (every PR and push to main) | `.github/workflows/launch-gate-ios.yml`, job `Simulator launch, relaunch and upgrade`: builds the candidate from the checked-out tree, launches it on a simulator, offline. A release gate job: `scripts/ci/check_ci_verdict.sh` requires it on the tagged commit. |
| `release-build.yml` → `ios-launch-gate` | The same workflow on the tag's tree. TestFlight waits for it; on a tag (only) it uploads the simulator app it launched as `haven-ios-simulator-app`, which `publish` attaches to the GitHub Release with the APKs: every asset goes onto a draft that is published last, because releases are immutable here and a published one takes no new asset (v0.1.16 lost its simulator asset that way). |
| `release-build.yml` → `ios` | `scripts/ci/check_ios_native_pinned.py` on the Swift packages the archive compiled, then `scripts/ci/check_ios_app_loadable.sh` and `scripts/ci/check_ios_app_sdk.sh` on the signed archive's `Runner.app`, before the TestFlight upload. |

Every one of these jobs runs on GitHub's `xcode-27` image and selects Xcode
`latest-stable` with `maxim-lobanov/setup-xcode` before it builds
(owner decision D1, 2026-11-28): from April 2027 App Store Connect refuses an
upload not built with the iOS 27 SDK, and the gate launches what TestFlight
receives. `scripts/ci/check_release_launch_gated.sh` holds the wiring: G9 the
SDK check before the upload, before the launch and after `ios-build.yml`'s
iOS build, each as an unconditional whole-command
step, G10 every iOS-building job on the TestFlight job's runner and Xcode with
the `xcode-NN` label at or above `IOS_SDK_FLOOR`, G11 the XCTest bundle below.
The app targets iOS 15.0.

The gate must run green at least ten times on `ci.yml` before it is relied on as
a required release gate; it is wired as one now (owner decision OD2).

### The build

A simulator cannot run Release Dart: Flutter supports only debug mode there.
The gate therefore builds the **native** side in the Release configuration and
the Dart side in debug:

```
flutter build ios --simulator --debug --config-only
xcodebuild -workspace ios/Runner.xcworkspace -scheme Runner -configuration Release \
  -sdk iphonesimulator FLUTTER_BUILD_MODE=debug SUPPORTED_PLATFORMS="iphoneos iphonesimulator" ...
```

The config pass runs `pod install`, and CocoaPods does not retry adding its
trunk source on a fresh runner (a failed lookup sends it to a single `git
clone`), so the pass goes through `scripts/ci/retry_on_network_failure.sh`: a
failure whose output names a network-level cause (a lost DNS lookup failed
v0.1.15's gate, run 43688120017) is run again, in at most three attempts in
all, each retry marked by a `::warning::`; any other failure fails at once.
TestFlight's `build_release.sh ipa` goes through the same.

So the Rust core is built by cargokit's release profile, Swift with `-O`, and
the Release Info.plist and settings apply; the Dart is JIT. No `--dart-define`
is passed: the receive path is `live_sync_provider.dart`'s `defaultValue`, as in
what ships (`HAVEN_LIVE_SYNC-INTENT: production-default`).

Before anything starts, `check_ios_native_pinned.py` reads the Swift packages
the build checked out (it clones them into `haven/build/ios/SourcePackages`,
`-clonedSourcePackagesDirPath`) and holds them to the two committed
`Package.resolved` files, and `check_ios_app_loadable.sh`, `check_ios_app_sdk.sh
--simulator` (the bundle's own `DTSDKName`, `DTPlatformVersion` and `DTXcode`,
held to `IOS_SDK_FLOOR` = 27, fail-closed) and the SQLCipher logger probe run on
the candidate. On a tag it is also packaged as
`app-ios-simulator.zip` + `app-ios-simulator.zip.sha256` (sha256sum format)
for the release.

### The legs

`tooling/e2e/ci/run-launch-gate-ios.sh` runs them; the XCUITest bundle in
`tooling/e2e/ios-launch-gate/` (a standalone, test-only Xcode project with no
host app) drives the installed `com.oblivioustech.haven` by bundle id, so what
runs is the candidate started by the OS through its production `main()`.

| Leg | Test method | Proves |
|---|---|---|
| fresh | `testFreshInstallThenColdRelaunch` | uninstall, simulator keychain reset, install; Intro → Create → a terminal screen; `terminate()` + `launch()` returns to the same terminal (never Intro) and, when setup is held, the create screen restores the display name the first run saved |
| upgrade source | `testOnboardUpgradeSource` | after another uninstall and keychain reset (so it creates its own identity), the previous release's simulator build onboards offline in its own words |
| upgrade | `testUpgradedCandidateRelaunch` | the candidate installed over it (the installed executable's sha256 equals the candidate's) opens on the same terminal screen with the same name |
| baseline source, baseline | `testOnboardUpgradeSource`, `testUpgradedCandidateRelaunch` | the same two runs from [the baseline](#the-baseline), v0.1.19, when the previous release is newer than it |

The journey is a state machine over labels read from the ARB of the build being
driven (`TEST_RUNNER_GATE_*`): the candidate's from the checked-out
`app_en.arb`, the predecessor's from its tag. `onboardingWelcomeCta` and
`onboardingCreateIdentityCta` are tapped at most once each (and
`locationDisclosureNotNow` for builds that show it); `onboardingFinishSetupError`
ends it as SETUP_HELD and `commonSettings` as MAP;
`onboardingCreateIdentityError` or `onboardingDisplayNameError` fails it at once,
naming the key. After the cold relaunch and the upgrade, the wait for the
terminal fails at once on a screen that cannot be it: Intro always; the held
error or the map when the terminal was SETUP_HELD (a relaunch shows the create
screen with its CTA back to `onboardingCreateIdentityCta`, since the error
appears only after a tap); the create screen or the held error when it was
MAP. Each step requires `app.state == .runningForeground`; each tap
requires `isHittable` (the privacy blur would cover the screen otherwise). All
waits are `waitForExistence`/predicate expectations under named bounds inside
XCTest's 600 s per-test allowance; the runner bounds each xcodebuild run at
900 s itself (macOS has no coreutils `timeout`). Locale is pinned with
`-AppleLanguages (en) -AppleLocale en_US`.

A failure that ends a wait, or finds a wrong screen, says after its reason what
was on screen: `on screen: keys [<ARB keys shown>], <no element | no labelled
element | labelled elements>; app <state>` (`on screen: no snapshot; app
<state>` when the app is not running, its state is unknown or the snapshot
fails), from one snapshot, naming keys only, never a label or the field's
text. `keys [], no labelled element; app runningForeground` is a
process in front that shows no text: the launch screen before Flutter's first
frame, or a frame with none. A key list names the wrong screen. A restored
name that differs says only whether the field was empty. The runner keeps a
transcript line up to 640 characters, so the account reaches the summary whole.

Offline, a current build ends every fresh install at SETUP_HELD: onboarding
waits for the reachability publish (commit 2ee27b08), which cannot succeed
without relays. That proves the process starts and the Rust core loads
(`RustLib.init`, `main.dart`), and that the identity survives a cold relaunch
and an upgrade. The create screen restores the name only for the identity
loaded from the Keychain into the Rust identity manager
(`nostr_identity_service.dart` `_ensureInitialized` → `loadFromBytes`), through
`displayNameProvider` (`identity_provider.dart`): the own profile row in the
encrypted store, else the device-local SharedPreferences copy. The candidate's
onboarding writes the row alone and stops on `onboardingDisplayNameError` when
that save fails, so the fresh leg's relaunch reads its name back from SQLCipher;
a predecessor that also wrote the device-local copy (v0.1.18 does) can be
restored from either. It does not reach the map.

A restore that has not shown the saved name at `Bound.restore` (30 s) is red,
and before the assertion the test prints one fixed word, kept in the summary as
`LAUNCH-GATE-RESTORE <word>`, after watching one more period of the screen's
capped retry (30 s, `kRestoreRetryDelays`):

| Word | The field |
|---|---|
| `LATE` | showed the saved name only after the bound: the restore converged, too slowly |
| `EMPTY` | was empty at the bound |
| `REPLACED` | changed while watched, never to the saved name: a name was restored, but not the saved one |
| `UNCHANGED` | held one other name throughout: no restore landed while watched |

`UNCHANGED` is most likely what the pre-retry create screen left after one
failed identity read (runs 45041909027 and 45921320644, both candidates before
PR #85, whose restore read once and never again; the gate recorded no state
then, so this is inferred, not observed); it cannot tell a read that never
succeeded from one that answered "no identity", which the screen still takes
as final.

### The app's XCTest bundle (RunnerTests)

The legs drive the app from outside and read its semantics, which need no
frame and no scene wiring. On the same booted `iPhone 17` simulator the
workflow builds `haven/ios/RunnerTests` before the legs ("The host settles
first" below; `xcodebuild build-for-testing`, the scheme's Debug test
configuration, derived data of its own, while the legs launch a copy of the
candidate no build writes to), and runs it after them
(`xcodebuild test-without-building -only-testing:RunnerTests`) with the legs'
install and the simulator keychain removed first, so the test host starts as a
fresh install. The legs run even when that build fails. The bundle proves what UIKit wires and only a run shows:

| Test | Proves |
|---|---|
| `testTheSceneShowsTheKeptControllerOnTheOneEngine` | UIKit built the one scene from the manifest's `SceneDelegate`; its window shows the controller `AppDelegate` keeps, on `AppDelegate.flutterEngine`, which holds the plugins (`HavenQrScanner`) — no per-scene controller, no second engine |
| `testTheSceneRendersAFlutterFrame` | the engine started in the background draws a frame once the scene is in front |
| `testPrivacyBlurCoversTheWindowWhileInactive` | no blur is left over the active scene (the one added when the scene connects is gone), the app-switcher blur covers the window from resign until active, is gone afterwards, and returns at the next resign |
| `testALocationEventAfterTheForegroundIsNoLocationLaunch` | a location event in a process whose scene came to the front does not make it a location launch (OD-R1, D4) |
| `testOnlyTheFirstLocationEventBeforeAnyForegroundIsALocationLaunch` | the launch rule's truth table (`AppDelegate.startsLocationLaunch`): only a first location event before any scene came to the front starts a location launch (D4) |
| `testSceneManifestNamesHavenSceneDelegateAndNoStoryboard` | `UIApplicationSceneManifest` names Haven's delegate, one scene, no storyboard |
| `testABackgroundStartIsKeptOnlyUnderTheCurrentConsentAndClearedAtOptOut` | the diagnostic record of background starts (`HavenBackgroundStarts`) is written only while the resume consent holds and is gone after the opt-out's `stopMonitoring()` |
| `testABackgroundStartAgeIsWholeSecondsAndNeverNegative` | a recorded start reads as whole seconds, and a clock set back reads 0, never negative |
| `testDevicePolicyReportsBackgroundAppRefreshAndLowPowerMode` | `devicePolicy` answers the Background App Refresh token and the Low Power Mode flag the Dart reader expects |
| `testTheProcessingTaskIsRequestedOnlyUnderTheResumeConsent` | `HavenBGTaskHandler.requestedIdentifiers` asks for nothing with sharing off, the refresh task alone without the current background consent, and the processing task only with it |
| `testBothBGTaskIdentifiersAndTheirBackgroundModesAreDeclared` | the refresh and processing identifiers are permitted in the built `Info.plist` and its background modes name `fetch` and `processing` |
| `testTheSLCHandlerAnswersEveryRelaunchDelivery` | the SLC handler implements the significant-change, region-exit and visit delegate callbacks (a `CLVisit` cannot be built, so the visit path's shape is held by `check_ios_background_publish.sh`) |

The build is arm64 alone, as the candidate's is: Flutter's CocoaPods helper
turns `ONLY_ACTIVE_ARCH` off for every pod in Debug, so without `ARCHS=arm64`
cargokit compiles the Rust core a second time for an x86_64 slice the arm64
simulator never runs, which took the build and run, then one 35-minute step,
past its cap (run 47470531003). The build has 35 minutes and the run 10, and a
third step reports whenever the build was attempted, so a step killed at its
cap still shows what it reached: a case that started and never passed or
failed is the one the run hung in.

The report is red when the build or the run did not succeed, any case fails,
or no case passed (`check_release_launch_gated.sh` G11). Only xcodebuild's
result lines and cargokit's `Building rust_lib_haven for <target>` lines leave
the two transcripts — paths cut to their file name, UUIDs masked — and they are
scanned (`scan-logs.sh`, `diag`) before they are echoed; nothing of it is
uploaded.

### The predecessor

The newest by version of the non-draft, non-prerelease releases with a plain
`vMAJOR.MINOR.PATCH` tag below the candidate's (a pull request rules out
nothing by version), not yanked for `ios` or `all` in
`scripts/ci/launch_gate_yanked_releases.txt` (`<tag> <platform> <reason>`; a
missing list or a malformed line is rc 2), that carries both
`app-ios-simulator.zip` and its `.sha256`. A newer release without the pair is
passed over: its iOS gate failed, so it never reached TestFlight, and the
release before it is what iOS users upgrade from.

A download that does not match its checksum (release-build.yml verified the
pair before attaching it) and a simulator that refuses to install the build are
infrastructure (rc 3). A `.sha256` that is not one SHA-256 line naming
`app-ios-simulator.zip` alone, an asset that does not unpack to one simulator
`Runner.app` of Haven's bundle id, a tag whose ARB lacks a journey label, or a
build that installs but does not onboard offline is rc 4. Yank it for `ios`
when its asset is unusable; when it did not onboard, only on a crash report, a
failed journey, or the same failure again on a human re-run, because
[a launch that never came up](#a-launch-that-never-came-up) does not show the
build at fault. If no eligible release carries the pair, the run
ends rc 5 after the fresh legs passed and the job succeeds with a notice:
expected until the first release that publishes the asset.

### The baseline

`BASELINE_TAG` in the runner, v0.1.19: the last release whose iOS build stored
the identity key through flutter_secure_storage_darwin 0.2.0. Every build since
the move to flutter_secure_storage 11.x finds such a Keychain item only through
darwin's legacy `kSecAttrAccessControl` fallback (0.4.1+), and once the
previous release is itself an 11.x build the upgrade leg stores no such item,
so the baseline leg is what keeps reading one. It is the upgrade leg again
(`baseline-source`, then `baseline`, each from its own uninstall, keychain
reset and salt), after the upgrade leg passed. It runs when the predecessor is
newer than v0.1.19, so it is skipped, with a summary line saying why, while
v0.1.19 *is* the previous release (true until the first 11.x release ships), on
a candidate tag at or before it, and when there is no usable upgrade source.
`check_release_launch_gated.sh` G14 holds the tag and the call.

Its asset is fetched by tag with the predecessor's checks, before egress is
blocked. A download that does not match its checksum is infrastructure (rc 3,
before any leg runs). A `.sha256` that does not name the zip alone, an asset
that does not unpack to one simulator `Runner.app`, an ARB missing a journey
label, or a build that does not onboard offline is rc 4, after the legs before
it ran. Re-pin `BASELINE_TAG` on the same evidence as a yank
([above](#the-predecessor)), and to an
older release whose identity is still a darwin 0.2.0 item, never to a newer
one: a re-pin for no reason loses the coverage of the build it leaves. A
baseline yanked for `ios` or `all` is rc 2.

### Offline

The simulator shares the runner's network, and a release-native build knows
only production relays, so the run must be offline:

`sudo pfctl -E` (token kept, released with `-X`), three rules in the anchor
`com.apple/haven-launch-gate` — `block drop out quick` for new TCP 443 and 80
(`flags S/SA`) and UDP 443 — asserted present, pf asserted enabled, and the
main ruleset asserted to evaluate `com.apple/*`. The main ruleset is never
reloaded. A probe to github.com must fail to connect within its 10 s bound
at both ends of every stretch of block: before the first leg, before and after
each opening below, and after the last leg that ran (a pass, rc 4 or rc 5 is
offline only if the block held); a probe that connects is rc 3. The block is
released on every exit the runner sees and again by the workflow's
`if: always()` step. On an exit it sees, the runner first uninstalls the app,
bounded and best effort, because the verdict is already decided; after an
attempt killed before that, the workflow's step (`--release-egress`) only lifts
the block, so an app may still be installed when the network returns.
RunnerTests runs after the release, so with a network, on an install no identity
exists for.

**The block opens between legs.** It opens for 120 s before the upgrade leg and
before the baseline leg, and nowhere else (`check_release_launch_gated.sh`
G17), because jobs that held it for the whole drive were lost far more often
than others ([below](#when-the-runner-loses-the-job-inside-the-egress-block)). No Haven
build meets an opening. While still blocked, the runner requires, in this
order:

1. the probe still fails, so the leg that just ended was offline to its end;
2. the app is uninstalled and the keychain reset;
3. `simctl listapps` answers, names `com.apple.Preferences` and does not name
   `com.oblivioustech.haven`: a simulator that stopped answering cannot pass
   for one the app is gone from;
4. `pgrep` answers "no such process" for the app: any other status is an error,
   not an absence.

The last two are asked again for up to 10 s, together, because the list and the
process can outlast the uninstall by a moment; one pass must show both.

Only then are the anchor's rules lifted. pf stays enabled under the same token,
and no state is flushed: a connection belongs to its process, and no Haven
process is alive. The rules are loaded and read back, and the probe must fail
again, before the next install. A step that fails is rc 3, never tried again
because a test case has started by then. An upgrade leg's two runs share one
block, because the source's data must survive between them, so the longest
unbroken block is two xcodebuild runs, not five. Each opening writes one summary
line: the length of the block it ended, and `host reached` or `host not reached`
for the same probe made while open. That changes no verdict, because a network
that is down is not the gate's failure, but an opening that reached nothing gave
the runner no contact either.

The rules drop, not refuse, because the Actions runner shares the host. Its
Listener cancels the job when its own new connections fail: a run-service lease
renewal that fails after a good one dereferences null in its retry
([actions/runner#4635](https://github.com/actions/runner/issues/4635); the
fixes, #4671 and #4806, were unmerged at 2026-12-12), and a broker poll that
fails ten times running ends the message loop, which cancels the job. Either
ends the drive step with "The operation was canceled." alone and no verdict. A
refused connect fails each attempt at once, so under `block return` the renewal
gave up 20–60 s into a refusal; 7 of about 55 gate runs were cancelled
mid-drive, which the runner's source explains and those runs' logs cannot
confirm. A dropped SYN hangs each attempt for a minute or more (60 s in the
upstream report's measurement), so the renewal needs about 320 s of unbroken
block and the broker path close to an hour (each of its ten errors is five
attempts), while a passing run's longest block, one upgrade leg, takes an
estimated 3–5 min: a slow run can still be cancelled, far more rarely. What the
app meets offline changes from a refused connect to one that is never answered;
nothing is exempted from the block. Revert to `block return` once hosted runners
ship a release with the fix for #4635.

A cancel still leaves a reading of its cause: after the egress release, `if:
always()`, the step "Read the runner's cancel cause" runs
`tooling/e2e/ci/runner-cancel-cause.sh`, shared with any lane that blocks the
host's egress; the Android lanes run it from the egress guard's `teardown`,
after the guard is removed, bounded at 10 s. It finds the running Listener,
takes the runner's root from its
executable's path (`lsof` on macOS, `/proc` on Linux; `bin` or a self-updated
runner's `bin.<version>`) and reads every `_diag/Runner_*.log` page for three
lines the Listener writes before the Worker runs the job's last steps
(actions/runner v2.338.2):

- `Catch exception during renew runner job <id>` (`JobDispatcher.cs:793`): a
  run-service lease renewal failed. It is written for the retries before the
  job's first good renewal too, which cancel nothing; after a good one it is
  the #4635 path.
- `… run to finish, cancel any running job.` (`JobDispatcher.cs:217`): the
  dispatcher began shutting down with a job running, which cancels it. The
  message loop shuts it down whenever the loop ends (`Runner.cs:857`), a broker
  poll given up at its tenth error among the ways.
- `RunServer] Catch exception during request` (`RunnerService.cs:103`): a
  run-service request failed and another attempt followed. In the Listener that
  request is a lease renewal, the job message's fetch at the job's start, or a
  forced failure report, so the line alone does not say which. With no renewal
  failure beside it, no renewal ran out of attempts: a renewal that met the
  block and outlasted it leaves exactly this.

It prints one fixed line, `runner diag: lease renewal failure seen|not seen,
message loop shutdown seen|not seen, run-service request retry seen|not seen`
(an annotation when either of the first two is seen), or `runner diag: not
found` when there is no Listener, no log or a log it cannot read — never a
path, a count or log text (Security Rule 15). It says which lines the log
holds, not which one cancelled the job. It never fails the job. On
hosted Linux runners it finds and reads the log (run 51817294543, both Android
gate jobs). On macOS it answered `not found` until 2026-12-26 whatever had
happened (the same run's iOS job): the Listener is an ancestor of every step,
and Apple's `pgrep` leaves its own ancestors out unless told `-a`. With `-a`
it is proven there only by the first run that prints anything else.

### Verdicts, retries, logs

| rc | Meaning | Job |
|---|---|---|
| 0 | every leg passed | green |
| 1 | the candidate failed (product); also a leak the log-privacy gate contained | red |
| 2 | misuse, a missing or malformed yanked-release list, or a baseline yanked for iOS | red |
| 3 | infrastructure, a simulator that cannot launch its own Settings either included | red, after at most one retry, and none once a test case has started |
| 4 | the predecessor, or the baseline, failed as the upgrade source; the verdict line says whether its launch never came up, cause unproven | red |
| 5 | fresh legs passed; no iOS predecessor build | green, with a notice |

A second attempt runs only on rc 3 and only when the first attempt's
transcripts show that no test case started; an assertion is never re-rolled.
A crash is read from new `~/Library/Logs/DiagnosticReports/Runner*.ips` reports
(bug_type 309): the exception type, signal and first code (never the second,
which for `EXC_BAD_ACCESS` is the faulting address), the termination's
namespace, code and terminating process name, and the crashed thread's frames
plus the main thread's when another thread faulted (image name and symbol only)
go into the summary. A leg that started and failed also records, because a
stall and a vanished process leave no crash report: whether the app was still
running after the test, and if so its process in fixed words from `ps`
(running, suspended or exiting; under a minute old or not; whether it had used
any CPU time) and the heaviest path of its main thread from one `sample` (image
and symbol, leaf last); a line when no crash report arrived
within the settle window; and the termination records the simulator's unified
log holds for the app since the leg began (`runningboardd`, `launchd_sim` and
friends: signal, exit code, `OS_REASON_*`, the `RBSTerminateContext` domain,
code, explanation and watchdog event), as fixed phrases with no pid, identity
or UUID; records that name only XCTest's own runner bundle, which every test
installs and ends, are left out. Every leg also notes the host's load averages
just before its test. The `sample` and the log read are each bounded at 25 s, plus a 2 s
kill grace; one cut off there is recorded as still running after 25 s, one that
exits non-zero by its exit status, and a `sample` that exits 0 having written
nothing as such, so a read that never finished reads apart from a refusal;
none changes a verdict. Frame names
are cut to a readable form first: a Rust symbol's trailing `::h<16 hex>` hash
(`sample` prints Rust symbols demangled but hashed) is dropped, a Swift
argument-label list `(a:b:)` is written `(a b)`, and any unbroken run of 32 or
more letters, digits, `+`, `/`, `_` or `$` is clipped to its first 24 and `…`,
so the log-privacy gate does not delete the evidence as a key or a name. The
sample and the log export stay on the runner.

The one uploaded file is `/tmp/launch-gate-ios/launch-gate-summary.log`, written
by the runner (legs, verdicts, allowlisted transcript lines with paths cut to
their last component and UUIDs removed, crash, main-thread and termination
evidence) and passed through
`logscan-gate.sh` (host profile, `diag` sink) before it is echoed; when that
gate does not vouch for it, the runner deletes it. The workflow scans it again
(`scan-logs.sh` against the run's sealed manifest, `diag`) and uploads it only
when that scan passes, so a drive the retry action killed mid-gate uploads
nothing unscanned. Result
bundles, transcripts, crash reports and screenshots never leave the runner:
they hold the screen and the display name. The display name is never printed:
the tests compare it in memory, and across the upgrade it crosses only as a
SHA-256 digest salted with a value drawn per run and never printed.

#### A launch that never came up

XCTest can give up on the launch itself, before any journey step:
`Application '…' does not have a process ID` or `Timed out attempting to launch
app`. In 350 gate jobs with a verdict, 11 launches ended so (7 of about 1,042
of the candidate, 3 of 247 of v0.1.19, 1 of 46 of v0.1.20), none with a crash
report. No build stands out, so the simulator or its host is likely at fault;
that is not proven.

**The host settles first.** A simulator that has just booted keeps the 3-core
runner busy for a long time: its 1-minute load reached 300 to 700 and took 670,
813 and about 1180 s to fall below 12 in the three jobs that waited for it.
Test runs of the two released builds were timed in throwaway jobs (27 and 28
December 2026): of the 42 with a peak load above 400, 8 took 150 s or more
(up to 439 s) and one of those ended in this failure; of the 90 at 400 or
below none took longer than 105 s and none failed. So the job builds the
RunnerTests bundle, work it does anyway, between the boot and the legs, which
used to start at once. That gives the host the build's length, usually about 17
minutes and 7.6 at the shortest of 177 builds; nothing waits for the load
itself, which every leg notes. That the failure is the slowness's far end is
likely, not proven: job 161348729179 ended so again on 27 December 2026, before
this order. A simulator that died during the build is booted again before the
legs, once and with a warning (`docs/E2E_TROUBLESHOOTING.md` failure mode 30);
the legs then start on a host that has not settled.

When such a leg has no crash report and the app's process is still there, the
runner asks the simulator once, for at most 25 s and a 2 s kill grace, to launch
its own Settings (`simctl launch … com.apple.Preferences`):

- Settings does not launch, or hangs: rc 3, "the simulator could not launch its
  own Settings either". A test case had started, so there is no second attempt.
  A build that took the simulator down with it would read the same, so a
  repeat on a re-run is the build's to answer.
- Settings launches: rc 1 for the candidate, rc 4 for the predecessor or the
  baseline, "cause unproven". A simulator that recovered in between reads the
  same as a fault of the build. A human re-runs the job once; nothing is yanked
  or re-pinned on this run alone. The same failure on that re-run is the
  build's: fix the candidate, never re-run it to green; yank or re-pin a source.

With a crash report, or with the app gone, Settings is not asked and the leg
ends as any other failure of that build.

### What iOS CI cannot prove

* **Release Dart.** AOT compilation, `--obfuscate`, `--split-debug-info` and
  tree shaking never run on a simulator. A defect only an AOT build has is
  invisible here.
* **The signed IPA.** The gate launches a simulator build from the same tree,
  not the bytes TestFlight receives. `check_ios_app_loadable.sh` reads the
  archive's dyld closure and the bridge's exports, but nothing starts it.
* **A device.** arm64 device code, provisioning profiles, entitlements on
  hardware, the Keychain's device access groups, the Secure Enclave, real
  background suspension and memory pressure.
* **The App Store upgrade path.** The upgrade leg installs a simulator build
  over a simulator build. An upgrade from an App Store or TestFlight install is
  not run.
* **SQLCipher beyond the name.** The display name is the one encrypted value
  read back offline (the fresh leg's relaunch); circles, locations and the
  MLS store are not. The SQLCipher logger probe is a static check of the
  binary, not a run.
* **The map on a fresh install.** Offline onboarding ends at SETUP_HELD; MapShell
  is reached only when a predecessor ends at MAP.
* **Network behaviour.** The run is offline by construction.
* **A location launch, and scenes the OS manages.** Whether iOS connects a scene
  to a background launch, a scene it disconnects under memory pressure and the
  reopen that re-hosts the kept controller, the first location event that makes
  a process a location launch (including a background-refresh launch's), and
  the blur in the real app-switcher snapshot: device-only, `docs/M7_BACKGROUND_SHARING.md`
  §6 items 2m–2r (DEFERRED). RunnerTests sees one foregrounded process.
* **Other locales and devices.** One simulator model (`iPhone 17`), the newest runtime, en_US.

Before external distribution, install the TestFlight build on a physical
iPhone: fresh install, onboarding, cold relaunch, and an upgrade over the
previous TestFlight build with its data kept.

## When the runner loses the job inside the egress block

Both gates block the runner host's own outbound 80/443: the iOS gate with pf
(`run-launch-gate-ios.sh`), the Android gates with `setup-network-guard.sh
install`, whose block on the host's OUTPUT chain (a DROP since 2026-12-12, a
REJECT before) covers every uid. The runner
agent is on that host. Its listener renews the job's lock every 60 s. An
established connection passes the block, so only a renewal that needs a new one
meets it, and when the block starves that renewal, actions/runner v2.338.2's
run-service `RenewJobRequestAsync` (`src/Runner.Listener/JobDispatcher.cs`)
reads `request.LockedUntil` from a `request` it never assigns. The renewal
task faults, the listener abandons the job, and the job ends `cancelled` in
the blocked step, with the runner's `The operation was canceled.` and no
verdict. That chain is read from the runner's source and from correlation; no
runner log has shown it yet. The losses measured below all happened while both
blocks refused the connection, which failed a renewal at once. Both now drop it,
so a renewal fails only after about 320 s of unbroken block ("The host's egress
guard drops, never refuses" under Android, and "Offline" under iOS): such a
loss is rarer, not ruled out.

**Measured.** Over the 282 CI runs created 2026-11-14 to 2026-12-09, 19 jobs
ended this way, each in a step that installs a host-wide block: 16 iOS launch
gates, 2 Android launch gates (API 34) and one `E2E Core Flow (Android)`. The
first was on 2026-11-16. What the run reports depends on what finished first.
An attempt concludes `cancelled` when the run was cancelled, and also when its
first non-success job to finish was a cancelled one. Of the 18 launch-gate
cases, 11 concluded `cancelled`. The other 7 concluded `failure`, because a
genuine failure finished first.

**The other form: contact lost.** Since the iOS block drops instead of
refusing, the iOS gate loses jobs another way. The job ends `failure`, its last
step still `in_progress`, with no log and one annotation, `The hosted runner
lost communication with the server` (failure mode 10 in
[E2E_TROUBLESHOOTING.md](E2E_TROUBLESHOOTING.md)). Each job counted once, to
2026-12-26:

| Jobs | Count | Lost |
|---|---|---|
| gate, five xcodebuild runs in one block, since 2026-12-13 | 41 | 9 (22 %) |
| gate, three runs or fewer, since 2026-12-13 | 77 | 3 (3.9 %) |
| other `xcode-27` jobs, since 2026-12-04 | 2,127 | 4 (0.19 %) |

The block is the likely reason, not a proven one: a lost job leaves no log,
seven of the nine losses fell on one day, and without that day five runs and
three do not differ measurably. The openings between legs ("Offline" under iOS)
rest on one of two readings that fit the same losses:

* contact lapses under a long block, and is refused once it returns: shorter
  blocks help;
* the END of the block is what loses the job. Three jobs went silent within
  about 15 s of the release, and three to five more fit. If lifting the rules
  is itself harmful, the openings do it three times where the gate did it once,
  and make this worse.

Linux lifts its rules the same way and has lost no job this way, so the first is
likelier. What decides it, per lost job: `completed_at`, less 2,700 s (the server
appears to give a job up about 45 min after its last contact), less the start of
`Launch the candidate offline`; the block lengths in the summaries of jobs that
survived say when an opening falls. **If two losses fall at an opening, revert
the openings.** They are accepted after 15 five-run gate jobs in a row with no
loss, each opening `host reached`, over at least three days because the losses
cluster by day; the old rate gives that about a 2 % chance.

**What happens now.** Nothing re-runs such a job by itself: it stays red until
a person re-runs it (owner decision D7, docs/CI_RESTRUCTURE_PLAN.md §7). Until
2026-12-26 a workflow re-ran one once.

**Telling such a loss apart.** GitHub records the same `cancelled` for a
concurrency cancel, a person's cancel and a job that ran out its
`timeout-minutes`. It is certainly a runner loss when all of these hold:

* the job is the attempt's only `cancelled` job, and another job, created before
  it ended, finished `success` or `failure` after it: a run-level cancel stops
  every job in progress or queued. These two rules admitted all 19 cases above
  and refused all six run-level cancels that could have passed for one;
* its first cancelled step is one that installs a host-wide block;
* it ran for less than its job cap.

A real loss can also fail them: two gates lost in one attempt, a gate no other
job outlived, a loss in the last minute of the cap, or one in a later step while
the block is still installed. Then a person decides from the job's log and
annotations.

A re-run keeps the run's ref, so re-running an old run joins the concurrency
group of a newer run for the same ref and cancels it. Read the newer run
instead.

**Unproven:**

* The fault chain above is read from the runner's source and from
  correlation. No runner log has been read, so none has shown it.
* Why macOS gates are hit so much more often than Linux ones.
* Whether hosted runners take the run-service branch every time.
* What a job-level timeout records. No job in the survey ran out its job
  cap. actions/runner v2.338.2's sources do not contain the phrase
  `has exceeded the maximum execution time`, so it is believed to be a
  server-written annotation, and the log to carry only the runner's
  cancellation line. A step that runs out its own cap concludes `failure`, not
  `cancelled` (job 145314202302).

## Upgrade from the previous release's state

Both gates' upgrade legs run offline and read back only the screen, the
display name and the photo, so an update whose code cannot open what the
previous release stored — an MDK bump, a schema migration, a SQLCipher
parameter — would pass them with an empty circle list. The core-level check
is `haven-core/tests/upgrade_from_release_e2e.rs`, run by every job that runs
haven-core's suite (`haven-core-suite`, `rust-coverage`), and its other
direction is the mixed-version exchange below.

**What it proves.** Each directory under `haven-core/tests/fixtures/upgrade/`
holds, from one release's own code: one member's stores exactly as that
release keeps them (`session-v2.sqlite` and `circles-v2.db`, SQLCipher-encrypted
under fixed test keys, the MLS key read through the keyring as the app reads
it), its founder's stores, and the three events the member had not yet seen —
a location in its epoch, a commit removing the third member, a location in
the next epoch. The test opens them with the current code through the open
`CircleManager::new` is — the same stores, keys and storage options — with
clocks and a relay map the test sets
(`CircleManager::new_as_shipped_for_test`), so every migration and first-open
pass runs, and requires: both stores opened, not re-created (each file's
SQLCipher salt is unchanged), no storage reset run and no hold of the session
left refused; the circle listed, live, with its roster, epoch and relay; the
peer's last-known fix, a petname, an unsent profile edit and an added inbox
relay still there; then, in that same session, the three events decrypted and
applied in order, and a location sealed and acknowledged by the circle's
relay, which was sent it once and no other relay at all; and that event, as
the relay holds it, read by the founder's store, opened the same way. Each
relay a store names is a loopback relay of the test's process. The same
checks run on a world the current code builds, so the generator
(`haven-core/tests/upgrade_world/mod.rs`) cannot rot.

**The other direction: a member who has not updated.** During a staged
rollout a circle mixes both releases, and the test above runs only the
current code. The promise is that the previous release's code reads a
location and applies a commit this build writes, and the reverse, for one
release back: `scripts/ci/mixed_version_exchange.sh` runs the *release peer*
of the newest fixture by version — the previous release;
`haven-core/examples/release_peer.rs`, built from that release's own commit —
against the current code (`haven-core/examples/mixed_version_exchange.rs`). A
peer two or more releases behind is not exercised: older fixtures stay for the
test above and are never built as peers. The current code opens the
member and takes in the transcript; only the release's peer ever opens the
founder's stores, takes in what it is handed on a clock reading each event's
instant, and reports on stdout, as JSON (`tests/upgrade_world/peer_protocol.rs`),
what its own parser read and the pin its last-known store keeps. Each side
admits the other's events as the app's relay boundary does, with
`Event::verify()` (id and signature, Security Rule 16), the release with its
own nostr code, and a refusal fails the step. Required, in
order: (a) a location the current code seals is read by the release as that
fix, at that epoch, and pinned; (b) a commit the current code makes is applied
by the release, to the same epoch and roster; (c) a location in that epoch is
read the same way; (d) a location the release seals is read by the current
code; (e) a relay-list change the release commits is applied by the current
code, to the same epoch and list; (f) a location after it is read by the
release. The member is no admin, so (b) is the epoch-rotation repair the user
asks for, a self-update — the shape of the post-join self-update every joiner
makes; its gates want a day of quiet since the last epoch change, so it is
made on a clock a day ahead. The same exchange
runs on a world the current code builds, with the current tree's peer, so
neither side rots between releases. It runs in `rust-check.yml`'s
`haven-core-suite` job after the suite — a job the release gate requires
(`check_ci_verdict.sh`) — appended to the transcript that job scans for
identifiers; it prints step names and verdicts, and a failure prints the
exchange's own fixed text or a world helper's panic, which renders Haven's
redacted errors or a keyring, decoding or I/O error that names no key, id or
fix; every key, id and fix stays in files and pipes. `check_release_launch_gated.sh` G13 holds the steps,
since a step that stopped running it would leave no other trace. A failure
names its step and what the release did with the event: the fix belongs in
the current code, or in a change that reads both ways, never in a fixture or
its peer.

Each fixture's `release_peer.env` names the release's commit, the Rust
toolchain that tag pinned in its `scripts/ci/coverage_toolchain.env` (so a
newer `stable` cannot break an old tag's build), and the patches, applied in
order, that add the peer's test-side files to that commit (nothing of the
release's own source changes). Both `peers` and `run` first require that commit
to be the one the fixture's tag peels to, read with
`git ls-remote --tags origin` (a shallow checkout may hold no tags; an origin
that cannot be read fails the step), so neither a wrong recipe nor a cached
peer can stand in for the release. `peers` then exports that commit's tree
(fetching the commit into a shallow checkout), checks the toolchain against
the tag's own pin, applies the patches, and builds with
`cargo +<toolchain> build --locked` in a target directory of its own. A peer
is immutable for its recipe, so CI caches it with `actions/cache`, saved only
on main like every cache here and keyed on that fixture's recipe, its patches
and the script (`mixed_version_exchange.sh key`); a run therefore builds at
most one peer cold, whatever the number of fixtures, and a miss or an eviction
rebuilds it, never skips. A kept peer whose stamp does not match its recipe is
rebuilt, and `run` fails, never skips, without a fixture or without its
peer.

**What it does not prove.** It is a core-level proof, not a device upgrade:
nothing of the Flutter layer, the platform keyring or secure storage, the
tile cache (`tiles-v2.db`, a cache whose loss costs nothing) or the FFI's key
minting runs. The exchange covers locations both ways, a self-update and a
relay change, one release back, and no Welcome: the release's peer holds only
the founder's identity, already a member, and this build's member is no
admin, so an older release joining a circle this build creates or invites it
to is not proved. A fixture's locations pass their NIP-40
`expiration` minutes after it is written, and expiration is no receive screen;
the test takes each event in with the member's own clock reading the instant it
was made (`upgrade_world::Member::receive`), steps MDK's convergence clock
instead of waiting for it, and reads the last-known store at the fixture's own
instant, so the calendar cannot age a fixture. A receive change that judged
events by the system's clock would fail it at the first location: fix that
change, never the fixture.

**Which releases must survive.** Every release from v0.1.13 on keeps its
stores under the names Haven uses today (`session-v2.sqlite`, `circles-v2.db`),
which the one-time storage reset (`haven-core/src/storage_reset.rs`,
`hard_reset_first_open.rs`) never touches: an update from any of them must
keep every circle. Only installs from before v0.1.13 are reset on purpose.

**At each release**, add that release's fixture, made by its own code, once
it has shipped. The next tag enforces it: the step after the checkout in
`release-build.yml`'s `gate` job, before anything is built or published, asks
`tooling/e2e/ci/launch-gate-previous-apk.sh predecessors` for the release each
launch gate upgrades the tag from — the newest published, non-prerelease
`vMAJOR.MINOR.PATCH` below the tag by version, once with the Android yanks of
`scripts/ci/launch_gate_yanked_releases.txt` and once with the iOS ones — and
`scripts/ci/check_upgrade_fixture_present.sh` fails unless each has its
directory with `README.md`, `world.json`, `transcript.json`, a
`release_peer.env` whose patches the directory holds, and both sides' two
stores. So a release yanked for `all` needs no fixture (the gates skip it
and nobody runs it); one yanked for one platform still does, since the other
platform's users run it, and the older release the first platform falls back
to must have one too. The rule is the gates' own, so the step re-runs the same
on a tag re-run (the tag's own release, draft or published, is never its
predecessor); a pre-release tag compares by its version; a hotfix numbered
below a newer release (v0.1.20 after v0.2.0) needs the fixture of the newest
release below its own version; a manual dispatch has no tag and requires
nothing. `check_release_launch_gated.sh` G12 holds the step and that no job runs
before it. When it fails with `release vX.Y.Z has no upgrade fixture`, make
that fixture as below, commit it, push it to main, and tag the new tip: the
gate reads main's CI verdict for the exact tagged commit.

```bash
git worktree add --detach ../prev-release/vX.Y.Z vX.Y.Z
cd ../prev-release/vX.Y.Z/haven-core
CARGO_TARGET_DIR=../../target-vX.Y.Z cargo run --example upgrade_fixture -- /tmp/upgrade-vX.Y.Z
```

The build directory must be the tag's own: cargo names a path crate's
artifact by its place in its workspace, so a `CARGO_TARGET_DIR` shared with
another checkout links whichever `haven-core` was built there last.

If the tag predates the generator, copy `haven-core/tests/upgrade_world/`,
`haven-core/tests/helpers/` and `haven-core/examples/upgrade_fixture.rs` from
this tree into the worktree first, adapting them to that tag's API (keep the
change small and commit it beside the fixture). Copy the output to
`haven-core/tests/fixtures/upgrade/vX.Y.Z/` with a `README.md` naming the tag,
its commit, the command, the generator source used and each file's SHA-256, as
`v0.1.19/README.md` does. Never regenerate a committed fixture with newer
code: that would test the new code against itself.

Write its `release_peer.env` as `v0.1.19/release_peer.env` is written: the
tag's commit, the `HAVEN_COVERAGE_RUST_TOOLCHAIN` of the tag's
`scripts/ci/coverage_toolchain.env`, and `RELEASE_PATCHES=""` when the tag
already carries `examples/release_peer.rs` and `tests/upgrade_world/` (every
tag cut after they entered the tree). An older tag needs the files as patches
that only add them, adapted to its API, as `generator.patch` and
`release_peer.patch` add them to v0.1.19. Keep `peer_protocol.rs` readable by
the current code: it is the wire between releases, so a field is never renamed
or given another meaning, and a new one is optional. Then run the exchange
before committing:

```bash
bash scripts/ci/mixed_version_exchange.sh peers /tmp/release-peers
bash scripts/ci/mixed_version_exchange.sh run /tmp/release-peers
```
