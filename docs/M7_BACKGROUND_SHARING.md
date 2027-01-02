# M7 — Background Location Sharing (self-owned background catch-up)

> **Pin note (2026-12-30).** This is a dated record. Haven now pins MDK v0.24.0 and drives MDK's own
> session runtime: what is true today is in `CLAUDE.md`, `haven-core/SECURITY.md` and
> `docs/MDK_UPSTREAM_TRACKER.md`; names and line numbers below are those of the day each entry was
> written.

**Status:** M7 + M7-E **DONE** (2026-07-05); flags **LIVE on both platforms**
(`backgroundCatchupEnabled=true`, iOS mirror true-by-default). Since 2026-11-26 (owner-directed,
OD-R2) Android's boot/update restart of the sharing service is Haven's own `BootResumeReceiver`
under the resume rule, not the plugin's `RebootReceiver` + `autoRunOnBoot` (both removed). The only remaining item is a one-time physical-iPhone `BGAppRefreshTask` and
`BGProcessingTask` fire (§6 owner checklist — `BGTaskScheduler` cannot fire on the Simulator). Ships behind the
compile-time `backgroundCatchupEnabled` flag; **`liveSyncEnabled` (the persistent live-sync engine)
is M11-owned and was still `false` when M7 shipped** — M7 does not flip it. It has defaulted to
**`true`** since M11 Phase B (`live_sync_provider.dart:29-32`, `bool.fromEnvironment('HAVEN_LIVE_SYNC',
defaultValue: true)`, pinned by check 14b in `scripts/ci/check_m7_native_wake_guards.sh` — cited by CHECK NUMBER
because the line range this once named (`:1239-1257`) had drifted onto an unrelated log-case fixture by 2026-09-09).

Migration context: `docs/WN_RELAY_EPOCH_SYNC_MIGRATION.md` (M7 ≈ the self-owned background-delivery
milestone; the former M3/M6/M8 docs are now appendices in that master plan). Siblings:
`docs/M11_ROLLOUT.md`, `docs/E2E_TROUBLESHOOTING.md`.

Architecture at a glance: **OS-scheduled-wake, single-process; no wake handler seals or publishes a
location (the sweep it runs receives, then sends a circle's change where it was permitted to).
MIP-05 push REJECTED on privacy.** Since 2026-11-26 (owner-directed, OD-R1) a process iOS relaunches
for a LOCATION event, under Always and the current background disclosure, also resumes the user's own
sharing — not from a wake handler, but through MapShell's burst plane. Since 2026-11-28 (owner
decision D4, with the UIScene migration) a location launch is any process no scene has brought to the
front at its first location event, which includes the fix iOS delivers when a background-refresh
launch restarts significant-change monitoring, so such a launch can resume sharing without movement (`haven-core/SECURITY.md`
"Scheduled background wakes (M7)"). Since 2026-12-11 the same holds for a `BGProcessingTask` launch
(`app.haven.resume`, idle-time only), and a visit (monitored only under the current consent) is a
third location relaunch source beside significant change and the region. The device wakes itself and fetches from the same relays it already uses — zero new
observer, zero new metadata channel. The one hard problem — writer-exclusion — is solved by a
process-global Rust `WRITER_LOCK` (§B). Nothing runs in the background after the user opts out (§C).

---

# Part I — M7 background sharing (approved plan)

*The approved master plan (research → draft → 4 independent reviewers, all APPROVE_WITH_FIXES,
architecture choice unanimous). Every must-fix is folded in below. The single material correction
versus the first draft is §B (writer-exclusion): the draft's "WorkManager shares the FGS's in-memory
gate" was **false** and is replaced by a real process-global Rust lock that all MDK-write paths
acquire.*

## §A. Architecture decision

**Recommendation: (i) OS-scheduled-wake, strict single-process, receive-only. Reject (ii) MIP-05
push. Adopt (iii) hybrid only as "FGS/alive-process owns the active window, a scheduled floor fills
the dead-process gaps" — no push tier.** Deciding lens = the owner's non-negotiable: *no third party
learns who-shares-with-whom, when, or how-often.*

### (ii) MIP-05 push — REJECTED (all four reviewers, security = CRITICAL)
Confirmed in `whitenoise-rs/src/whitenoise/push_notifications.rs` + `Mip05FirebaseMessagingService.kt`.
Requires a notification server + FCM/APNs. Even with a blank encrypted payload:
- **FCM/APNs (Google/Apple, US) always see** a stable per-device push token **and the exact timestamp
  of every wake** = every time someone in one of your circles published a location. A direct
  who/when/how-often signal tied to a device identity on a US third party — strictly more than a
  relay (which sees only a REQ from a pubkey).
- **The notification server sees** sender pubkey, per-server fan-out batch size (≈ circle member
  count), and cadence.
- **Not neutralizable:** self-hosting removes the push server but **cannot remove APNs/FCM** as the
  mandatory silent-delivery transport; rotating tokens reduce linkability but never remove
  wake-timing.

Fork-safety note: push would actually be the *safer* wake trigger (carries no MDK-write obligation).
The rejection is **purely privacy-driven**, and privacy is the deciding lens. Rejected before any
reliability comparison.

### (i) OS-scheduled-wake — RECOMMENDED
No push server, no FCM/APNs, no token. The device wakes itself and fetches from the same relays.
Third parties learn **exactly what foreground operation already reveals** — a relay sees a REQ from a
pubkey. Strict non-regression at the relay/third-party layer.
- **Android:** `flutter_foreground_task` FGS (already integrated, `foregroundServiceType="location"`)
  owns the active window; a `WorkManager` ~15-min periodic floor that runs **only when the FGS is
  dead**; `RebootReceiver` restarts the FGS after reboot when sharing is enabled. *(Superseded
  2026-11-26, OD-R2: Haven's own `BootResumeReceiver` restarts it after a reboot or an update only
  under the resume rule — current disclosure, location grants, "Allow all the time" on Android 11+ —
  and otherwise posts a resume notice.)*
- **iOS:** No push. Keep `UIBackgroundModes` + existing CLLocationManager retention; add
  Significant-Location-Change (SLC) relaunch + `BGAppRefreshTask` floor for the receive-only path.
  OS-local; no server sees anything. *(Since 2026-11-26, OD-R1: the wake handlers still share no location;
  a location relaunch under Always with the current disclosure resumes sharing via the burst plane.)*

**Accepted tradeoff:** worst-case latency bounded by the floor (Android ~15 min WorkManager minimum;
iOS BGTask best-effort minutes–hours; SLC on ~500 m movement). Acceptable for a location app (peers
publish every ~72–168 s; the FGS covers the Android active window; iOS keeps the main isolate alive
while actively sharing). We trade marginal latency for zero metadata leakage.

**Honest residual observability (LOW):** a scheduled background REQ makes the *wake cadence* visible
to the **relay** as a periodic REQ from the user's pubkey (same as foreground, but now also while
backgrounded), and on-device "sharing is active" remains visible via the FGS notification (Android)
or the status-bar indicator plus the Settings → Location Services attribution (iOS), and via battery
attribution on both. Since P3 the iOS indicator is tier-dependent and the difference is user-visible:
under When-In-Use, a provisional Always and iOS 17 Always it is the **blue bar**; under a positively
confirmed Always it is the **status-bar arrow**, and the arrow plus the Location Services listing are
then the whole of the on-device signal. **Not** a third-party regression (the relay already sees the
pubkey) and inherent to any self-wake model; documented so it isn't mis-sold as invisible.

## §B. Writer-exclusion — the corrected core (THE fix for the revert)

**The hazard (re-confirmed CRITICAL by marmot + rust):** the FGS foreground loop is an **authoring**
MDK writer — `_publishCycle` → `encryptLocation` → `mdk.create_message` (ratchet/DB write,
`manager.rs:~2249`) and the receiver auto-commit inside `fetchMemberLocations` (self-authored commit
finalize). Both `circles.db` and MDK's `haven_mdk.db` are **rollback-journal, `busy_timeout=0`**
(confirmed `storage.rs:313-319`). If a background sweep holds `haven_mdk.db` when the FGS authors, the
FGS write gets `SQLITE_BUSY` → MDK records `Failed` → **never reprocessed → dropped membership commit
= fork on the writer side.** The receive-only sweep's four barriers protect the *sweep*, not the
*other* writer.

**Why the draft's fix was wrong (flutter + rust, HIGH):**
- The FGS authoring writer runs in a **separate Dart isolate with its own `CircleManagerFfi` /
  `CircleStorage` / `Mutex<Connection>`** and **never starts a LiveSyncCore**, so `static SESSION` is
  empty there and it holds **no** `MlsWriteGate`. WorkManager's `BackgroundWorker.kt` spawns a
  **brand-new `FlutterEngine`** → its own Rust runtime → `SESSION=None`. **There is no shared
  in-memory gate to serialize through.**
- `isRunningService` is a **TOCTOU liveness read** (MethodChannel). The FGS can (re)start
  (START_STICKY auto-restart, foreground resume) in the window between the check and the worker's
  first MDK write.

**The fix — one process-global advisory writer lock in Rust (unifies Android + iOS):**

1. **`static WRITER_LOCK: std::sync::Mutex<()>` (or `parking_lot::Mutex`) in the FFI layer.** It is
   process-global: a Rust static lives **once per OS process** and is shared across **all
   isolates/engines** in that process (both the FGS isolate and the WorkManager engine on Android;
   both the foreground and the SLC/BGTask headless engine on iOS load the **same** Rust dylib). This
   is the enabling fact — it works **even when `SESSION` is empty** (cold wake), which is exactly when
   the in-memory gate cannot.
   - **Type is `std::sync`/`parking_lot`, NOT `tokio::sync::Mutex`** (rust, HIGH): the authoring FFI
     methods are sync (`#[frb(sync)]`/`spawn_blocking`); acquiring a tokio async mutex from a
     sync/blocking context deadlocks/panics.
2. **Every MDK-write path acquires it.** Enumerate exhaustively and pin with a test that fails if a
   new MDK-write entrypoint is added without it:
   - **Authoring (priority writer): acquire blocking `lock()`** — `encrypt_location`/`create_message`,
     `self_update`, `add_members`(+welcomes), `remove_members`, `update_admins`, `update_relays`,
     `self_demote`, `finalize_pending_commit`, `clear_pending_commit`, `converge_commit`, and the
     receiver **auto-commit finalize** path. **The FGS authoring path takes nothing today — it MUST be
     modified to take this lock** (a change to the *existing, shipping* foreground publish path — see
     risk note).
   - **Background sweep: acquire `try_lock()`** — `run_catchup_all_circles`/`decrypt_receive_only`.
     On contention → **no-op + re-fetch next sweep** (lossless via the contiguous-prefix cursor). Held
     only for the brief stage/decrypt op.
3. **`isRunningService` (Android) / `isForegroundActive` (iOS) stay as cheap fast-path bails** (skip
   booting a Rust runtime when the FGS clearly owns receive) — **battery optimization, not the safety
   mechanism.** Exclusion is proven by the lock, not the branch, so the TOCTOU window is closed: even
   if both isolates believe they should run, the lock serializes them and the loser yields losslessly.
4. **`gate` argument stays `None` in the floor path** (documented): the sweep's fork-safety for the
   *sweep* side comes from the four Rust barriers (`has_pending_commit` fail-closed pre-decrypt;
   never-author; MDK `OwnCommitPending→CompetingCommit→Skipped` backstop; contiguous-prefix cursor).
   `WRITER_LOCK` is the *writer* exclusion for the concurrently-(re)starting FGS.

**Defense-in-depth (NOT the fix): `PRAGMA busy_timeout=2000` on `circles.db`** (per-`CircleStorage`
instance, `apply_hardening_pragmas`). It only prevents the **marker table**
(`has_pending_commit`/`mark_group_staged`) from spuriously failing-closed/aborting a legitimate stage
under brief contention. It does **nothing** for the actual fork hazard (contention on MDK's
`haven_mdk.db`, which stays `busy_timeout=0`, pristine). Only `WRITER_LOCK` excludes the MDK-DB
collision.

**M4 assertion (rust, precedes M7-C/D):** a unit test asserting `circles.db` is rollback-journal
(`PRAGMA journal_mode` ∈ {`delete`,`truncate`}, not `wal`) and MDK's DB `busy_timeout` is 0, so the
concurrency argument cannot silently drift if a future change flips journal mode.

> **Correction (2026-08-28, Dark Matter): the MDK-DB half of the hazard above no longer applies.**
> Everything §B says about `circles.db` stands. What has changed is the OTHER database. The
> pre-Dark-Matter `haven_mdk.db` really was rollback-journal with `busy_timeout=0`, which is why a
> concurrent writer's `SQLITE_BUSY` was a fork hazard rather than a wait. Its replacement,
> `session.sqlite` under `storage-sqlite`, opens with **WAL journalling and
> `busy_timeout = 5000`** (`SqliteStorageOptions::default()`, `storage-sqlite/src/connection.rs`
> ~361-375, applied in `apply_operational_pragmas` ~506-532), and every multi-write transition goes
> through **`BEGIN IMMEDIATE` with capped exponential backoff** (`begin_immediate_with_retry`,
> ~262-280), surfacing an exhausted retry as the *transient* `StorageError::Busy` rather than a
> fatal backend fault. So contention on the MLS database is now a bounded WAIT with a typed
> transient error, not a silent `Failed` record.
>
> Read §B's `busy_timeout=0` claims (the paragraph above, and the hazard statement near the top of
> this section) as **historical**: they describe the database this milestone was designed against,
> and they are kept because the `WRITER_LOCK` design they justify is still what shipped. The
> file-name and pragma citations are stale; the M4 assertion's MDK half no longer describes the
> engine's DB. `WRITER_LOCK` remains correct and remains the exclusion for `circles.db`, whose
> pragmas are unchanged — this correction narrows the *justification*, not the mechanism.
>
> Practical consequence, recorded because Unit B of
> `docs/BACKGROUND_SHARING_FAILURE_ANALYSIS.md` depends on it: a SECOND connection to
> `session.sqlite` is now a supportable thing to hold (WAL admits one writer plus readers, and the
> busy timeout makes an overlap a wait). Unit B holds exactly one such connection, for the
> stuck-convergence-input sweep, and serializes every access behind the session mutex — see
> `SessionManager::message_store` for why that is not a second `AccountDeviceSession` under
> Security Rule 14.

> **Scope/risk call-out:** unlike the reverted draft (all-new inert code), this design **modifies the
> existing, shipping foreground FGS authoring path** to acquire `WRITER_LOCK`. The lock is held only
> for the brief duration of each MDK write and the background side is the only one that ever yields,
> so foreground publish latency is unaffected in practice — but it is a change to live code, covered
> by the existing foreground-publish tests + the on-device no-fork matrix.

## §C. Privacy — nothing runs in the background after opt-out

Confirmed gap that caused the 2026-07-02 REJECT: `BackgroundSharingNotifier.setEnabled(false)`
(`background_location_provider.dart:179-188`) only flips a bool + persists `kBackgroundSharingKey`; it
cancels **nothing** native. `deleteIdentity` wipes markers/cursors but has **no** scheduler teardown.

- **C1 — `disableBackgroundScheduling()` (new, idempotent), fired from BOTH `setEnabled(false)` AND
  `deleteIdentity`:** `Workmanager().cancelAll()` + `BackgroundLocationManager.stopService()` + iOS
  `stopSLC()` + `BGTaskScheduler.cancelAllTaskRequests()` + clear `kBackgroundIdleKey` /
  `kForegroundActiveAtMsKey`; on delete additionally `wipe_all_staged_commits()` +
  `reset_all_sync_cursors()` (both already exist).
- **C2 — durable-intent re-check as the FIRST executable step of every wake** (after the plugin
  registrant), reading `kBackgroundSharingKey`; if false → clean no-op with **zero** FFI/relay
  activity. `isBackgroundIdle()` encodes liveness, NOT user intent, and must never gate opt-out.
- **C3 — `CatchupService` is the single chokepoint** (rust): it hard-returns when
  `kBackgroundSharingKey` is false, so even a leaked/OS-queued wake cannot reach the FFI. (Do **not**
  push a bg-sharing flag into Rust — keep `run_catchup_all_circles` a pure receive primitive; intent
  is a Dart-policy concern.)
- **C4 — disable-mid-session:** toggling sharing OFF while the app is paused must **stop the running
  iOS 90 s `_receiveTimer`** and gate the foreground resume sweep on intent — not just stop the
  publish stream. Test: zero further catch-up sweeps after a mid-pause disable.
- **C5 — locked-device fail-closed (already enforced):** `has_pending_commit` fails closed
  (`manager.rs:2801`); `run_catchup_all_circles` no-ops to an empty outcome pre-first-unlock
  (`catchup.rs:132`). Device test: a pre-first-unlock wake is a clean no-op (no crash, no partial
  decrypt, no REQ before the key is available).
- **C6 — presence-only across FFI (already true):** outcomes carry only counters; errors route
  through `redact_hex_sequences`. No group-ids/pubkeys/coords cross FFI. **No new FFI metadata in this
  milestone.** Extend the no-key-logging discipline + a CI grep guard to the **new Kotlin worker and
  Swift SLC/BGTask handlers** (new attack surface).

> **NOTE:** these §C **C1–C6** are the *privacy-teardown* contract. They are DISTINCT from the CI
> runtime-proof "**D6 Phase C1/C2**" in Part II (pending-wipe no-op / no-network-after-disable
> emulator phases). Do not conflate.

**Net guarantee:** after disable, (a) all schedulers are cancelled, (b) any wake already queued by the
OS re-checks intent and no-ops before any relay fetch or FFI call, (c) the `CatchupService`
chokepoint is a third backstop. The app performs **zero** background relay activity post-disable —
proven on device (§F, hard gate).

## §D. Per-platform concrete steps (COMPILED vs INERT, CI-break risk)

### Android
Files: `AndroidManifest.xml`, `pubspec.yaml`, new `background_catchup_worker.dart`, edits to
`background_location_provider.dart` / `background_location_manager.dart`, `identity_provider.dart`.
1. **`workmanager` dep** — *COMPILED.* Pin a known-good version; run `android-build` before merge
   (transitive AGP/Gradle conflict risk).
2. **`callbackDispatcher`** exact order (flutter, HIGH — the intent read must precede `executeTask`):
   `(1) WidgetsFlutterBinding.ensureInitialized()` → `(2) DartPluginRegistrant.ensureInitialized()` →
   `(3)` read `kBackgroundSharingKey`; if false `return Result.success()` → `(4)`
   `FlutterForegroundTask.isRunningService`; if running `return Result.success()` (fast-path bail) →
   `(5) Workmanager().executeTask(...)` whose body calls **only**
   `run_catchup_all_circles(receive_only:true)` (which internally acquires `WRITER_LOCK.try_lock`).
   Do **not** rely on `executeTask` to init the binding (it does so too late for step 3).
3. **`RebootReceiver`** (flutter, HIGH): drop `tools:node="replace"` from **RebootReceiver only** (it
   strips the plugin's `BOOT_COMPLETED` intent-filter); keep it on `RestartReceiver` (do not re-enable
   ANR/kill restarts). Pair atomically with `autoRunOnBoot:true` in `ForegroundTaskOptions` inside
   `BackgroundLocationManager.init()` (the native receiver reads this from SharedPreferences).
4. Permissions: `RECEIVE_BOOT_COMPLETED` (for the receiver); `INTERNET`/FGS already present.

**Amendment (P1, power-efficiency phase 1 — landed, not planned).** Two facts about the Android
backgrounded state changed, and both are properties of the UI isolate rather than of the worker:

5. **The UI isolate's location stream is RELEASED at pause.** `MapShell._onPaused` calls
   `GeolocatorLocationService.suspendStream()` (`map_shell.dart:1319-1324`) BEFORE the ownership
   write `markForegroundActive(active: false)`, so this isolate has let go of GPS before the
   foreground service is told to take over. The call is gated by the keep rule
   `shouldKeepLocationStreamWhilePaused({backgroundSharingEnabled, isIOS}) => bg && isIOS`
   (`location_provider.dart:35-38`) — never by a raw platform branch, which
   `scripts/ci/check_android_location_power.sh` check (8) refuses — so on Android it fires in BOTH
   toggle states. Before P1 the UI isolate's `getPositionStream` registration (1 Hz, 1 m) was never
   cancelled and ran for the whole backgrounded period ALONGSIDE the service's own request; a
   backgrounded Android device now holds exactly the service's registration and nothing else. The
   cached fix is cleared on the CONSENT condition rather than the keep rule (`:1329`): with sharing
   on the warm fix still serves the resume publish, with sharing off no coordinate survives the
   pause on either platform (Rule 10).
6. **With background sharing OFF the live-sync engine is stopped at pause too.**
   `MapShell.shouldStopLiveSyncOnPause` is ~~`!isIOS`~~ **`!(isIOS && backgroundSharingEnabled)`
   (CORRECTED — power-efficiency P4; cite the symbol, the line numbers this row carried have
   drifted)** — "every pause except the one whose process keeps receiving" — and the `_onPaused`
   else-branch calls `_stopLiveSyncBounded()`, which deliberately never `releaseForHandoff()`,
   because with sharing off no isolate reclaims the session and the latch would fail every
   `getCircleManagerFfi()` closed until the next resume. `_healLiveSyncIfStopped()` restarts it on
   resume. Before P1 that pause path stopped only publishing, so a backgrounded Android device with
   sharing off went on holding a standing engine socket until the OS froze the process. The restart
   is cheap because P4-1's bounded inbox lookback landed in the same phase: a re-anchor asks the
   inbox for ≤ 96 h (4 days since decision 231), never 7 days. Sends end earlier than the engine: with
   sharing off, at the first `hidden`, when no view of Haven is visible any more, and not at
   `inactive`, where a visible Haven goes on sharing (`FrontDeparture`; `haven-core/SECURITY.md`
   "Circle changes and locations", paragraph 18).

   **The `!isIOS` form missed the iOS sharing-OFF arm, which P4 closed.** It made the rule false
   there, so an iPhone whose owner had explicitly turned background sharing off still held every
   per-circle REQ, the inbox REQ, the engine socket and the crate's 55 s pinger until the OS
   suspended the process — the `pausedRelayOwner` fall-through does not cover it, because its only
   effect is shutting the PUBLISH pool and all three of those artefacts belong to the engine pool.
   That arm now STOPS the engine, as Android's does. The remaining iOS arm — sharing ON — is the one
   configuration that neither stops nor holds: the engine is PAUSED between publishes and each
   publish tick opens one bounded burst (`INV-R-BACKGROUND-PRESENCE-ONLY-AT-PUBLISH`, and
   `haven-core/SECURITY.md`, "iOS background sharing: presence only at publish instants (P4)").

   Also landed alongside, and true on both platforms: no maintenance timer (KeyPackage, relay-list,
   subscription-health) is armed while backgrounded — the arming sites read the foreground state and
   re-arm on resume with their normal jittered delays. **P4 hardened the third of those:** the
   subscription-health timer used to be spared on the iOS background-sharing branch, because a
   standing subscription was exactly what it existed to repair; it is now foreground-only on every
   branch, gated at arming AND at fire time, since a tick landing mid-burst repaired a mid-`connect()`
   pool through the FOREGROUND re-anchor and left standing REQs, a socket and a 96 h gift-wrap replay
   behind at an instant that is not a publish.

### iOS
Files: `Info.plist`, `AppDelegate.swift`, new `HavenSLCHandler.swift` + `HavenBGTaskHandler.swift`,
`project.pbxproj`.
1. **Info.plist:** add `BGTaskSchedulerPermittedIdentifiers=[app.haven.catchup]` and add `fetch` to
   `UIBackgroundModes` (`BGTaskScheduler.register` throws without the permitted-identifier). Wrong
   identifier crashes on device → device-validate.
2. **Swift handlers** (flutter, HIGH): declare `HavenSLCHandler`/`HavenBGTaskHandler` as **retained
   properties** on `AppDelegate` (mirror `HavenLocationAuthHandler`); hold the `FlutterMethodChannel`
   as a **strong property** on each handler — **no `[weak channel]`** in the
   `DispatchQueue.main.async` closures (the reverted draft's channel deallocated before use → both
   paths dead). SLC relaunch → `beginBackgroundTask` (~23 s self-cap) → MethodChannel → Dart intent
   re-check → catch-up; BGAppRefreshTask floor likewise, reschedule-first.
3. **Engine mutual-exclusion** is handled by the same Rust `WRITER_LOCK` (§B) — the headless engine's
   catch-up `try_lock`s and no-ops if the foreground engine's authoring holds it. Both engines share
   the one process-global static.

**Every native change is device/CI-only** and ships **inert** (flag OFF, receiver disabled, no task
registered) so `flutter analyze` / `flutter test` / `android-build` / `ios-build` stay green.

## §E. Rust / FFI changes (MDK stays PRISTINE — pin superseded, see below)

> **The PIN this heading carried is history (noted 2026-09-09):** it read "at v0.7.1, rev 93ae324"; the Dark Matter
> migration of 2026-07-18 moved the tree to MDK v0.9.4, rev `e391adc133a9…`, and it now pins v0.24.0, rev `17ed8861…`
> (`haven-core/Cargo.toml`).
> "Pristine" — no fork, no patch — is still the rule, and Part III's note carries the rest.

1. **`static WRITER_LOCK` (the main change, §B):** process-global `std::sync::Mutex<()>` /
   `parking_lot::Mutex`; authoring FFI methods `lock()`, `run_catchup_all_circles` `try_lock()` →
   no-op on contention. Enumerate + test every acquirer; guard test that a new MDK-write entrypoint
   without the lock fails. **The existing FGS authoring FFI is modified to take it.**
2. **(§E(2)) `PRAGMA busy_timeout=2000` on `circles.db`** (`apply_hardening_pragmas`) — additive,
   per-`CircleStorage` instance, marker-table defense-in-depth only; MDK's DB untouched.
   *(This item is cited as `§E(2)` from `haven-core/src/circle/storage.rs`.)*
3. **M4 assertion test** (journal-mode rollback + MDK `busy_timeout=0`) — lands before M7-C/D.
4. **No new FFI metadata.** `run_catchup_all_circles` signature unchanged, presence-only.
5. **MDK unchanged** — no fork/patch/upgrade (justification in Part III).

## §F. Test + validation strategy

**Unit-testable here (`cargo test` / `flutter test`):**
- `WRITER_LOCK`: `try_lock` contention → background no-op returns empty outcome; authoring acquires.
- Worker logic as pure Dart: intent-recheck-returns-early-when-disabled; FGS-alive-returns-early.
- `disableBackgroundScheduling()` fans out all cancels from **both** disable and delete (mock+assert).
- Rust barriers (exist): `has_pending_commit` fail-closed; receive-only never authors; cursor stops at
  first skipped event.
- **M4 journal-mode assertion.** FRB smoke test for the unchanged FFI signature.

**Device/CI-only (hard gate — cannot be asserted in `flutter test`):**
- **Writer-exclusion NEGATIVE/TOCTOU proof (marmot, the decisive one):** force the FGS to (re)start
  **after** the `isRunningService` check passes, overlapped with a floor/BGTask wake authoring
  concurrently; assert MDK records **zero `Failed`** and **zero epoch divergence** across many cycles.
  Proves the lock — not the branch — closes the window.
- **No-fork proof:** peer commit arrives while backgrounded; epoch coherence after resume.
- **No-background-network-after-disable (security, hard gate):** enable → background → observe relay
  REQ on a network capture; disable → assert **zero** further REQ/wakes. Empirical acceptance test for
  the "won't violate privacy" bar.
- **Reboot:** enabled-then-reboot restarts the FGS; disabled-then-reboot does nothing.
- **Locked-device:** pre-first-unlock wake → clean no-op.
- **Bug regressions:** no `MissingPluginException` (registrant present); receiver actually fires (no
  `tools:node="replace"` strip); iOS channel not deallocated (strong capture).

*Part II §5/§6/D6 supersede this with the concrete emulator lane, runbook, and owner checklist that
discharge these gates.*

## §G. Milestones + "safe to enable" gate

Ordering respects dependencies (privacy teardown + writer-lock before any wake path is reachable).

- **M7-A (local, FIRST): privacy teardown + flag.** `const backgroundCatchupEnabled = false`;
  `disableBackgroundScheduling()` wired into `setEnabled(false)` + `deleteIdentity`; intent-recheck
  helpers; `CatchupService` chokepoint; C4 mid-pause-disable stop. Fully unit-tested.
- **M7-B (local): Rust `WRITER_LOCK`** across all authoring + catch-up sites (incl. FGS authoring
  path) + `busy_timeout=2000` on `circles.db` + M4 assertion. Unit-tested.
- **M7-C (device/CI): Android native wake, inert.** `workmanager`, `callbackDispatcher` (exact
  order), RebootReceiver manifest fix. Device-validate writer-exclusion + reboot + no-activity-after-
  disable.
- **M7-D (device/CI): iOS native wake, inert.** SLC + BGTask handlers, Info.plist, strong channel
  capture, retained handlers. Device-validate.
- **M7-E: adversarial re-confirmation + enable — ✅ DONE (2026-07-05).** All flags flipped LIVE; the
  Android WorkManager stub replaced with the real background-isolate bootstrap; iOS
  `applicationDidEnterBackground` re-arm closes the upgrade/toggle one-launch arming lag; static guard
  pins the released state (14a–14i); `e2e-background-catchup` emulator runtime-proof lane added. **NOTE:**
  the flag flip is an M7-E step, NOT the M11 rollout — M11 owns `liveSyncEnabled`, which was still
  `false` at M7-E time and defaults to `true` since M11 Phase B
  (`live_sync_provider.dart:29-32`). Full detail = Part II. The one runtime proof CI cannot cover —
  a physical-iPhone `BGAppRefreshTask` fire — is the single remaining owner checklist item (§6).

**"Safe to enable" gate — ALL five required before `backgroundCatchupEnabled = true`:**
1. **marmot APPROVE** — four barriers intact; `WRITER_LOCK` proven to exclude two concurrent MDK
   writers incl. the TOCTOU case; no fork on device.
2. **security APPROVE (must flip from REJECT)** — no third-party metadata channel (no push);
   cancel-on-disable + intent re-check + chokepoint verified; locked-device fail-closed; teardown on
   disable **and** delete; presence-only FFI; **no-activity-after-disable proven on device.**
3. **rust APPROVE** — MDK pristine; `WRITER_LOCK` type/acquirers correct (no deadlock across the sync
   FFI boundary); `busy_timeout` reasoning sound; M4 assertion present.
4. **flutter APPROVE** — registrant order correct; RebootReceiver fires; strong channel capture;
   manifest/plist valid; inert-when-flag-OFF.
5. Green CI (`android-build`, `ios-build`, `flutter test`, `cargo test`) + the §F device matrix.

All five flipped to APPROVE at M7-E (2026-07-05).

---

# Part II — M7-E go-live & implementation

*Replaced the Android WorkManager stub (`_runCatchupViaProviders`) with a real background-isolate
bootstrap, proved it at runtime (local pixel8a AVD + a new CI lane), flipped every M7-owned inert
switch live on BOTH platforms, and pinned the released state in CI. After this landed there is **no
M7-owned inert state left** on either platform.*

**Explicitly NOT in scope:** `liveSyncEnabled` stays `false` (at M7 time; M11-owned, and flipped by
M11 Phase B — see `docs/M11_ROLLOUT.md`. Today `live_sync_provider.dart:29-32` reads
`defaultValue: true`). `enablePeriodicSelfUpdate` stays as-is (M5 kill-switch).
`RestartReceiver` stays `enabled="false"` + `tools:node="replace"` (PERMANENT). A physical-iPhone
BGTask fire is an OWNER item (§6).

## Non-negotiable constraints (binding on the implementer)

1. **NEVER `git commit`/`git push`.** Stage only; the owner commits.
2. **NEVER run `dart format .`** (repo is pre-tall-style; ~96-file churn). Match in-file style by hand.
3. CI clippy = `cargo clippy -- -D warnings` (lib/bins) from `haven-core/`. MDK crates stay pristine.
4. **No new dependencies.** Zero pub/cargo deps added.
5. **No secrets/coordinates/group-ids/pubkeys in ANY log.** All new worker logcat markers are
   presence-only counters (mirroring `CatchupResult`). FFI errors logged as `runtimeType` only.
6. **The consent chokepoint is PRESERVED and extended, never weakened.** Final worker gate order
   (D2): consent → pending-wipe → FGS-alive → foreground-active → sweep. The
   `CatchupService.runCatchup(isBackgroundWake: true)` C3 chokepoint is untouched.
7. **Never lower the quality of a test.** The test that asserts `backgroundCatchupEnabled == false`
   was *designed* to fail at M7-E (`ios_background_catchup_test.dart:286`); flipping it into the
   release-state pin (asserts `true`) is that test performing its documented function — not a
   weakening. `liveSyncEnabled` pin (`live_sync_provider_test.dart:9`) is untouched.
8. **Everything provable.** §9 maps every claim to a unit test, static guard check, emulator phase,
   or owner-checklist item.

## Decisions (D1–D9, one per design question)

### D1 — Stub replacement: DIRECT construction (no Riverpod)

`_runCatchupViaProviders` is replaced by `_runCatchupViaWorkerBootstrap`, which constructs by hand
only the four things `CatchupService` actually needs — **no `ProviderContainer`**:

```dart
Future<void> _runCatchupViaWorkerBootstrap() async {
  await RustLib.init();                        // FFI bridge (worker isolate never ran main())
  await initKeyringStore();                    // platform keyring (idempotent) — see A5
  final dataDir = await const PathProviderDataDirectory().getDataDirectory(); // M7-6, no split-brain
  // step 3b — M10.1 re-check: reload() picks up a cross-isolate pending-wipe write; marker set =>
  // abort BEFORE the DB open can SQLite-create a fresh decryptable DB. (A11: reload re-reads consent too.)
  final prefs = await SharedPreferences.getInstance();
  await prefs.reload();
  if (prefs.getBool(kPendingMlsWipeKey) ?? false) { return; }
  // A2: load identity + bail on null pubkey BEFORE CircleManagerFfi.newInstance (identity-before-DB).
  //  ... loadFromBytes / pubkeyHex(); zero the Dart secret copy in finally ...
  final circleManager = await CircleManagerFfi.newInstance(dataDir: dataDir);
  final relayService = NostrRelayService();
  await relayService.initialize();
  // terminate in the M7 chokepoint — receive-only sweep, NOT the FGS authoring cycle.
  final result = await CatchupService(...).runCatchup(isBackgroundWake: true, maxDurationSecs: 25);
  // presence-only counter log; best-effort relayService.shutdown() in finally.
}
```

**Why not a bare `ProviderContainer`:** main()'s overrides are UI concerns, meaningless in a headless
isolate; reproducing them is dead weight and omitting them diverges from prod composition anyway.
Riverpod's value is reactivity; a run-once isolate has no watchers. Worse, it silently expands the
background attack surface — any future edit to `catchupServiceProvider`'s transitive deps would change
what boots on every 15-minute OS wake with no reviewer looking at the worker file. Direct construction
reuses the field-proven FGS `onStart` bootstrap minus its authoring tail and honors the
one-`CircleManagerFfi`-per-isolate rule by construction. **Why not the full FGS-template clone:** the
worker needs no location/circle/sharing services — `CatchupService` takes a manager factory, a pubkey
thunk, and a relay service. Building less = smaller attack/battery surface, faster wake.

**Plugin availability:** `callbackDispatcher` already runs `WidgetsFlutterBinding.ensureInitialized()`
→ `DartPluginRegistrant.ensureInitialized()` first (pinned by static-guard check 1), so
`shared_preferences`/`flutter_secure_storage`/`path_provider`/`flutter_foreground_task` are reachable
before any gate runs. **Testability:** the gate chain stays in `runBackgroundCatchupTask` with
injected fakes; the FFI-bound bootstrap is proven by the emulator lane (§5 / D6 Phase A), not units.

### D2 — NEW pending-wipe gate: position 2, fail-safe no-op, never wipes from the worker

`runBackgroundCatchupTask` gains a required injectable `Future<bool> Function() isPendingMlsWipe`
checked as **gate 2**. Final order (with A1's gate 0):

0. **flag** (`backgroundCatchupEnabled`; A1) — FIRST.
1. **consent** (`kBackgroundSharingKey`; read error → treated disabled → `return true`) — C2.
2. **pending-wipe** (`kPendingMlsWipeKey`; marker set → `return true` clean no-op; read error →
   `return true`). Production impl reads the pref **directly** — it must NOT construct
   `PendingMlsWipeService` (that requires a `CircleService`, whose construction path is exactly what
   the gate exists to avoid). The worker NEVER attempts the wipe itself: the wipe needs a
   `CircleService`, would race the main-isolate M10.1 launch retry, and a failed wipe in a headless
   isolate has no user-visible recovery. Declining is the whole job.
3. **FGS-alive** (unchanged; error → proceed).
4. **foreground-active** (D4; error → proceed).
5. sweep.

**Why 2nd, not 3rd:** gates 1–2 are *security* gates (fail-CLOSED, share the already-loaded prefs
instance); gates 3–4 are *battery* gates (fail-OPEN — safe because the sweep shares no location, sends only
what `BackgroundSendsFfi` permits, and is cursor-idempotent, `WRITER_LOCK`-excluded). Grouping security-before-battery means a throwing FGS
check can never leapfrog the wipe check.

**Logout race (job mid-flight while `deleteIdentity` wipes):** mitigations verified in source —
(i) `deleteIdentity` cancels WorkManager via `disableBackgroundScheduling → cancelBackgroundCatchup →
Workmanager().cancelAll()`; (ii) `CatchupService` resolves identity BEFORE `_circleManagerFactory()`,
so a worker starting after the key is deleted fail-closes with zero DB access; (iii) POSIX unlink — a
worker holding an open handle writes to the doomed inode, nothing resurrects at the path;
(iv) M10.1 launch retry re-wipes on next start **only if the marker is still set** (A9). The D1
step-3b re-check shrinks the residual window to milliseconds; worst case = **an empty, freshly-keyed
SQLCipher DB with zero circles/MLS/cursors/secrets** — cosmetic residue, not confidentiality loss.
Fully closing it needs a Rust-side open-refuses-if-marker gate — deliberate non-scope (§8).

### D3 — `maxDurationSecs`: Android worker 25, iOS stays 20

- **Android = 25:** bounds only the Rust sweep deadline (`catchup.rs:128`), not the bootstrap; total
  ≈ 3–6 s cold bootstrap + ≤25 s sweep ≈ ≤~31 s per wake at ≥15-min cadence, far inside
  JobScheduler's ~10-min ceiling. That ceiling is a real bound; the energy is not measured — model E
  prices a wake off its COUNT (E-A2, `docs/POWER_EFFICIENCY_PLAN.md` §6.5a), never its duration, and
  no figure for a wake's own cost exists (E-P3 is UNKNOWN). The word "negligible" used to stand here
  as a verdict on exactly the quantity the model declines to give. Deliberately above the foreground default (20): a cold
  wake is the only receive opportunity a backgrounded device gets; the 512-events/circle flood-guard
  + deadline bound the worst case.
- **iOS = 20 (unchanged, no code change):** the SLC budget is ~23 s inside a ~30 s window and the
  engine is already running (no bootstrap cost). Recorded in the handler doc comment.

### D4 — Foreground-active fast-path: ADD it (gate 4, fail-open)

Injectable `Future<bool> Function() isForegroundActive` (default:
`BackgroundLocationManager.isForegroundActive`, staleness-checked). Catches *FGS-dead-but-UI-active*
(OEM killed the service; user reopened) — the map-shell pollers are already receiving, so the marginal
sweep would pay a full Rust engine + SQLCipher boot for nothing. `kForegroundActiveAtMsKey` auto-
expires after 2×72 s so a stale value cannot permanently starve the floor. Battery gate ONLY;
correctness never depends on it (cursor-idempotent sweep + `WRITER_LOCK`) — hence error → proceed.

### D5 — Release-state guard: extend `check_m7_native_wake_guards.sh` (checks 14a–14i)

Extend the existing guard (wired into every push/PR via the Background-wake invariants step in `repo-guards.yml` → `ci.yml`) rather
than adding a second script. Update its header (which said the guard "intentionally does NOT
hard-enforce the inert ship-state") — post-flip it enforces the RELEASED state. New comment-aware /
xmllint checks:

| # | Pin |
|---|-----|
| 14a | `const bool backgroundCatchupEnabled = true;` in `live_sync_provider.dart` |
| 14b | `liveSyncEnabled` defaults to `true`: `defaultValue: true` within 3 lines of the `bool.fromEnvironment` declaration (`check_m7_native_wake_guards.sh`, check 14b). At M7-E this pinned `= false`; M11 Phase B flipped the flag and updated the check with it |
| 14c | RebootReceiver `android:enabled="true"` — *rewritten 2026-11-26 (OD-R2): the plugin RebootReceiver is `tools:node="remove"` and `.BootResumeReceiver` is `exported="false"` filtering exactly BOOT_COMPLETED and MY_PACKAGE_REPLACED* |
| 14d | RestartReceiver STILL `android:enabled="false"` AND carries `tools:node="replace"` |
| 14e | `autoRunOnBoot: true` present in executable code of `background_location_manager.dart` — *rewritten 2026-11-26: `autoRunOnBoot` and `autoRunOnMyPackageReplaced` are ABSENT; checks 14j–14n (no `stopWithTask`, the resume rule's keys, the notice's fixed text and silent logging, the plugin version pin, the system-start gate first in `onStart`) were added with it, and 14o (a stop Haven makes is recorded natively even when no service runs) in the review round; 14p (the watchdog, and the user's Stop in every run) was added 2026-12-11, and 14q–14t (the shutdown proof, the catch-up's native refusal, the notice's one way out, the catch-up's re-arm at a task start) 2026-12-12; 14r extended 2026-12-25 (an update's force stop is told from a Stop only by an `==` match of its whole text and reason, from Android 14, over every record `UserStop.exits` reads, the one place a description is read, and no exit record keeps one)* |
| 14f | Worker terminates in the chokepoint: `runCatchup(isBackgroundWake: true` in executable worker code (stub gone) |
| 14g | Pending-wipe gate present: `kPendingMlsWipeKey` read in executable worker code, positioned BEFORE the `runCatchup(` line |
| 14h | (A8) pin `writeCatchupEnabledMirror()` + `registerIosBackgroundCatchupHandler(` call-sites in executable `main.dart` |
| 14i | (A8) pin the new `applicationDidEnterBackground` re-arm in `AppDelegate.swift` — *rewritten 2026-11-28 (UIScene): UIKit sends the backgrounding to the scene only, so the re-arm is `AppDelegate.sceneDidEnterBackground()`, which `SceneDelegate.sceneDidEnterBackground` must call; both calls pinned at their own statement depth* |

Not pinned: `maxDurationSecs: 25` (a tuning value). Existing checks 1–13 untouched.

### D6 — Runtime-proof lane: NEW workflow `e2e-background-catchup.yml` (deleted) + one orchestration script + three integration targets

*(Since 2026-12-27 the lane is the `background-catchup` row of `tooling/e2e/lanes.json`; its workflow is gone.)*

**New workflow, not new `e2e-integration.yml` (deleted) targets — because the existing lane's contract breaks
this test:** `run-single-avd-scenario.sh` **force-stops + uninstalls** the package before every drive;
an uninstall clears JobScheduler + app data and `am force-stop` puts the app in stopped state, which
**removes its JobScheduler jobs until the next explicit launch**. The M7 lane's whole point is
adb-driven phases BETWEEN drives against persistent job + app state, plus a guest-OS reboot mid-lane.
**Consequence baked into the script: never `am force-stop` before a force-run.** Cold-process state is
produced with `adb shell input keyevent HOME` + `adb shell am kill com.oblivioustech.haven` (OOM-like
kill; does NOT enter stopped state; jobs survive).

**Files:**
- `.github/workflows/e2e-background-catchup.yml` (deleted) (reusable, `workflow_call`) + a `ci.yml` fan-out entry
  `needs: [rust-check]`.
- `tooling/e2e/ci/run-m7-background-catchup.sh` — orchestrator (`set -euo pipefail`, trap cleanup,
  per-phase timeouts, evidence → `/tmp/m7-logs/`, ends with `scan-logs-for-secrets.sh /tmp/m7-logs/`).
- Three integration targets (built pre-emulator via the EXISTING `build-integration-apks.sh`):
  - `integration_test/m7_worker_setup_test.dart` — real keyring + identity (A5: install the **real
    platform keyring BEFORE any `_lib` bootstrap** — `TestUser`'s `useInMemoryKeyringForTest()` is
    process-global first-installed-wins and an in-memory key dies with the drive process); creates a
    circle on `HAVEN_E2E_RELAY`; a `SyntheticUser` accepts + publishes ONE location; sets
    `kBackgroundSharingKey=true`; calls `registerBackgroundCatchup()`. Never mounts MapShell (so no
    foreground poller consumes the synthetic location first).
  - `integration_test/m7_worker_pending_wipe_test.dart` — consent true; `kPendingMlsWipeKey=true`;
    re-runs `Workmanager().initialize` + `registerPeriodicTask` (policy `keep`) so the persisted Dart
    callback handle matches THIS binary after `install -r`.
  - `integration_test/m7_worker_disable_test.dart` — clears wipe marker; sets
    `kBackgroundSharingKey=false` **directly via SharedPreferences, deliberately NOT via
    `disableBackgroundScheduling()`** (which would cancel the job — the scenario under test is
    precisely "an OS-queued wake survives opt-out"); re-registers as above.

**Phases (single API-34 google_apis x86_64 AVD, single strfry, host-side script):**

- **Phase A — isolate-bootstrap proof (positive):** fresh install of setup APK → grant
  FINE/COARSE/POST_NOTIFICATIONS (`ACCESS_BACKGROUND_LOCATION` not needed — no location is read, no GPS) →
  drive the setup target → HOME + `am kill` → assert job present in `dumpsys jobscheduler` (job line
  existing = "registration now actually registers") → extract job id(s) → `logcat -c` → force-run
  (A4: `adb shell cmd jobscheduler run -f -n androidx.work.systemjobscheduler com.oblivioustech.haven
  <id>`; androidx.work 2.10 and later use that JobScheduler namespace on API 34+; id extraction is
  namespace-tolerant) → poll streamed logcat (bounded 120 s) for `[CatchupWorker] bootstrap ok` then
  `[CatchupWorker] sweep complete:` → parse counters, assert `circles>=1 && locations>=1 &&
  relayErrors=0` (full relay→MLS-decrypt pipeline inside the worker isolate). *Counter expectations
  pinned on the §5 runbook run FIRST; documented fallback if first-sweep cursor-seeding excludes the
  pre-published location — decided with local evidence, never by weakening CI after the fact.*
- **Phase B — reboot re-arm (consent still ON):** the guest powered off (`adb shell reboot -p`) and
  the same AVD booted again with the step's own emulator options (`restart_guest`; the emulator
  died on an in-place `adb reboot` in 2 of 14 runs) → bounded poll of
  `getprop sys.boot_completed`=1 (300 s bound, each read bounded) → `wm dismiss-keyguard` best-effort → restart host
  logcat capture → **bounded poll** for the SystemJobService job listed again (A6: WorkManager reboot
  survival is via its own `RescheduleReceiver` + Room DB, `setPersisted(false)`, NOT persisted
  JobScheduler jobs — the job may appear seconds-to-tens-of-seconds after boot) → assert
  `BootResumeReceiver` runtime-resolvable for BOOT_COMPLETED **and** MY_PACKAGE_REPLACED
  (`cmd package query-receivers … -a <action>`; fallback `dumpsys package`) and the plugin's
  `RebootReceiver` ABSENT from the installed package (`tools:node="remove"`, owner-directed
  2026-11-26, OD-R2) → `logcat -c` → force-run → assert `sweep complete` (post-boot cold wake works).
  *The FGS restart itself is not asserted here*: since 2026-11-26 it is the separate
  resume lane, two jobs since 2026-12-12, each on its own emulator. Lane
  `resume` (`tooling/e2e/ci/run-android-resume.sh`, legs U1 R U2 B1 B2 U3 WU F): the
  resume notice after an update without "Allow all the time", and no second one after a second
  update (once per cause); a SYSTEM start that publishes after an update and after a normal restart
  (`svc power shutdown`, whose `ACTION_SHUTDOWN` the shutdown proof needs) with it; the notice
  exactly once with it revoked — after the restart, or before it when the revoke's kill had its
  sticky restart refused, and then the boot posts nothing; publishing again once it is granted; and
  Task Manager's Stop (WU) or a force stop (F) followed by an update: nothing starts and no notice.
  Lane `resume-stop` (`tooling/e2e/ci/run-android-resume-stop.sh`, legs K S N W W2 C): a
  sticky restart after a SIGKILL with the battery-optimisation exemption; a Stop and then at once a
  normal restart (S) latches a stop verdict and starts nothing, with no notice after `user_stopped`
  and one after `stop_unproven`; a sudden power-off (N, `reboot -p`, no `ACTION_SHUTDOWN`) starts
  nothing and posts one notice; after a Stop, with the network off, a force-run of the resume
  watchdog's job (W) latches the stop and starts nothing — no service, no notice, no Haven activity,
  both jobs cancelled — and a normal restart after it (W2) starts nothing, keeps the latch and
  schedules neither job again; after a Stop a force-run of the catch-up's job (C) is declined
  natively before any Dart, both jobs cancelled, and the relay sees no new connection. WorkManager
  never runs a periodic worker before it is due, so K and W make the run due by moving the guest
  clock forward and put it back after; C's is its first, due at once. **Correction (2026-08-01):** this line
  previously said `pm grant` "cannot grant [ACCESS_BACKGROUND_LOCATION] on API 30+". That is false.
  The permission is `hardRestricted` in AOSP, but `adb install` sets
  `INSTALL_ALL_WHITELIST_RESTRICTED_PERMISSIONS` by default (only `--restrict-permissions` clears
  it), making the package installer-exempt so the grant gate passes. The Android 11 restriction that
  is real governs `requestPermissions()`/`GrantPermissionsActivity` — background location cannot be
  *requested* in the same call as foreground location — and `pm grant` never enters that path. Two
  operational traps: the hard-restricted rejection is a bare `return` after `Log.e`, so a failed
  grant **still exits 0** (verify with `dumpsys package`, never `$?`), and the permission→app-op sync
  is asynchronous on `FgThread`, so poll `cmd appops get` for `allow` rather than reading it once.
  Source-level finding, verified across the android11–android15 AOSP branches; the empirical
  read-back is recorded on every run of the `fgs-publish` lane's probe. This does **not** by
  itself unblock the on-boot assert — API 34+ additionally refuses to create a `location` foreground
  service from the background without that permission held, which is exactly why it is needed there.
- **Phase C1 — pending-wipe no-op (runtime proof of the NEW gate):** `install -r` pending-wipe APK
  (data preserved) → drive → HOME + `am kill` → snapshot strfry baseline → `logcat -c` → force-run →
  poll for `[CatchupWorker] wake: pending-wipe marker set — no-op` → 5 s settle → assert strfry line
  count unchanged AND logcat contains neither `bootstrap ok` nor `sweep complete`.
- **Phase C2 — no-network-after-disable:** `install -r` disable APK → drive → HOME + `am kill` →
  baseline strfry → `logcat -c` → force-run → poll for `[CatchupWorker] wake: consent disabled —
  no-op` (exact gate-1 exit text) → 5 s settle → same negative asserts as C1. Deterministic: after
  `am kill` the only process that could reach strfry is the worker; the marker proves it exited at
  gate 1 (before any FFI — unit-locked ordering), and the strfry-silence assert corroborates at the
  network layer.

  > **NOTE:** "Phase C1/C2" here are CI *runtime phases*, DISTINCT from the §C privacy-teardown
  > contracts **C1–C6**. Both label sets are retained deliberately.

- **Phase D — TOCTOU writer-exclusion: documented structural argument + existing deterministic tests;
  NO new emulator TOCTOU test.** (i) FGS-vs-worker contention is structurally excluded (gate 3 skips;
  even on the gate error-path bypass the Rust side yields — `decrypt_receive_only` takes
  `try_acquire_background()` and returns `Skipped`, proven by
  `m7b_receive_only_yields_to_skipped_under_authoring_contention` `manager.rs:9765` +
  `background_yields_while_authoring_held` `write_lock.rs:128`). (ii) The remaining real race —
  foreground-UI authoring vs worker sweep — is reachable only when FGS is dead AND UI active; gate 4
  skips it at the Dart layer, and past that the `acquire_authoring` vs non-blocking
  `try_acquire_background` Skipped-not-blocked semantics are covered by those two Rust tests + the
  pending-marker gate test (`m7_receive_only_persists_peer_then_pending_gate_skips_without_decrypt`
  `manager.rs:6691`). An emulator "drive an authoring burst while `cmd jobscheduler run -f` fires"
  test cannot be made deterministic (force-run dispatch latency is ms–seconds jitter) → sleep-tuned
  flakiness, forbidden by the CI-best-practices memory. What the lane DOES assert: Phase A runs the
  sweep against a DB with real authoring history + clean counters, and a SECOND force-run after Phase
  B asserts continued epoch-consistent operation (no `Unprocessable` cascade ⇒ `relayErrors=0`,
  sane counters) — absence-of-fork after concurrent-ish activity.
- **End:** copy logs → `/tmp/m7-logs/`, run `scan-logs-for-secrets.sh` (mandatory, Security Rule 6),
  upload artifacts `if: always()`, `stop-strfry.sh` teardown trap. Script self-guards: first step
  greps `backgroundCatchupEnabled = true` and fails loudly if the flag is off ("lane requires the flag
  ON — remove the ci.yml fan-out entry if rolling back" — ties into §7).

### D7 — iOS wiring proof in CI: one tiny extra sim target + a shell plist assert; the BGTask fire is owner-only

`e2e_combined` pumps `HavenApp` directly — production `main()` never runs, so the mirror write is not
exercisable there. Additions to `e2e-ios.yml` (deleted) (both cheap, non-flaky):
1. New target `integration_test/ios_bg_mirror_test.dart`, run as a SECOND `run-ios-sim-scenario.sh`
   invocation after `e2e_combined` (same booted sim + relay; pods/Rust cached). Asserts on a real iOS
   runtime: `writeCatchupEnabledMirror()` → SharedPreferences reads back `true`; the Swift teardown
   handlers are reachable — invoke `MethodChannel('haven.app/ios_slc_teardown')/'stopSLC'` and
   `('haven.app/ios_bgtask_teardown')/'cancelAllBGTasks'` and expect normal completion (a
   `MissingPluginException` fails the test — proves AppDelegate wiring + strong handler retention).
   (A10: wrap the second invocation in the existing `nick-fields/retry` pattern.)
2. Shell step: `simctl get_app_container … data` → `plutil -p …/com.oblivioustech.haven.plist` →
   assert `"flutter.background_catchup_enabled" => 1` (belt over the same fact at the OS layer).

NOT asserted in CI: `scheduleNextCatchup`'s `notPermitted` swallow (executes only when `bg_sharing AND
mirror` are both already true — would need a mid-test relaunch for one code-reviewed `catch` arm).
Real BGTask submission/fire → §6 owner checklist.

### D8 — Unit/widget tests (TDD; write before implementation)

See §3. The worker gate-chain tests extend to the two new gates with order-of-calls asserts; the
flag-pin test in `ios_background_catchup_test.dart:282-299` flips to assert `true` (its documented
M7-E behavior). No other test asserts the flag is false (verified by grep); `liveSyncEnabled`'s pin is
M11-owned and untouched. Host-unreachable facts are honestly delegated: WorkManager registration →
Phase A dumpsys; `writeCatchupEnabledMirror` (hard `Platform.isIOS` guard) → D7 sim target;
`autoRunOnBoot`/RebootReceiver → guards 14c/14e + Phase B + runbook step 7.

### D9 — Docs

This document is now the canonical M7 record (Parts I–III). At M7-E landing: the migration-master
milestone banner marks M7-E DONE; in-file docs describing the inert state are updated
(`background_catchup_worker.dart` / `ios_background_catchup.dart` headers,
`live_sync_provider.dart:19-38` flag doc + the stale `// ignore: avoid_redundant_argument_values` at
:38 removed **iff** `flutter analyze` confirms it unnecessary, `AndroidManifest.xml` receiver comment,
`AppDelegate.swift`/Swift-handler "inert" comments, and `main.dart:217-221` per A9); `haven-core/
SECURITY.md` gains a **"Scheduled background wakes (M7)"** subsection (receive-only by construction,
triple consent gating, presence-only logging, M10.1 pending-wipe interaction; wording per A9 — the
wake holds a full `CircleManagerFfi` but invokes only `run_catchup_all_circles`, which never authors,
`try_acquire_background` yielding to any authoring writer; per-platform triggers — all as first written:
the yield went at Dark Matter, replaced by the Rule-14 session guard that fails a racing wake closed, and
since W9o-1b an Android wake also carries a leave on, claiming no foreground, and since the
background-sends permission (`BackgroundSendsFfi`) a wake may send a circle's change, never a
location, where it was permitted to; see that subsection). The
persistent-connection disclosure remains an M11 item. Owner checklist = §6 (canonical; no separate
file).

## Binding amendments from independent confirmation (2026-07-05) — folded above as current truth, labels retained

Both independent reviewers (security, architecture — read-only) returned APPROVE-WITH-FIXES. These
amend the sections above and take precedence where they conflict; the labels remain referenceable
because external code cites them.

- **A1 (SEC, MEDIUM — rollback completeness):** Add **gate 0** `if (!backgroundCatchupEnabled) return
  true;` FIRST (before consent). The Android worker previously had no compile-time flag gate, so §7's
  "one commit re-inerts everything" was false for in-place-updated devices with a live JobScheduler
  registration. + unit test + guard pin. Final order: **flag → consent → pending-wipe → FGS-alive →
  foreground-active → sweep**.
- **A2 (SEC, MEDIUM-LOW — bootstrap order):** In `_runCatchupViaWorkerBootstrap`, load identity and
  **bail on null pubkey BEFORE `CircleManagerFfi.newInstance`** (D1 sketch had DB-before-identity).
  Closes post-successful-logout residue (fresh empty DB + keyring key that M10.1's retry does NOT
  clean — retry only covers marker-still-set) and makes D2 mitigation (ii) hold in the worker.
- **A3 (ARCH, DEFECT release-visible — iOS arming lag):** `AppDelegate.swift` arms SLC/BGTask in
  `didFinishLaunching` BEFORE Dart writes the mirror, so an upgrading user (and a same-session
  toggle-enabler) arms NOTHING until the second launch. **Fix:** override
  `applicationDidEnterBackground` to call `slcHandler.startMonitoring()` +
  `bgTaskHandler.scheduleNextCatchup()` — both idempotent, `isEnabled()`-gated at call time. Scope
  therefore INCLUDES `ios/Runner/AppDelegate.swift` (plan §2 item 5's "iOS doc-only" is superseded).
  *(2026-11-28, UIScene migration: the hook is now `AppDelegate.sceneDidEnterBackground()`, called
  from `SceneDelegate.sceneDidEnterBackground`; check 14i pins both.)*
- **A4 (ARCH, DEFECT lane-fatal — JobScheduler namespace):** androidx.work 2.10.x schedules into
  namespace `androidx.work.systemjobscheduler` on API 34+. Every force-run must be `cmd jobscheduler
  run -f -n androidx.work.systemjobscheduler com.oblivioustech.haven <jobId>`; dumpsys id extraction
  must be namespace-tolerant.
- **A5 (ARCH, FEASIBILITY — keyring):** `m7_worker_setup_test` must install the **real platform
  keyring BEFORE any `_lib` bootstrap** — `TestUser` calls `useInMemoryKeyringForTest()` (process-
  global, first-installed-wins); an in-memory key dies with the drive process and the separate-process
  worker could never decrypt. Real-keyring viability on the AVD is proven
  (`android_native_keyring_store` + green `keyring_test.dart`).
- **A6 (ARCH, TEXT+FLAKE — reboot mechanism):** WorkManager reboot survival = its own
  `RescheduleReceiver` + Room DB (`setPersisted(false)`), NOT persisted JobScheduler jobs. The
  post-boot "job listed again" assert must be a **bounded poll**.
- **A7 (SEC, LOW — release logcat):** Replicate `main.dart`'s `kReleaseMode` `debugPrint` silencing at
  the top of `callbackDispatcher` (the worker isolate never runs main()'s silencer; CI lanes use debug
  builds so runtime proofs are unaffected).
- **A8 (SEC, LOW — guard pins):** guards **14h** (pin `writeCatchupEnabledMirror()` +
  `registerIosBackgroundCatchupHandler(` call-sites in `main.dart`) and **14i** (pin the new
  `applicationDidEnterBackground` re-arm) — the D7 sim target calls the function itself so it cannot
  detect call-site removal.
- **A9 (DOC accuracy):** D2 text states the launch-retry cleanup applies only to the marker-still-set
  branch. SECURITY.md wording per D9. Add `main.dart:217-221` to the D9 in-file doc list.
- **A10 (POLISH):** export the worker gate-exit marker strings as consts + unit-pin them (the lane
  greps those exact strings; drift = silent lane red); defensive try/catch around the worker's
  `RustLib.init()` (duplicate-init tolerance); wrap the second iOS sim invocation in `nick-fields/
  retry`; prefer strfry connection-line grep over raw `wc -l` for the silence assert; rollback §7 item
  5 explicitly flips `ios_bg_mirror_test.dart`'s internal `isTrue` assert; `setup-network-guard.sh`
  is NOT applicable to the silence assert (blocks 80/443 only, not 7777).
- **A11 (adopted optional):** the step-3b `prefs.reload()` re-reads CONSENT as well as the wipe marker
  (same reload, zero extra cost).

## §2. Exact file-by-file change list

**Flutter/Dart (production):**
1. `live_sync_provider.dart` — `:39` `false` → `true`; update flag doc (:19-38); remove
   `// ignore: avoid_redundant_argument_values` (:38) if analyze confirms it stale.
   `liveSyncEnabled` (:17) untouched.
2. `background_catchup_worker.dart` — (a) `runBackgroundCatchupTask` gains required `isPendingMlsWipe`
   + `isForegroundActive` injectables; gate order **flag → consent → wipe → FGS → foreground →
   sweep**; presence-only `debugPrint` markers on every exit path (exported as consts, A10);
   (b) `callbackDispatcher` wires the two new prod impls (direct `prefs.getBool(kPendingMlsWipeKey)`;
   `BackgroundLocationManager.isForegroundActive`) + gate-0 flag check (A1) + release-logcat silencing
   (A7) + defensive `RustLib.init()` (A10); (c) `_runCatchupViaProviders` stub →
   `_runCatchupViaWorkerBootstrap` per D1 + A2; (d) header doc rewrite. `cancelBackgroundCatchup`
   untouched (flag-independent rollback safety).
3. `background_location_manager.dart` — add `autoRunOnBoot: true` to `ForegroundTaskOptions`.
4. `AndroidManifest.xml` — RebootReceiver `enabled="false"` → `"true"`; comment rewritten.
   RestartReceiver untouched.
5. `ios_background_catchup.dart` — doc-only (header + D3 note).
6. `ios/Runner/AppDelegate.swift` — **(A3, added to scope)** override `applicationDidEnterBackground`
   to re-arm SLC/BGTask idempotently.

**Tests:** `background_catchup_worker_test.dart` (extend), `ios_background_catchup_test.dart` (flip
the flag pin), new `m7_worker_setup_test.dart` / `m7_worker_pending_wipe_test.dart` /
`m7_worker_disable_test.dart` (D6), new `ios_bg_mirror_test.dart` (D7).

**CI:** `scripts/ci/check_m7_native_wake_guards.sh` (checks 14a–14i + header, D5),
`.github/workflows/e2e-background-catchup.yml` (deleted) (new, D6), `ci.yml` (fan-out `needs: [rust-check]`),
`e2e-ios.yml` (deleted) (second scenario + plist assert, D7), `tooling/e2e/ci/run-m7-background-catchup.sh`
(new orchestrator). `build-integration-apks.sh` needs NO change.

**Docs:** this file + `docs/WN_RELAY_EPOCH_SYNC_MIGRATION.md` + `haven-core/SECURITY.md` per D9.

**Rust: zero changes.** The FFI surface (`run_catchup_all_circles`, `rust_builder/src/api.rs`) and
core are already complete; no `regenerate_frb.sh` run. MDK pristine.

## §3. New/updated test list (name → what it proves)

**`background_catchup_worker_test.dart` (extend; existing 7 groups preserved, updated for the two new
required params):**
- `pending-wipe marker set → returns true, runCatchup and FGS/foreground checks never called` — gate
  2 exists, fail-closed, ordered AFTER consent (`calls == ['sharingCheck','wipeCheck']`).
- `pending-wipe check throws → returns true (clean no-op), no sweep` — security-gate errors fail closed.
- `consent disabled AND wipe pending → exits at consent (calls == ['sharingCheck'])` — gate 1 first.
- `foreground active → returns true, runCatchup never called` — gate 4 skip.
- `foreground check throws → proceeds to sweep` — battery-gate errors fail open.
- `full green path calls gates in order flag→consent→wipe→fgs→foreground→catchup` — the order pin.
- (existing) sharing-disabled / FGS-alive / sweep-throw→false / sharing-check-throw→true /
  FGS-check-throw→proceed — all preserved unweakened.

**`ios_background_catchup_test.dart`:** group at :282 becomes `backgroundCatchupEnabled — RELEASED as
true (M7-E)` (asserts `isTrue`, reason points at this doc + guard 14a). Existing handler tests already
parameterize the flag via `catchupEnabled` — unaffected.

**Unchanged on purpose:** `catchup_service_test.dart`, `catchup_service_background_gate_test.dart` (C3
chokepoint), `background_scheduling_teardown_test.dart`, `pending_mls_wipe_service_test.dart`,
`live_sync_provider_test.dart` (M11 pin).

**Integration (emulator/sim):** the three `m7_worker_*` targets feed Phases A/C1/C2; `ios_bg_mirror_
test.dart` → mirror=true + Swift channel reachability on real iOS.

**Rust:** no new tests — the deterministic exclusion proofs already exist and are cited by name in
D6 Phase D (`write_lock.rs:128,149`; `manager.rs:6691,9765`).

## §4. CI lane design — summary

| Lane | New/changed | Proves |
|---|---|---|
| `repo-guards.yml` Background-wake invariants (existing, every push) | guard checks 14a–14i | released state pinned; silent regression to inert impossible |
| `e2e-background-catchup.yml` (deleted) (new, `needs: rust-check`) | Phases A/B/C1/C2 + secret scan | worker isolate boots Rust+SQLCipher+keyring cold; sweep decrypts real peer traffic; job survives reboot; RebootReceiver resolvable; consent + wipe gates hold at runtime with zero network |
| `e2e-ios.yml` (deleted) (extended) | second target + plist assert | mirror true on-device; Swift handlers registered/reachable |
| `flutter test` / `cargo test` (existing) | §3 units | gate order, fail-modes, flag pins |

All scripts checked-in under `tooling/e2e/ci/` with strict flags + trap cleanup + bounded polls +
evidence-first artifact upload.

## §5. Local-emulator validation runbook (pixel8a AVD; run BEFORE wiring CI, to pin Phase A counters)

```bash
# 0. Start relay + emulator
bash tooling/e2e/ci/start-strfry.sh                      # ws://10.0.2.2:7777 from the AVD
~/Android/Sdk/emulator/emulator -avd pixel8a -no-snapshot-save &
~/Android/Sdk/platform-tools/adb wait-for-device

# 1. Build + drive the setup target
cd haven
export HAVEN_E2E_RELAY=ws://10.0.2.2:7777
flutter build apk --debug --target-platform android-x64 \
  --target=integration_test/m7_worker_setup_test.dart \
  --dart-define=HAVEN_E2E_RELAY=$HAVEN_E2E_RELAY
adb install -r build/app/outputs/flutter-apk/app-debug.apk
adb shell pm grant com.oblivioustech.haven android.permission.ACCESS_FINE_LOCATION
adb shell pm grant com.oblivioustech.haven android.permission.POST_NOTIFICATIONS
flutter drive --driver=test_driver/integration_test.dart \
  --target=integration_test/m7_worker_setup_test.dart --use-application-binary \
  build/app/outputs/flutter-apk/app-debug.apk

# 2. Go cold WITHOUT force-stop (force-stop strips JobScheduler jobs until next launch)
adb shell input keyevent HOME && adb shell am kill com.oblivioustech.haven

# 3. Find + force-run the WorkManager job (A4 namespace)
adb shell dumpsys jobscheduler | grep -n 'com.oblivioustech.haven/androidx.work'
adb logcat -c
adb shell cmd jobscheduler run -f -n androidx.work.systemjobscheduler com.oblivioustech.haven <jobId>
adb logcat -v time | grep -m2 -E 'CatchupWorker.*(bootstrap ok|sweep complete)'
#   RECORD the counters here — they pin the CI Phase A asserts.

# 4. Reboot re-arm
adb reboot && adb wait-for-device
until [ "$(adb shell getprop sys.boot_completed | tr -d '\r')" = "1" ]; do sleep 2; done
adb shell wm dismiss-keyguard || true
adb shell dumpsys jobscheduler | grep com.oblivioustech.haven          # bounded poll (A6)
adb shell cmd package query-receivers --components -a android.intent.action.BOOT_COMPLETED \
  | grep BootResumeReceiver                                            # receiver live
adb logcat -c && adb shell cmd jobscheduler run -f -n androidx.work.systemjobscheduler \
  com.oblivioustech.haven <jobId>
adb logcat -v time | grep -m1 'sweep complete'                         # post-boot cold wake

# 5. Pending-wipe + disable negatives: repeat step 1's build/drive for
#    m7_worker_pending_wipe_test.dart then m7_worker_disable_test.dart (install -r, NO uninstall),
#    then step 2+3 each time, expecting the respective no-op marker and ZERO new strfry lines.

# 6. Secret scan of everything captured
bash ../tooling/e2e/ci/scan-logs-for-secrets.sh /tmp/local-m7-logs/

# 7. FGS resume after a reboot or an update (BootResumeReceiver, owner-directed 2026-11-26) —
#    CI runs this as the resume and resume-stop lanes; locally: install the plain app APK, onboard,
#    Settings→Location→enable background sharing. The enable flow shows the background
#    disclosure with the "Allow all the time" step and then, on Android 11+, requests
#    ACCESS_BACKGROUND_LOCATION alone over haven.app/background_location (Android opens its
#    permission page; after repeated denials Haven opens its app-details page instead).
#    Verify the FGS notification, `adb shell svc power reboot` (a framework shutdown, whose
#    ACTION_SHUTDOWN the running service's shutdown proof needs; a bare `adb reboot` may skip it,
#    and the boot then starts nothing and posts the notice once) or `adb install -r` for
#    MY_PACKAGE_REPLACED (on API 30-33 an update starts nothing and posts the notice once),
#    wait for boot, then:
adb shell dumpsys activity services com.oblivioustech.haven | grep -i foreground
adb shell dumpsys notification | grep '|com.oblivioustech.haven|4832|'
#    EXPECT, per ResumeRule.kt decideResume: "Allow all the time" granted (or Android 10 with a
#    foreground grant) → the service runs and logcat shows
#    `[BackgroundTask] onStart (starter=TaskStarter.system)`, no notice; not granted, or the
#    updated background disclosure not accepted → no service, and the resume notice (id 4832,
#    channel haven_resume_v1) is posted, once for each cause; sharing off or toggled off in
#    Haven → neither; Task Manager's Stop / a force stop before the reboot or update →
#    no service, and no notice once Haven has read the Stop; where it cannot tell (a reboot
#    before Android wrote the Stop's exit record, or on Android 11–13 an update) the resume
#    notice is posted once (cause UNKNOWN).

# 8. `adb root` BOOT_COMPLETED injection (optional faster iteration on google_apis images).
#    BootResumeReceiver is exported="false", so only a root shell's broadcast reaches it;
#    prefer `adb install -r` (MY_PACKAGE_REPLACED) or a real reboot:
adb root && adb shell am broadcast -a android.intent.action.BOOT_COMPLETED \
  -p com.oblivioustech.haven
```

## §6. Owner checklist (physical iPhone — cannot be automated; Simulator cannot fire BGTasks)

Everything else in M7-E is code-complete, flag-live, unit-tested, statically guarded, and (Android)
runtime-proven in CI + on the local emulator. **One** proof cannot be done by CI or the Simulator and
needs a physical iPhone with Xcode attached, because `BGTaskScheduler` refuses to run on the Simulator
(`.submit()` returns `notPermitted` there, which Haven swallows). Do this once before the public
release.

**DEFERRED IN FULL as of 2026-08-30 — the project has no iPhone** (owner constraint, recorded
verbatim in `docs/POWER_EFFICIENCY_PLAN.md` §2.5). Every item below stays **authoritative and owed**:
none of them has been replaced by a CI lane, and where a phase merged on CI evidence instead — P3 did,
on the re-based bundle in that plan's §5.3 WP3-2 — the item states what that evidence does not reach.
Run the whole checklist when hardware returns; nothing here may be deleted, weakened or silently
treated as satisfied in the meantime.

**Prerequisites:** a physical iPhone; a debug/Release-like build installed from Xcode; background
sharing enabled in Haven (Settings → Location); at least one circle with a peer who will publish a
location. The authorization tier is per row — items 1, 2, 2b, 2m–2q and 3 want Always; item 0 has one
row per tier and says which, and item 2r works under either.

0. **Background PUBLISH continuity — four rows: 0a, 0a-provisional, 0b, 0c.**
   **DEFERRED — no iPhone available (see `docs/POWER_EFFICIENCY_PLAN.md` §2.5); STILL
   AUTHORITATIVE, run when hardware returns.** ⚠️ RE-RUN REQUIRED: the first run of this item
   (2026-08-20) FAILED — publishing stopped on backgrounding — which is what motivated the
   session-object hardening (see the history entry of the same date). It has NOT been re-run
   since, and power-efficiency phase P3 (2026-09-04) changed the shape under test again and
   merged on the re-based CI bundle in `docs/POWER_EFFICIENCY_PLAN.md` §5.3 WP3-2 instead,
   because the project has no iPhone. **These rows are an owed proof, not a closed one.** Do
   not delete them, do not fold them back into one, and do not read a green
   `e2e-ios-background-publish` lane as having run them: a simulator cannot suspend a process
   on the OS's own hours-scale schedule (the 2026-08-23 second changelog entry closes with exactly
   that instruction), cannot render the status bar — so it can never tell a pill from an arrow —
   and has no `CLServiceSessionDiagnostic` answer to give
   under a provisional grant. Writing the rows out now is deliberate: the steps, the expected
   observations and the Console recipe are cheapest to record while the design is fresh, and a
   checklist reconstructed later omits exactly the details that make it decisive.

   **Why four rows.** Since P3 the iOS posture is decided by ONE predicate,
   `HavenBackgroundSessionHandler.alwaysConfirmed`, and not by `authorizationStatus`: only a
   POSITIVELY confirmed Always (iOS 18+, a `CLServiceSessionDiagnostic` with
   `alwaysAuthorizationDenied`, `authorizationRequestInProgress` and `insufficientlyInUse` all
   false) releases the `CLBackgroundActivitySession` and — with Precise Location on — clears
   `showsBackgroundLocationIndicator`. When-In-Use, a *provisional* Always (iOS reports
   `.authorizedAlways` while the second prompt is unanswered, though it still treats the app as
   When-In-Use) and every iOS 17 Always (no diagnostics API to confirm with) keep the activity
   session and the blue bar. Each row exercises one of those shapes; 0c exercises the teardown
   they share. **The confirmed-Always shape is the un-evidenced one** — see 0a.

   **Prerequisites for every row:** the prerequisites above, plus Console access to the device
   (recipe below), and the relay-side capture of `docs/POWER_MEASUREMENT.md` §3 running for the
   whole window — a peer's marker is a UI observation, the capture is the evidence. Record each
   row's outcome in `docs/POWER_MEASUREMENT.md` §9 with the date, the iOS build and the commit.

   **Console recipe (all rows).** Xcode → Window → Devices and Simulators → the device → Open
   Console, filtered on `locationd`. The decisive lines, in the order they matter:
   * `"Location subscription"` — the RunningBoard assertion locationd holds on the app. Held =
     the keep-alive was granted; `invalidated` = it was withdrawn; `#Warning Denying process
     assertion` = it was refused outright (that last one is the 2026-08-23 signature of a
     session armed after the app stopped being in use — the 2026-08-23 second changelog entry).
   * `runningboardd` `Suspending task` — the process was suspended. Any occurrence inside a
     row's stationary window fails that row.
   * the client's `desiredAccuracy` lines — the only way to observe the P3 profile switch from
     outside the app, and what `docs/POWER_MEASUREMENT.md` §6 turns into the profile-duty
     column. Expect `kCLLocationAccuracyBest` while foregrounded and a drop to 100 within about
     2 minutes of backgrounding while stationary. (I: locationd is believed to log the client's
     requested accuracy; if it does not on the build you run, record that and fall back to the
     peer-side capture — the profile is then unobservable on-device, which is itself a finding.)

   0a. **Confirmed Always — the shape P3 introduced, and the one no CI can prove.**
   *Setup:* iOS 18 or newer; grant Haven **Always** and ANSWER the second prompt (Settings →
   Privacy & Security → Location Services → Haven → Always) so the grant is confirmed rather
   than provisional; background sharing ON; at least one circle with a peer.
   *Steps:* open Haven, wait for a fix on the map, press Home (do **not** force-quit), leave the
   phone stationary with the screen off for **≥ 2 h**. Then walk ≥ 150 m and stop.
   **Expected:**
   * **No blue bar at any point (Precise Location on)** — the status-bar location **arrow**
     only. This is the OD1 claim, and it is the observation no simulator can make.
   * Settings → Privacy & Security → Location Services shows the arrow next to Haven.
   * Settings → Battery lists Haven with **Background Activity**.
   * The peer keeps receiving on the normal 72–168 s cadence for the whole 2 h, with **no
     relay-side `created_at` gap > 228 s** — the original wedge test. Grade it with
     `docs/POWER_MEASUREMENT.md` §3.5, not by eye.
   * **Added P4 — the receive side is now observable on the same capture.** Each publish instant
     should be accompanied by this device's REQ/CLOSE pair on the group plane, and there should be
     **no REQ from this pubkey between them**: the engine is paused between bursts, so a REQ that
     appears in a gap means something re-anchored in the background that must not have (a health tick
     that stayed armed, or an engine start that completed after the pause). The inbox (`#p`) REQ
     rides only every `INBOX_BURSTS_PER_REQ`-th burst; at the shipped value that is every burst, so a
     `#p` REQ per burst is expected, not a defect. This device's own receive of the PEER's location
     lands at this device's publish instants, not sub-second — worst case one peer interval plus one
     own interval plus the burst, which stays under `kReceiveSilenceThreshold`, so the sharing-health
     banner must still read healthy on resume.
   * Console: the `"Location subscription"` assertion stays held, no `Suspending task`, and the
     client's accuracy drops to 100 within about 2 minutes of backgrounding.
   * After the ≥ 150 m walk: the accuracy returns to Best and the peer sees the move within one
     interval.
   * **Then Precise Location OFF (added 2026-11-12).** Settings → Privacy & Security → Location
     Services → Haven → Precise Location off; open Haven, press Home, and repeat the stationary
     window (30 min is enough). Expected: the **blue bar IS shown** — with reduced accuracy the
     `desiredAccuracy` writes have no effect, so `indicatorRequested` keeps the indicator on, the
     other lever Apple's 16.4 rule names — the settings card names the bar, and Console shows
     no `Suspending task`. Record what the peer receives too, as a finding rather than a pass
     criterion: reduced accuracy is kilometre-scale and Apple documents it as updating at most
     a few times an hour, so how often a fresh coordinate arrives was never measured. Note
     whether the bar appears when Precise Location is turned off while Haven is BACKGROUNDED,
     or only after the next open-and-leave: the system reads the flag when an app moves to the
     background, so the second is the expected, accepted residual
     (`docs/POWER_EFFICIENCY_PLAN.md` D2).
   **If it fails** — any gap > 228 s, or any `Suspending task` — the confirmed-Always branch is
   wrong, and the revert is the indicator FLAG, the lever Apple's 16.4 rule names: make
   `HavenBackgroundSessionHandler.indicatorRequested` read `true` for every tier, so the stream
   handler asks for the indicator under confirmed Always too. Dropping `!alwaysConfirmed` from
   `wantsActivitySession` in `arm()` as well keeps the activity session like every other tier,
   but on its own it changes only the session and leaves the flag false, which is not the
   documented lever. The settings copy needs no change; it selects its sentence from
   `indicatorRequested`. Record the failure here and in `docs/POWER_EFFICIENCY_PLAN.md` §5.3.

   0a-provisional. **Provisional Always — the fail-safe cohort, and the upgrade edge.**
   *Setup:* reset Haven's location permission (Settings → General → Transfer or Reset iPhone →
   Reset → Reset Location & Privacy, or delete and reinstall), then enable background sharing
   from inside Haven and take the When-In-Use grant, leaving iOS's deferred Always upgrade
   unanswered. While it is unanswered `authorizationStatus` reads `.authorizedAlways` although
   the EFFECTIVE authorization is When-In-Use.
   *Steps:* as 0a, but 30 min of stationary backgrounding is enough for the continuity half.
   Then, **while Haven is still backgrounded**, answer the deferred prompt with *Change to
   Always*. Foreground Haven afterwards.
   **Expected:**
   * The blue bar IS shown and the activity session IS held for the whole provisional period —
     the When-In-Use posture. That is the point of failing safe (OD-P3-b): this cohort keeps the
     exact object added after the 2026-08-20 failure.
   * Publishing does not stop across the instant the prompt is answered. `arm()` never withdraws
     an in-use claim from a background callback, so the session survives the upgrade.
   * The bar clears at the NEXT foreground — the deferred invalidate runs from the scene's
     `sceneWillEnterForeground` (`SceneDelegate` → `AppDelegate.sceneWillEnterForeground()` →
     `arm()`; `applicationWillEnterForeground` until the 2026-11-28 UIScene migration) — and not
     before.
   This row is what closes the provisional half of V-P3-3 and all of V-P3-4. Nothing in CI can
   produce a provisional grant, so nothing in CI can stand in for it.

   0b. **When-In-Use — the row that already existed, restated for the native owner.**
   *Setup:* background sharing ON and only **When-In-Use** granted (deliberately NOT Always —
   this proves the foreground-started continuation path, backed by the held
   `CLBackgroundActivitySession` on iOS 17+).
   *Steps:* open Haven, confirm a fix on the map, press Home (do **not** force-quit), wait 5+
   minutes stationary.
   **Expected:** the blue status-bar location indicator stays visible the whole time (with the
   session held it shows whenever the app is backgrounded, even between fixes; under
   When-In-Use iOS shows it whether or not Haven asks for it), and a peer device keeps receiving
   this device's location on the normal 72–168 s cadence with no gap after backgrounding —
   movement is NOT required. If it STILL fails with the indicator visible, the failure is
   network-side, not CoreLocation: capture a device log around the publish attempts. If the
   indicator is NOT visible, run the Console recipe above around the backgrounding instant.
   Then repeat with background sharing OFF: **expected** — no blue indicator after
   backgrounding, the app suspends within the OS's normal grace period, and peers stop receiving
   until reopen. Since P3 the toggle-OFF stream is the same native session started with
   `allowsBackgroundLocationUpdates = false` (a pure function of the toggle, guard-pinned), so
   the pre-fix accidental keep-alive is still gone.
   While there, spot-check battery attribution over a longer backgrounded window. **The distance
   filter is no longer a variable here:** since P3 the iOS session belongs to
   `HavenLocationStreamHandler`, whose `init` sets `distanceFilter = kCLDistanceFilterNone` once
   for BOTH accuracy profiles and BOTH toggle states — there is no 1 m arm on iOS any more (1 m
   survives only on Android's foreground arm, and the `distanceFilter: -1` geolocator sentinel
   retired with the plugin path). What varies with the toggle is
   `allowsBackgroundLocationUpdates`; what varies with foreground and motion is
   `desiredAccuracy`, between Best and 100 m.
   Force-quit (swipe-kill): no iOS app continues timer-cadence publishing after termination.
   Since 2026-11-26 (owner-directed, OD-R1) a process iOS RELAUNCHES for a location event —
   items 2 and 2b, and only under Always — resumes this device's own sharing through the burst
   plane when background sharing is on and the current background disclosure (version 3 on iPhone
   since 2026-11-28) is accepted; since 2026-11-28 (D4) a background-refresh launch counts too, at
   the fix iOS delivers when it restarts significant-change monitoring (item 2n);
   the native owner refuses every other background start, and the cold-cache shortcut still never
   reaches the plugin one-shot. Under When-In-Use (this row) nothing is relaunched, so after a
   force-quit sharing stays stopped until Haven is opened (item 2f). Whether iOS relaunches at all
   after a user force-quit is item 2c.

   0c. **Stuck indicator on teardown (iOS 18 and 26).**
   *Setup:* run this immediately after 0a, and again immediately after 0b.
   *Steps:* toggle background sharing OFF from Haven's Location settings with the app in the
   foreground, then background the app.
   **Expected:** the arrow (after 0a) or the bar (after 0b) clears within a minute, and Settings
   → Location Services stops showing Haven as active. `disarm()` is unconditional — the handler
   header states the contract in one sentence, *"arm() never withdraws a claim while
   backgrounded; disarm() always does"* — so a residual indicator is an OS defect, not a Haven
   one, and the code has already released everything.
   **Known OS defect, and no code mitigation exists:** after invalidating a When-In-Use activity
   session the pill can stay stuck (Apple DTS forum threads 771422 and 783585, iOS 18/26). If it
   sticks, file Feedback with the Console excerpt and record the iOS build here. Do not "fix" it
   by holding the session longer: that trades a real privacy regression for a cosmetic one.

1. **BGAppRefreshTask fires and runs a real catch-up.** Run from Xcode on the device; enable
   background sharing; confirm a peer can publish. Background the app (Home) — this calls
   `SceneDelegate.sceneDidEnterBackground` → `AppDelegate.sceneDidEnterBackground()` (it was
   `applicationDidEnterBackground` until the 2026-11-28 UIScene migration), which arms
   `scheduleNextCatchup()` (submits a
   `BGAppRefreshTaskRequest` for `app.haven.catchup`). In the LLDB console pause and simulate launch:
   ```
   e -l objc -- (void)[[BGTaskScheduler sharedScheduler] _simulateLaunchForTaskWithIdentifier:@"app.haven.catchup"]
   ```
   then `continue`. **Expected:** `HavenBGTaskHandler.handleBGTask` runs — reschedules the next task,
   re-checks `isEnabled()`, invokes `runCatchup` over `haven.app/ios_background_catchup`. Confirm
   `CatchupService.runCatchup(isBackgroundWake: true)` executed and (if the peer published while
   backgrounded) the location decrypted and applied (visible next foreground). (Identifier =
   `HavenBGTaskHandler.taskIdentifier` = Info.plist `BGTaskSchedulerPermittedIdentifiers[0]` — parity
   CI-pinned by guard check 5.) **Expiration path:** repeat, but before `continue` also run
   ```
   e -l objc -- (void)[[BGTaskScheduler sharedScheduler] _simulateExpirationForTaskWithIdentifier:@"app.haven.catchup"]
   ```
   **Expected:** clean expiration (`setTaskCompleted`), no crash, no watchdog kill.
   **Processing task (added 2026-12-11).** Repeat both commands with `app.haven.resume` (the
   `BGProcessingTaskRequest` `scheduleNextCatchup()` submits only while `resumeConsented()` holds,
   needing a network; with an older acceptance none is pending, and a simulated launch completes at
   once with no catch-up and no processing start).
   **Expected:** the same handler runs the same catch-up, and the Diagnostic report's processing start
   reads under a minute; the refresh start does not move.
2. **SLC relaunch after termination — and a publish lands (amended 2026-11-26, OD-R1).**
   **DEFERRED — no iPhone; STILL AUTHORITATIVE.** With bg-sharing on + Always granted + the current
   (v3 since 2026-11-28) background disclosure accepted, end the process the way the SYSTEM does — a debug `exit(0)` hook,
   not a swipe (a user force-quit is item 2c). Move ~500 m+ (or Xcode *Debug → Simulate Location* / a
   GPX route).
   **Expected:** iOS relaunches Haven in the background (under UIScene, since 2026-11-28, UIKit
   passes no launch options and every launch starts in the background, so the event itself is the
   only witness); AppDelegate runs the engine and restarts SLC monitoring; the first location
   delivery to `HavenSLCHandler` calls `AppDelegate.noteLocationLaunch()`, which sets
   `launchedForLocation`, opens the `haven.launch.share` window and sends Dart `locationLaunch`; the
   pending event drives a catch-up sweep, and a backgrounded peer update is applied; **and a kind-445
   from this device lands on the relay within that wake** (MapShell's background-launch pause starts
   the native session and bursts). Record the iOS build, the commit, the time from trigger to first
   publish and the process lifetime (Console: the `"Location subscription"` assertion, `Suspending
   task`), on iOS 17, 18 and 26. Then note whether publishing continues on the 72–168 s cadence or
   stops when the background task ends — that observation is item 2j.
2b. **Relaunch REGION after termination, where SLC is quiet — and a publish lands (amended
   2026-11-26: radius 200 m, OD-R1).** **DEFERRED — no iPhone; STILL AUTHORITATIVE.** Companion to
   item 2, and the only way to exercise it: `HavenSLCHandler` now also monitors one 200 m
   (`relaunchRegionRadiusMeters`, only while `resumeConsented()` holds; otherwise 500 m,
   `receiveOnlyRegionRadiusMeters`, the radius for everyone until 2026-11-26) `CLCircularRegion`
   centred on the last delivered fix (re-centred on every SLC delivery), because SLC is driven
   by cell-tower transitions and a terminated app in a tower-sparse area can travel a long way
   before the OS calls anything "significant". Same gates as SLC (enable predicate + Always),
   released by the same `stopSLC`, and it reaches Dart through the same `runCatchup` channel,
   which carries no location. To test: with bg-sharing on + Always granted, swipe-kill the app,
   then use Xcode *Debug → Simulate Location* (or a real drive) to move **out of** the circle
   around where the app was last running. **Expected:** iOS relaunches Haven into the background,
   `locationManager(_:didExitRegion:)` fires, a catch-up sweep
   runs and a kind-445 from this device lands — same observable as item 2. Record whether the
   exit is delivered at all (amended 2026-11-28): `startMonitoring()` re-registers `haven.relaunch`
   around CoreLocation's cached fix before the exit can arrive, and Apple does not document whether
   a queued exit for a replaced region is still delivered. The significant-change fix iOS delivers
   when monitoring restarts makes the process a location launch either way (D4); note which of the
   two reached `HavenSLCHandler` first. Then verify the teardown: disable background sharing and
   confirm the region is released (Xcode's *Debug → Location* with the app relaunched shows no
   further wakes; `stopMonitoring()` iterates `monitoredRegions` so an OS-restored region is
   released too).
   **Honest ceiling — this CANNOT be proven in CI.** Region monitoring, like SLC and
   `BGTaskScheduler`, needs a real relaunch of a terminated process on hardware; the Simulator
   neither terminates nor relaunches an app for a geofence crossing, and the
   `e2e-ios-background-publish` lane only exercises what a still-running, foreground-started
   process keeps alive — the *publish* path on every leg, plus one *receive* plane per leg since
   OD4-d, and never a relaunch. Nothing
   in CI asserts that this region ever fires — only that it is armed and torn down with SLC
   (static guard + host tests). Treat item 2b as unverified until it is run here.
2c. **Force-quit (swipe) then movement (new 2026-11-26).** **DEFERRED — no iPhone; STILL
   AUTHORITATIVE.** Always, the current (v3) disclosure accepted, sharing on; swipe Haven away,
   then move ≥ 500 m.
   Best effort: record whether iOS relaunches at all (forum thread 826964 reports never on 26.4.2;
   Apple's March 2026 statement says significant-change does) and, if it does, whether a publish
   lands. The copy promises "not guaranteed" and, since 2026-12-11 (owner decision, no disclosure
   version bump), that after a swipe-away sharing can still start again by itself but iOS usually
   waits until the user has moved; this row decides nothing about the code. What Apple
   staff have said, none of it documented (amended 2026-12-11): a swipe-away sets a flag that blocks
   background launches until the user opens the app (Quinn, thread 685525, "in some circumstances iOS
   will not honour this flag"); region monitoring relaunches anyway, at most once per 3–5 minutes
   (thread 818908, March 2026) — so also leave the 200 m circle and record which source woke Haven;
   a `BGProcessingTask` can still run and a `BGAppRefreshTask` never does (thread 793189), which is
   item 2t.
2d. **Battery dead or reboot (new).** **DEFERRED — no iPhone; STILL AUTHORITATIVE.** Always, v3,
   sharing on; power the phone off and on. **Expected:** before the first unlock nothing runs (no
   launch, no publish: `resumeConsented()` reads empty UserDefaults); after the unlock plus movement,
   a relaunch and a publish.
2e. **TestFlight or App Store update while backgrounded (new).** **DEFERRED — no iPhone; STILL
   AUTHORITATIVE.** **Expected:** a relaunch on movement, then a publish. Record any stuck pill
   (FB24182791; no code mitigation).
2f. **While Using (new).** **DEFERRED — no iPhone; STILL AUTHORITATIVE.** Kill, then move.
   **Expected:** no relaunch, no publish; the settings While-Using note is shown.
2g. **v1-consent cohort (new).** **DEFERRED — no iPhone; STILL AUTHORITATIVE.** Install the
   pre-2026-11-26 build, enable sharing, update, kill, move. **Expected:** the relaunch receives and
   **publishes nothing** (no session: `LaunchSession.receiveOnly`, and the native predicate refuses);
   the next open shows the re-confirm dialog once; after Agree, item 2 passes next time. Since
   2026-11-28 the same is owed by a v2 cohort: run it again from a build that recorded version 2
   (2026-11-26 to 2026-11-28), whose acceptance never said sharing could start without movement.
2h. **Low Power Mode, and Background App Refresh off (new).** **DEFERRED — no iPhone; STILL
   AUTHORITATIVE.** Record whether relaunches happen (an archived Apple document says they are
   suppressed; UNCONFIRMED). Apple's `backgroundRefreshStatus` page says Low Power Mode disables
   Background App Refresh; record what the Diagnostic report's background-refresh and low-power fields
   read in each state (added 2026-12-11).
2i. **Indicator during a relaunch (new).** **DEFERRED — no iPhone; STILL AUTHORITATIVE.** The pill
   until the iOS 18 diagnostic confirms Always, then the arrow (OD1); on iOS 17 the pill throughout.
2j. **Lifetime of a session started from the background (new).** **DEFERRED — no iPhone; STILL
   AUTHORITATIVE.** Does the process stay executable (`"Location subscription"` held), or suspend
   when `haven.launch.share` ends? It decides whether "starts sharing again" means continuously or
   once per wake; the copy ("sharing can start again by itself … not guaranteed") covers both, and no
   doc claims that a later wake of a suspended relaunched process publishes.
2k. **`CLServiceSession(.always)` re-taken inside the launch window (new, iOS 18).** **DEFERRED — no
   iPhone; STILL AUTHORITATIVE.** The diagnostics confirm Always after a relaunch.
2l. **Catch-up floor (new).** **DEFERRED — no iPhone; STILL AUTHORITATIVE.** Drive for 10 min with
   the app backgrounded. **Expected:** at most 2–3 `runCatchup` sweeps (debug os_log; `catchupDue`'s
   five-minute floor), and the region still re-centres, so a relaunch at the next stop works.
   **Battery:** ESTIMATED only (`docs/POWER_EFFICIENCY_PLAN.md` §6.5a); `docs/POWER_MEASUREMENT.md`
   gets no row.

**UIScene rows (new 2026-11-28, with the Xcode 27 / UIScene migration and owner decision D4).** Each is
**DEFERRED — no iPhone; STILL AUTHORITATIVE.** The simulator's `RunnerTests` (launch gate, G11) proves
what one foregrounded process shows: the scene's window holds the controller `AppDelegate` keeps on
its one engine, a frame is drawn, the blur covers the window while inactive, and a location event after
the foreground is no location launch. The host tests of `ForegroundStartUpGate`
(`foreground_start_up_gate_test.dart`, groups "a location launch no scene has connected to" and "the
native report of a location launch") prove the Dart half of 2q. None of them terminates, relaunches or
suspends a process, or disconnects a scene, so none stands in for a row below.
2m. **Scene connect on a location relaunch.** Run item 2 and record, from a breakpoint on
   `SceneDelegate.scene(_:willConnectTo:options:)`, whether iOS connects a scene to the relaunched
   process before or after the first location delivery, or not at all (Apple: the system "might launch
   the scene in the background to process a location event"). **Expected** either way: one engine
   (the window, if any, shows `AppDelegate.flutterViewController`), no `sceneWillEnterForeground`, so
   `launchedForLocation` stays set; the background-capable session start is allowed and a kind-445
   lands, as in item 2. The app-switcher card of that never-opened process shows the launch screen or
   the blur, never the map (iOS draws no Flutter frame in the background).
2n. **A background-refresh launch resumes sharing without movement (D4).** Always, v3 accepted,
   sharing on; end the process the way the system does (item 2), keep the phone still, then let iOS
   launch Haven for `app.haven.catchup` (Xcode scheme: *Wait for the executable to be launched*, or
   iOS's own refresh hours later). **Expected:** the immediate fix iOS delivers when
   `startMonitoring()` restarts significant-change monitoring reaches `HavenSLCHandler`, the process
   becomes a location launch, and a kind-445 from this device lands although the phone did not move.
   Record the fix's age and horizontal accuracy (a cached or cell-grade fix is what such a launch
   gets), whether any fix arrives at all (none means no resume, which is not a failure), and how often
   iOS grants such launches over a day. **Battery:** ESTIMATED only (`docs/POWER_EFFICIENCY_PLAN.md`
   §6.5a, the 2026-11-28 note); `docs/POWER_MEASUREMENT.md` gets no row.
2o. **Scene disconnect while sharing, then reopen (the kept controller).** With sharing on, open
   Haven, press Home, and make iOS disconnect the backgrounded scene (heavy memory pressure from other
   apps; confirm the disconnect with a symbolic breakpoint on `sceneDidDisconnect:`). **Expected:**
   publishing continues on its cadence through the disconnect (the controller outlives the scene, so
   the engine sends Dart no `detached` and live sync is not stopped); reopening Haven connects a new
   scene whose window shows the same controller, the map renders, and Dart is dispatched `resumed`.
2p. **The cold user launch's transient flag.** Always, sharing on, Haven terminated; tap its icon.
   A significant-change fix can reach `HavenSLCHandler` before the scene's `sceneWillEnterForeground`
   and mark the process a location launch for that instant. **Expected:** nothing the user can see —
   `sceneWillEnterForeground` clears `launchedForLocation` and ends `haven.launch.share`, Dart's first
   lifecycle message hands the shell to the resume, the foreground consent step shows if owed, and no
   background-launch pause is left standing (check `launchedForLocation` reads false in the debugger
   once the map is up). Repeat ten times and record any start that did not reach a live map.
2q. **The `locationLaunch` re-read.** In item 2's relaunch, record with breakpoints on
   `AppDelegate.noteLocationLaunch()` and the Dart gate's `_relaunch` whether the first location
   delivery lands before or after MapShell's mount read the flag. **Expected** in both orders: the
   launch's pause is taken once, the session starts and a kind-445 lands; after the late order, the
   gate's second read (sent by `locationLaunch`) is the one that takes it.
2r. **The app-switcher blur under scenes.** Open Haven on the map with members visible, swipe up into
   the app switcher, and look at Haven's card; return to Haven. **Expected:** the card is blurred
   (`SceneDelegate.sceneWillResignActive`; also installed when a scene connects), the blur is gone
   once Haven is active again (`sceneDidBecomeActive`), and the card is blurred after a scene that
   iOS reconnected in the background (item 2o), with no blurred flash on a normal open. In-app
   screenshots are not blocked (iOS has no `FLAG_SECURE`).
2s. **A process started before the first unlock (new 2026-12-06; not a UIScene row).** **DEFERRED —
   no iPhone; STILL AUTHORITATIVE.** As 2d, onboarded; after the power-on leave the phone locked
   ≥ 10 min (move, so iOS has a reason to wake Haven), then unlock and open Haven from its icon.
   Record from Console whether a Haven process logged before the unlock. **Expected:** the map,
   never Welcome or the create screen, and the circle's peers within a minute. If a pre-unlock
   process survives to the open, `main()` seeded the onboarding flags from UserDefaults that read
   empty (`haven-core/SECURITY.md`) and the Keychain read failed (`errSecInteractionNotAllowed`, a
   typed failure, never "no identity"); the second is recovered in process
   (`expectedIdentityProvider`), the first is not — Welcome here is a defect, and its fixes (start
   the engine only once protected data is available, or have `main()` wait for it) are an owner
   decision.
2t. **A processing-task launch, including after a force-quit (new 2026-12-11; not a UIScene row).**
   **DEFERRED — no iPhone; STILL AUTHORITATIVE.** Always, v3 accepted, sharing on, Background App
   Refresh on, Low Power Mode off. (a) End the process the way the system does (item 2), leave the
   phone still, idle, locked and on a network overnight. (b) Repeat after swiping Haven away.
   **Expected:** in (a) iOS may launch Haven for `app.haven.resume`; the significant-change fix that
   `startMonitoring()` restarts makes it a location launch (D4) and a kind-445 lands, as in item 2n;
   the Diagnostic report then shows a processing start (and a location one). (b) is best effort: an
   Apple DTS engineer says a processing task can still run after a force-quit (thread 793189), Apple
   documents nothing, and Haven promises nothing; record whether it ran at all over a few nights.
   **Battery:** ESTIMATED only; `docs/POWER_MEASUREMENT.md` gets no row.
2u. **A visit relaunch (new 2026-12-11; not a UIScene row).** **DEFERRED — no iPhone; STILL
   AUTHORITATIVE.** Always, v3 accepted, sharing on; end the process the way the system does (item 2),
   go somewhere and stay there 10+ minutes, then leave. **Expected:** iOS relaunches Haven for a visit
   (Apple: "If your app is terminated while this service is active, the system relaunches your app when
   new visit events are ready"); `locationManager(_:didVisit:)` reaches `HavenSLCHandler`, the process
   becomes a location launch and a kind-445 lands; record whether the visit or the restart's
   significant-change fix arrived first. Then with only the v2 disclosure accepted (item 2g's cohort):
   no visit relaunch at all (visits are stopped without the current consent). Then disable background
   sharing: no further visit wakes (`stopMonitoring()` stops visits).
3. **Opt-out + rollback sanity.** Disable background sharing. **Expected:** `stopSLC` +
   `cancelAllBGTasks` fire; repeat steps 1/2 and confirm nothing runs (no wake, no relay contact).
   Re-enable → resumes.
4. **Locked-device wake.** Lock the phone soon after backgrounding; confirm no crash and a clean no-op
   or successful sweep per the keychain-accessibility note in `haven-core/SECURITY.md`.

**Android rows (new 2026-11-26, OD-R2) — device behaviour no lane reaches.** Each is **DEFERRED —
no device of that kind in CI; STILL AUTHORITATIVE** and needs a physical Android phone:
- **A1 — the real permission page.** Enable background sharing on Android 11+: the disclosure
  carrying the "Allow all the time" step, then Android's own location page for Haven (not a dialog);
  choose the option, BACK, and the settings all-time advisory clears on return. Deny twice: the next
  attempt opens Haven's app-details page instead. (Lane leg P was not implemented.)
- **A2 — Android 11–13 sticky restart without "Allow all the time".** Kill the process; if the
  system restarts the service, it posts the resume notice and stops (host-tested only; no lane runs
  API 30–33).
- **A3 — permission auto-revoke** (unused-app hibernation) interacting with the resume rule:
  UNVERIFIED.
- **A4 — OEM killers** (Samsung "Sleeping apps", Xiaomi Autostart): whether `BOOT_COMPLETED`
  reaches the receiver at all.
- **A5 — Android 15+ force-stop:** the notice's pending intent is cancelled; nothing runs until the
  user opens Haven (a force stop removes the resume watchdog's job with every other).
- **Release checklist (Play Console):** the background-location permission declaration and its
  video are required now that `ACCESS_BACKGROUND_LOCATION` is REQUESTED; the video shows
  `LocationDisclosureDialog` with the all-time step, then the OS page.

**Already covered — do NOT re-do here:** Android WorkManager wake / isolate bootstrap+decrypt / reboot
re-arm / consent+pending-wipe no-ops / strfry silence → CI `background-catchup` lane + the local
pixel8a runbook (§5 / D6). iOS mirror write + handler registration → CI `e2e-ios`
(`ios_bg_mirror_test.dart` + plist assert). Fork-safety / writer exclusion → deterministic Rust tests
(`write_lock.rs`, `manager.rs`).

## §7. Rollback story (one commit re-inerts everything)

A single revert commit flips the four live switches back and removes the two CI expectations that
assume them, restoring the exact pre-M7-E posture (which shipped green):
1. `live_sync_provider.dart`: `backgroundCatchupEnabled = false` (re-add the ignore comment if analyze
   wants it).
2. `AndroidManifest.xml`: remove `BootResumeReceiver` (the plugin RebootReceiver is already
   `tools:node="remove"` since 2026-11-26, and `autoRunOnBoot` is already gone).
3. `background_location_manager.dart`: nothing (no boot option is set since 2026-11-26).
4. `check_m7_native_wake_guards.sh`: revert checks 14a/14c/14e/14f/14g/14h/14i (14b/14d — the
   liveSync and RestartReceiver pins — stay; state-independent).
5. `tooling/e2e/lanes.json`: remove the `background-catchup` row (the lane's script self-guards on the flag
   and fails loudly if forgotten). The `ios-bg-mirror` row's mirror assert flips its expectation or is removed;
   `ios_bg_mirror_test.dart`'s internal `isTrue` assert flips too (A10).
6. `ios_background_catchup_test.dart`: flag pin back to `isFalse`.

Already rollback-safe by prior design (no further action): `cancelBackgroundCatchup()` is
flag-independent so stale WorkManager tasks from a flag-ON build remain cancellable; the iOS mirror is
rewritten `false` on every launch of the rolled-back build, re-inerting Swift scheduling on first run;
the worker bootstrap may remain in-tree dead (registration is flag-gated + the iOS handler gate-0/1
returns). Field devices that never update still hold a registered periodic task — its every wake
re-checks the DURABLE consent key + C3 chokepoint (A1's gate 0 also re-inerts on-update), so user
opt-out remains enforced even on stale builds.

## §8. Explicit out-of-scope

- `liveSyncEnabled` flip, engine e2e, persistent-connection SECURITY.md disclosure → **M11**.
- `enablePeriodicSelfUpdate` (M5 kill-switch) and the self-update path.
- RestartReceiver: stays disabled + `tools:node="replace"` forever (guard-pinned, 14d).
- M9 / MIP-05 push — deferred by owner decision (guard check 9 enforces no push creep).
- Rust-side "refuse to open DB while pending-wipe marker set" (fully closes D2's LOW-severity ms-window;
  deliberate follow-up).
- Physical-ANDROID OEM matrix (aggressive battery managers) — post-release monitoring item; the AVD
  lanes + pixel8a runbook are the M7-E bar per §F.
- Physical-iPhone BGTask fire (§6).
- Any change to `CatchupService`, the FGS publish path, MDK, or the FFI surface.

## §9. Claim → verification map (every load-bearing claim, one line each)

| Claim | Verified by |
|---|---|
| Flag flip is complete & stays flipped | guard 14a + flipped unit pin |
| Registration actually registers (flag ON) | Phase A dumpsys assert |
| Worker isolate boots Rust+keyring+SQLCipher cold | Phase A `bootstrap ok` marker |
| Worker terminates in receive-only chokepoint, not authoring (since W9o-1b: the receive, then what the wake was permitted to send of a circle's changes and a leave's carry-on claiming no foreground, never a location — SECURITY.md "Scheduled background wakes (M7)") | guard 14f + code review + Phase A counters |
| Sweep decrypts real peer MLS traffic | Phase A `locations>=1` (pinned locally first) |
| Consent gate blocks a leaked wake w/ zero network | Phase C2 marker + strfry-silence |
| NEW pending-wipe gate blocks w/ zero network | unit order tests + Phase C1 |
| Gate order flag→consent→wipe→fgs→foreground | single order unit test + guard 14g |
| Job survives reboot (WorkManager persistence) | Phase B dumpsys-after-boot (bounded poll, A6) |
| BootResumeReceiver resolvable for BOOT_COMPLETED + MY_PACKAGE_REPLACED, plugin RebootReceiver absent | Phase B query-receivers + guard 14c + `check_apk_resume_wiring.sh` (release APK) |
| A reboot/update resumes the FGS only under the resume rule, else the notice, once for each cause | lane `resume`, legs U1 R U2 B1 B2 U3 + `BootResumeTest.kt` + `background_resume_gate_test.dart` + guard 14s |
| A sticky restart after a kill passes the same gate; a catch-up run while it shares (forced, unless one already has) reaches the Dart worker (the control that makes leg C's no-Dart check able to fail) and leaves both jobs enqueued | lane leg K (with the background grant + battery exemption only) + gate unit tests |
| After the user's Stop nothing restarts sharing or connects until the user opens Haven — no reboot, update, watchdog run or catch-up run — and both jobs are cancelled; no notice is posted once Haven has read the Stop, and where it cannot tell, the one UNKNOWN notice of the next row (owner-directed 2026-12-11/12) | lane legs WU and F (`resume`), S, W, W2 and C (`resume-stop`) + `UserStopTest.kt` + `BootResumeTest.kt` + guards 14p, 14r, 14t |
| A reboot with no proof the task outlived its boot (no framework shutdown), or an Android 11–13 update, starts nothing and posts the notice once (cause UNKNOWN) | lane legs N and S + `UserStopTest.kt` (the verdict on every SDK, 11–13 included) + guards 14q, 14r (the real SDK reaches the verdict); no lane runs API 30–33 |
| An iOS location launch (since 2026-11-28, D4: the first location event in a process no scene has brought to the front) resumes sharing only under Always + the current consent (v3 on iPhone) | host tests (incl. `foreground_start_up_gate_test.dart`'s `locationLaunch` re-read) + `check_ios_background_publish.sh` 4d/6d/9b/9c/20 + `RunnerTests` (the launch rule's truth table, and no launch after the foreground); device: §6 items 2–2l and 2m–2r (DEFERRED) |
| FGS-vs-worker & authoring-vs-sweep exclusion | Rust tests `write_lock.rs:128` / `manager.rs:9765` + gates 3–4 |
| iOS mirror true + Swift handlers reachable | D7 sim target + plist assert |
| iOS BGTask fires on hardware | owner checklist §6 (explicitly out of CI) |
| No secrets in any new log | presence-only markers by construction + `scan-logs-for-secrets.sh` |
| Rollback is one commit | §7 recipe (switch list closed and enumerated) |

---

# Part III — Design history & correctness contracts

*The fork-safety spine. These binding contracts and the Haven-owned persisted marker are the reason
the background receive path is safe without touching MDK (written for a sweep that only received;
what a permitted one sends is `haven-core/SECURITY.md` "Scheduled background wakes (M7)"). Superseded design drafts (v1→v3.1) are
condensed into the changelog; the load-bearing contracts and the marker design are stated formally
here as current truth.*

## Binding correctness contracts (the spine)

- **C-NOFORK-1 (single author):** No background/catch-up path may ever AUTHOR, STAGE, MERGE-its-own,
  FINALIZE, CONVERGE, or CLEAR a *foreground-authored* commit. Concretely forbidden in
  `decrypt_receive_only`: `self_update`, `add_members`, `remove_members`, `finalize_pending_commit`,
  `converge_commit`, `run_autocommit_converge`, opening a settle window. **Only the single foreground
  process advances epochs via its own commits.**
- **C-NOFORK-2 (regime-2 skip, pre-decrypt):** Before decrypting a group `kind:445`,
  `decrypt_receive_only` MUST check `has_pending_commit(nostr_group_id)` (persisted — the Haven marker
  below). If TRUE → **skip: do not decrypt, do not advance cursor.** Prevents (a) blind-applying a
  same-epoch sibling onto our divergent branch and (b) MDK auto-staging over / clearing the
  foreground's pending commit. Cross-process visible via the shared encrypted DB.
- **C-NOFORK-3 (in-process serialization):** When an engine `SESSION` exists in-process, catch-up
  holds `gate.for_group(hex).lock().await` (the same `MlsWriteGate` the engine worker and foreground
  finalize hold) around each group's decrypt. When no `SESSION` exists (cold background wake / when
  the FGS isolate is the only writer), C-NOFORK-2's persisted check + the process-global `WRITER_LOCK`
  (Part I §B) + MDK's rollback-journal `SQLITE_BUSY` (a second concurrent writer errors, never
  corrupts/forks) are the guard. Both layers together are fork-safe. (Android background is
  SAME-PROCESS ONLY — no separate-process WorkManager MLS writer, since MDK sets no `busy_timeout`.)
- **C-CONVERGENT-MERGE:** Passively merging a peer's already-valid broadcast commit
  (`GroupUpdate{None}`, epoch N→N+1) is CONVERGENT, not divergent — it authors nothing. Permitted, and
  advances the cursor (matches `plan_outcome`; peer merge authors nothing — `commit.rs:83`).
- **C-CURSOR (lossless, batch-level):** Per circle, sort candidates ascending by `(created_at, id)`,
  process in order, advance the cursor high-water-mark ONLY to the `created_at` of the last event in
  the longest **contiguous prefix of applied events** (Location or applied `GroupUpdate{None}`). STOP
  the advance at the first skipped / AutoCommit / competing / unprocessable event — so an un-applied
  commit is always re-fetched next wake. (`advance_sync_cursor` is monotonic-max, `manager.rs:2776`; a
  bare per-event advance would permanently skip.)
- **C-BG-MEMBERSHIP (scoped limitation, owner-accepted):** Background catch-up does NOT drive
  membership. A peer proposal that MDK auto-stages during a background decrypt (reachable only when NO
  pending commit pre-existed, per C-NOFORK-2) is **NEVER cleared** — leave the staged commit in place
  (so the marker stays set and future wakes skip), **stop the cursor before it**, and let the
  FOREGROUND engine / anti-entropy converge it on next foreground. A bounded, documented delivery
  deferral consistent with the migration's D3 ("prevent new forks only") and "receive-only =
  eventual-consistency-on-next-foreground." (This corrects v2's clear-then-defer, which permanently
  dropped the leave — MDK's `auto_commit_proposal` `mark_processed`es the proposal, so a cleared
  proposal is never re-delivered.) The AutoCommit case is rare in background (proposals are typically
  admin-committed while the admin is foreground).

## ~~MDK stays PRISTINE at v0.7.1 (rev 93ae324)~~ — the research that forces the Haven-owned marker

> **The PIN in this heading is history, and so is the marker (noted 2026-09-09, corrected at the v0.10.4
> migration).** Haven left v0.7.1 on 2026-07-18 for MDK v0.9.4, rev `e391adc133a9…`
> (`docs/MDK_DARKMATTER_MIGRATION_PLAN.md`), and now pins v0.24.0, rev `17ed8861…` (`haven-core/Cargo.toml`); §E's
> heading in Part II carries the same stale pin for the same reason. The Haven-owned staged-commit marker this
> section argues for went at the Dark Matter cutover: the engine owns convergence and publish-before-apply, so the
> catch-up sweep needs no marker (`haven-core/src/relay/catchup.rs`). What survives is the no-fork rule. Read the
> version numbers and the marker design in this section as the state of the research when it was done.

C-NOFORK-2's ideal primitive would be MDK's `load_mls_group(id)?.pending_commit()`, but it is
**inaccessible in the pinned MDK**: `load_mls_group()` is `#[cfg(feature="debug-examples")]` pub /
else `pub(crate)` (`mdk-core/src/groups.rs:318-337`), maintainer-flagged "not for production use";
`get_group()` returns a storage record with no `pending_commit()`. haven-core does not (and should
not) enable `debug-examples`.

Upstream research (all refs): our pin `93ae324` = v0.7.1; latest tag v0.8.0; `parres-hq/mdk` and
`marmot-protocol/mdk` are the same repo. **NO version/branch exposes a public pending-COMMIT
detector** — v0.8.0's new public `pending_member_changes`/`pending_added_members_pubkeys`/
`pending_removed_members_pubkeys` read `pending_proposals()`, NOT `pending_commit()` (they miss a
staged self-update/membership commit — the actual regime-2 hazard). **NO ref adds `busy_timeout`.**
Owner rule: no fork/patch of MDK; upgrade only if a later commit provides the function — it does not.
→ **MDK stays clean at v0.7.1.** A v0.8.0 upgrade is deferred (orthogonal, high-risk MLS-core bump
that would invalidate the M3b/M4/M6 behavior pins; does not help M7).

## The Haven-owned persisted `staged_commits` marker (replaces the infeasible MDK primitive)

**Table** in `circles.db` (SQLCipher, shared, cross-process visible):
```sql
staged_commits(nostr_group_id_hex PRIMARY KEY, staged_epoch, updated_at)
```
`nostr_group_id_hex` stored **canonical lowercase** (matching `canonical_group_hex`) to avoid a
case-split write/read. `has_pending_commit(nostr_group_id) -> bool` = row exists. This faithfully
mirrors MDK's `pending_commit` lifecycle without touching MDK internals.

**SET at ALL SEVEN staging paths that leave an unmerged MDK pending commit** (the earlier plan listed
4 and MISSED three live Dart admin flows — a fork risk). Implement via ONE private helper
`CircleManager::mark_group_staged(nostr_group_id)` called by each:
1. `self_update` (`manager.rs:2567`)
2. `add_members` / `add_members_with_welcomes` (`:975` / `:1029`)
3. `remove_members` (`:1095`)
4. `propose_admin_handoff` → `update_admins` (`:652`)
5. `propose_self_demote` → `self_demote` (`:855`)
6. `update_circle_relays` → `update_relays` (`:708`)
7. the `AutoCommit` outcome of `process_message_classified`

`create_circle` is EXCLUDED (MDK `create_group` self-merges its initial commit — no pending commit).

**CLEAR via a chokepoint — the two lowest-level verbs** `finalize_pending_commit` (→
`mdk.merge_pending_commit`, `:2551`) and `clear_pending_commit` (→ `mdk.clear_pending_commit`,
`:2597`), via helper `CircleManager::mark_group_unstaged`. EVERY finalize/clear path funnels through
these — `finalize_relay_update` (`:831`), `converge_commit`'s internal clears (`:2658` + loser legs),
`propose_leave`/`complete_leave` pre-clears (`:895` / `:934`), path-B `gated_converge`/`gated_abort` —
so clearing the marker inside those two methods covers all of them automatically.

**Crash-safe ordering (the two DBs cannot be atomic — `circles.db` and MDK's DB have no cross-DB
txn):**
- **SET-BEFORE-STAGE:** mark, then call the MDK stage; on stage error, best-effort un-mark.
- **CLEAR-AFTER-MERGE/CLEAR:** call MDK merge/clear, then un-mark.

A crash in either window leaves a **STALE marker** (MDK has no pending, marker set) → over-skip →
self-heals on next foreground finalize/clear; it **NEVER** leaves the fork-unsafe (staged, unmarked)
state. Pinned by a crash-window-simulation test.

**`has_pending_commit` FAILS CLOSED:** any `circles.db` open/read error (locked-device pre-first-
unlock, momentary lock) → return `true` (assume pending → skip decrypt), NEVER fail-open to `false`.
`run_catchup_all_circles` no-ops cleanly (empty `CatchupOutcome`) when storage is unavailable.

**Marker-consistency invariant (the load-bearing new contract):** the marker MUST be set/cleared
under the same gate as the corresponding MDK stage/finalize/clear, so it can never disagree with MDK's
real `pending_commit` state. A stale marker (set but MDK cleared) = a group wrongly skipped
(liveness; self-heals on next foreground finalize). A missing marker (MDK staged but marker absent) =
a fork risk (bg decrypts a sibling over a real pending commit) — so the WRITE sites must be
exhaustive. Enumerated + tested (`marker_matches_mdk_pending_state_after_every_op` drives each of the
7 staging methods + each finalize/clear path and asserts `has_pending_commit` == MDK's actual state).

**Foreground engine is intentionally marker-BLIND:** `EngineProcessor::process_group_event` does NOT
read the marker (it holds the gate + settle window instead); only `decrypt_receive_only` (catch-up)
reads it. Path-B converge clears the marker via the finalize/clear chokepoints. (Defense-in-depth: the
foreground path-B auto-commit leg also calls `mark_group_staged` to close the marker-absent window
during the settle wait / a mid-converge kill — not a fork, since MDK's
`OwnCommitPending→CompetingCommit→Skipped` is the structural barrier.)

**M10 teardown (lands with the marker):** `wipe_all_staged_commits()` (Rust+FFI) + bulk
`reset_all_sync_cursors()` wired into `deleteIdentity`; `DELETE FROM staged_commits WHERE
nostr_group_id_hex=?` in the `delete_circle` cascade (`storage.rs:824-877`) = wipe-on-leave; Dart:
`Workmanager().cancelAll()`, SLC stop, `BGTaskScheduler.cancelAllTaskRequests()`, clear
`kBackgroundIdleKey`/`kBackgroundSharingKey`.

## DoS + presence-only hardening (folded during implementation)

- `run_catchup_all_circles` caps every REQ (`group_filter(...).limit(CATCHUP_MAX_EVENTS_PER_PAGE=500)`,
  at strfry's `maxFilterLimit` so our own limit is the binding one) AND bounds the backward chase that
  follows a truncated page — `CATCHUP_MAX_PAGES_PER_CIRCLE=8`,
  `CATCHUP_MAX_EVENTS_PER_CIRCLE=4000` accumulated, plus the sweep deadline between pages — AND
  deadline-checks the inner decrypt loop. A malicious relay can't flood a circle's REQ into a
  background CPU/battery DoS, and hitting any bound marks the window incomplete so the cursor holds
  rather than skipping the tail (not a fork).
- `decrypt_receive_only` does NOT call `resync_circle_relays_from_mdk`; `ReceiveOnlyOutcome` /
  `CatchupOutcome` are all-counter structs (leak-free `Debug` by construction); storage-error debug
  logs route through `redact_hex_sequences`.

---

## Changelog (condensed)

- 2026-07-01 — v2 background-catch-up design RE-CONFIRMATION **REJECTED** (marmot): the C-NOFORK-2
  primitive `load_mls_group().pending_commit()` is inaccessible in the pinned MDK; cross-process
  fallback silently loses messages; background AutoCommit clear permanently drops the leave.
- 2026-07-01 — **v3 decision:** MDK stays pristine at v0.7.1 (rev 93ae324); adopt the Haven-owned
  persisted `staged_commits` marker as C-NOFORK-2's cross-process pending-commit detector; Android
  background restricted to same-process only.
- 2026-07-01 — v3.1 corrections folded (marmot round-3 REJECT-but-foldable, security SAFE-TO-BUILD):
  7 exhaustive marker SET sites (was 4); finalize/clear chokepoint; SET-BEFORE-STAGE / CLEAR-AFTER-
  MERGE crash-safe ordering; `has_pending_commit` fails closed; background AutoCommit never clears.
- 2026-07-02 — **M7-0..M7-4 post-implementation QC:** marmot FORK-SAFE, rust SHIP, security
  SAFE-AFTER-FIXES, flutter SHIP-AFTER-FIXES; all must-fixes folded (marker set on the foreground
  path-B auto-commit leg; 512-event/deadline DoS cap; redacted storage-error logs). Ships flag-OFF.
- 2026-07-02 — the first full native-wake draft (Android `workmanager` + `RebootReceiver`; iOS SLC/
  BGTask) was **REVERTED in full** (security REJECT): false "circles.db is WAL" premise (it is
  rollback-journal, `busy_timeout=0`), missing `DartPluginRegistrant`, `tools:node="replace"` on
  RebootReceiver, iOS `[weak channel]` capture, cancel-only-on-delete privacy regression.
- 2026-07-02 — approved master plan (Part I) produced (research → 1 draft → 4 reviewers, all
  APPROVE_WITH_FIXES, architecture unanimous), superseding the reverted native-wake draft; the writer-
  exclusion fix reframed as the real process-global Rust `WRITER_LOCK` (not the false shared-SESSION
  gate). M7-C/M7-D implemented **inert** (flag OFF), staged.
- 2026-07-05 — **M7-E DONE:** all M7 flags flipped LIVE on both platforms; Android WorkManager stub
  replaced with the real background-isolate bootstrap; iOS `applicationDidEnterBackground` re-arm
  added; static guard pins the released state (14a–14i); `e2e-background-catchup` runtime-proof lane added.
  Independent confirmation returned APPROVE-WITH-FIXES; amendments A1–A11 folded (Part II). Only
  remaining item: the physical-iPhone BGTask owner check (§6). `liveSyncEnabled` remains M11-owned and
  `false`.
- 2026-07-19 — **iOS background PUBLISH fix (unified stream).** Part I's premise that "iOS keeps the
  main isolate alive while actively sharing" was found broken in the field: geolocator supports only
  ONE position stream (Dart-side cache + native single-listener), so the pause-time
  `getBackgroundLocationStream()` silently returned the already-active foreground stream and the
  background `AppleSettings` never reached CoreLocation; additionally the publish path's one-shot
  `getCurrentPosition` uses a plugin CLLocationManager that never enables background delivery. Fix
  (separate change, own plan/review cycle): ONE unified stream whose iOS AppleSettings are a pure
  function of the background-sharing toggle (`locationStreamProvider` watches it; toggle-OFF now pins
  `allowsBackgroundLocationUpdates:false` — removing an accidental keep-alive for non-consenting
  users), publish cycles are served from the stream's cached fix, the send scheduler + motion trigger
  keep running through an iOS pause, and the C4 mid-pause-disable watcher moved to `_onPaused`'s iOS
  branch UNCONDITIONALLY (it was previously unreachable under the live `liveSyncEnabled` default —
  found by independent review, fixed pre-implementation). CI: `check_ios_background_publish.sh` in
  repo-guards + host tests; runtime proof = §6 item 0.
- 2026-08-20 — **iOS background PUBLISH hardening (CoreLocation session objects).** The owner's
  physical-iPhone test of §6 item 0 FAILED: publishing stopped on backgrounding despite the
  2026-07-19 fix being verifiably correct at every app layer (Dart pipeline, plugin flag
  application, plist, Keychain accessibility — four independent audits). Diagnosis (strongest
  remaining hypothesis; the legacy contract's documented rules say the config *should* work, but
  the field record of identically-configured apps being suspended on modern iOS is extensive):
  Haven relied solely on the LEGACY `allowsBackgroundLocationUpdates` contract, while Apple's
  supported background-location declaration since iOS 17 is `CLBackgroundActivitySession`
  (the When-In-Use background mechanism — keeps the app "effectively in-use") and since iOS 18
  `CLServiceSession(.always)` (Always is only *effective* for the modern delivery APIs while one
  is held). Fix: new `HavenBackgroundSessionHandler` (ios/Runner) holds both sessions while
  background sharing is enabled — armed synchronously in BOTH `didFinishLaunching` branches (the
  relaunch-retake window is seconds) and on every `applicationWillEnterForeground` (which also
  drops a held `.always` session after a Settings downgrade, closing the only OS-prompt path);
  `CLServiceSession` is created only when Always is ALREADY granted (never prompts). Dart:
  `IosBackgroundSessionService` (channel `haven.app/ios_background_session`), armed by
  `BackgroundSharingNotifier` with load-bearing ordering persist → arm → state-flip
  (session-before-stream-restart rule) and disarmed on every disable (Rule 10). map_shell's
  pause watcher now covers BOTH consent edges (C4 teardown AND the R1 stale-toggle re-arm: a
  pause racing the notifier's async load used to read `false` and never re-arm). CI:
  `check_ios_background_publish.sh` checks 8–10 pin the handler/AppDelegate/notifier invariants;
  NEW `e2e-ios-background-publish` lane drives a REAL OS background transition on the simulator
  (second-app launch → genuine `applicationDidEnterBackground`) and asserts session armed +
  publishes continue + the toggle-off negative twin — the first OS-level backgrounding proof in
  CI. (Amended 2026-08-23: the lane suspended twice, but neither run had a background-capable
  session armed in time, so neither said anything about the simulator either way — see the two
  entries below. §6 item 0 remains the final proof and MUST be re-run on a physical iPhone.)
  Post-implementation security review closed three gaps in the same change: (1) the load-time
  disclosure reconcile now actively disarms + runs `disableBackgroundScheduling` (the native
  launch arm had already read the stale `true` before Dart ran), with the disclosure key ALSO
  ANDed into the native arm predicate as a belt; (2) `arm()` now gates ALL session creation on
  granted authorization (When-In-Use or Always) — creating `CLBackgroundActivitySession` while
  `.notDetermined` (e.g. after a TCC reset with a persisted-true toggle) could otherwise drive a
  launch-time prompt the user never initiated; (3) `cancelNativeSchedulers` now also disarms, so
  identity deletion (which keeps the toggle pref) releases the keep-alive instead of re-arming it
  on every later launch. All three are pinned by guard checks 8/10.
- 2026-08-23 — **The bg-publish lane was proving nothing (CI run 32646436116).** P2 asserted ≥2
  kind-445 events in the 396 s after the real backgrounding and counted 0. Not a publish
  regression: the drive overrode `locationServiceProvider` with `FakeLocationService`, whose
  stream yields once and closes, so `Geolocator.getPositionStream` was never called and NO
  `CLLocationManager` updates session existed in the process — the drive had faked away the one
  mechanism `HavenBackgroundSessionHandler.swift:9-11` names as keeping the app executing
  (`CLBackgroundActivitySession` extends authorization, not execution; the log's
  `serviceSessionHeld=false` after arm is consistent). iOS therefore suspended the app ~28 s
  after backgrounding, and the oracle — co-resident in that process — was frozen with it: the
  P2 heartbeat printed `20s of 396s elapsed` at 15:14:59 and `40s of 396s elapsed` at 15:40:36,
  20 s of Dart clock across 25 min 37 s of wall clock. The 396 s timer expired on resume and
  returned its partial (0) set from a subscription whose socket had died. That the app then
  published while still reporting itself backgrounded (`profile anti-entropy tick skipped
  (background)` in the same instant as `publish done — accepted=1`) is the positive proof the
  publish pipeline was never stopped by backgrounding. **This means the simulator DOES suspend a
  backgrounded app**, correcting the 2026-08-20 entry above — what §6 item 0 still uniquely
  proves is the physical device's keep-alive under a real CoreLocation session, not that
  suspension is unreachable in CI. Fix: the drive runs the production `GeolocatorLocationService`
  (guard check 11 now forbids injecting a fake location service into this lane) behind a
  pre-mount authorization gate; the host drips two simulated fixes 5 m apart every 10 s. With
  background sharing ON the stream sets NO distance filter (`geolocator_location_service.dart:659`
  — `-1` = `kCLDistanceFilterNone`; Unit F, 2026-08-28), so the 5 m step no longer has a filter to
  clear — its only remaining role is to keep fixes flowing. The alternation still matters:
  displacement never nears `kMotionTriggerDistanceMeters` (100 m), so the drip cannot become a
  second publish driver. P2 gained `_failIfSuspended`, which compares wall clock against the wait's own duration
  (slack = 6 missed heartbeats) and reports a freeze as a freeze BEFORE counting, so a suspended
  run can never again be misreported as "the app stopped publishing". The ≥2 bound and the 396 s
  window are unchanged. The host's two waits are now derived rather than picked: `DISABLE_WAIT_SECS`
  = 900 (611 s worst case + half again) and `DISARM_WAIT_SECS` = 210 (200 s settle + 10 s
  in-flight grace), the latter bounded above by the 228 s kind-445 NIP-40 expiration so a leaked
  event cannot age out before the re-fetch sees it — replacing the 1500 s that let this
  suspension burn 25 min and surface as an ambiguous zero.
- 2026-08-23 (second entry) — **The bg-publish lane's own drive never armed the background stream
  (CI run 32661622879).** The 2026-08-23 fix above made the diagnosis honest — `_failIfSuspended`
  correctly reported "iOS SUSPENDED the app during P2: a 396 s wait took 1145 s" — but the lane
  still failed, now with the production `GeolocatorLocationService` AND a live 10 s
  simulated-location drip. That run's own `sim.logarchive`, parsed off the CI artifact, names the
  cause and it is **the drive, not the simulator**: at `20:03:28.804` the toggle flip tore the
  FOREGROUND location subscription down (`LocationSubcription #pwrlog client unsubscribing`) —
  Riverpod's `invalidateSelf` runs a provider's `onDispose` synchronously and defers the REBUILD to
  `markNeedsBuild` — and the replacement subscription with `setAllowsBackgroundLocationUpdates:
  allows:1` did not start until `20:03:36.860`, **0.43 s after SpringBoard had already set
  `visiblity is no`**. Eight seconds with no location session at all, because
  `IntegrationTestWidgetsFlutterBinding` inherits `LiveTestWidgetsFlutterBindingFramePolicy
  .fadePointers`, under which no widget build runs until the test pumps — and the drive pumped
  nowhere between `setEnabled(enabled: true)` and the backgrounding. locationd's response is in the
  same log: `#Warning Denying process assertion` ×10 across `20:03:36.687`-`.862`, then
  `20:03:38.812` it invalidated the `"Location subscription"` RunningBoard assertion it had been
  holding on the app, and at `20:04:12.273` runningboardd logged `Suspending task` once the app's
  own `FinishTask` grace expired. No jetsam, no memory kill; the app stayed suspended 1109.7 s
  until the host re-foregrounded it, and its ~110 queued `didUpdateLocations` callbacks all drained
  within 30 ms of the resume. A background-capable session may only be established while the app is
  in use — this one was established 0.43 s after it stopped being.
  **This retracts the previous entry's inference** that the two prior suspensions demonstrated
  anything about the simulator: run 32646436116 had no location session (faked service) and run
  32661622879 had one that arrived too late, so neither ever tested the keep-alive.
  Fix: P1 now pumps after the enable and waits for a FRESH fix from the rebuilt
  `locationStreamProvider` before signalling READY, so the session is live and delivering while the
  app is unambiguously foregrounded; guard **check 12** pins the pump, the wait and the
  `locationStreamProvider` assertion to the slice between the enable and the READY marker
  (mutation-tested against three ways of removing them). P2 split into **P2a** (a per-circle tick
  driven through the production scheduler from the backgrounded process must reach the relay —
  answerable inside any background grace, so "the pipeline broke" and "the process was frozen" stop
  being the same observation) and **P2b** (the unchanged ≥2 events / 396 s claim, now anchored
  `since` P2a's event so a driven publish cannot count toward it). P3 gained a direct, non-vacuous
  assertion — `isActiveForTest` must be false immediately after the disable, observed from the
  still-backgrounded process — because a suspended app is silent on the wire whether or not the
  disable worked, which made the settle-window diff alone vacuous here.
  **OPEN, and an owner decision if it lands:** Apple lists "the `UIBackgroundModes` key" among the
  features "not available in Simulator"
  (<https://developer.apple.com/documentation/xcode/testing-in-simulator-versus-testing-on-hardware-devices>),
  and DTS advises against testing background execution there at all — which would make P2b
  unprovable in CI regardless of this fix. The log evidence cuts the other way (that simulator's
  locationd did create a `CLBackgroundActivitySession`, did hold a RunningBoard assertion for a
  location client, and did deliver on a 10 s cadence throughout), and both failures are explained
  without it, so the claim is kept. If the next run has P2a green and P2b still reporting a
  suspension, the policy is genuinely absent on the simulator and the continuity claim must move
  out of CI to §6 item 0 — never into a widened window.

- 2026-09-03 — **P1 (power efficiency phase 1): one lifecycle rule for the location stream, and the
  R1 edge stated.** The pause/resume seam had been platform-branchy prose spread across
  `_onPaused`; it is now a single named rule, `shouldKeepLocationStreamWhilePaused({bg, isIOS}) =>
  bg && isIOS` (`location_provider.dart:35-38`), consulted from ONE place
  (`map_shell.dart:1319-1324`) and enforced by `check_android_location_power.sh` checks (7) and (8):
  (7) `suspendStream(` must precede `markForegroundActive(active: false)`, and (8) that call must sit
  inside the keep-rule conditional rather than a raw `Platform.isIOS` branch. The release is a
  direct, synchronous service call and never a provider rebuild — Flutter disables frames before the
  lifecycle observers run, so a release riding a `ref.watch`/`ref.invalidate` lands at RESUME, which
  is the bug this shape exists to prevent (`map_shell.dart:1314-1318`). `locationStreamProvider` is
  additionally fail-closed on a background LAUNCH: it reads `appForegroundProvider`, whose initial
  value is derived from `WidgetsBinding.instance.lifecycleState` rather than a literal, and returns a
  per-build placeholder that never completes instead of starting a session iOS would refuse.
  **The R1 edge, stated because it is a deliberate non-restart:** a background-sharing toggle that
  flips false → true while the app is already paused re-arms the publish scheduler, the motion
  trigger and the iOS receive timer (`map_shell.dart:1457-1468`), and it does NOT restart the
  location stream. The keep-alive is (re)established at the next FOREGROUND; until then the app
  publishes from the last-known fix for the roughly 30 s iOS grants a client-less background app.
  That is not a gap in the fix — a background-capable start issued from the background is refused by
  iOS outright (CI run 32661622879, the 2026-08-24 changelog entry at `:1248-1276`), so restarting
  there would fail loudly and buy
  nothing. The C4 edge (true → false while paused) is the mirror and is deterministic:
  `suspendStream()` + `clearCachedPosition()` + `disarm()` are called directly on the watcher, so
  consent withdrawal stops sharing at once instead of waiting for OS suspension.

- 2026-09-04 — **P3 (power efficiency phase 3): iOS gets a Haven-owned CoreLocation updates
  session, and the indicator becomes tier-dependent.** `HavenLocationStreamHandler.swift` replaces
  geolocator's position stream ON iOS ONLY (Android is untouched, and iOS one-shots stay on the
  plugin because `requestLocation()` does nothing while the same manager is updating). Its `init`
  pins the Apple 16.4 delivery shape once, for BOTH accuracy profiles and BOTH toggle states:
  `pausesLocationUpdatesAutomatically = false`, `distanceFilter = kCLDistanceFilterNone`,
  `activityType = .other`, and a `desiredAccuracy` that is never coarser than 100 m —
  `kCLLocationAccuracyBest` while foregrounded or moving, `kCLLocationAccuracyHundredMeters` while
  backgrounded and stationary, switched by a live property write and never by a restart. **The
  toggle-keyed `distanceFilter: -1` sentinel is retired with the plugin path**, so the "1 m filter
  on the opt-out arm" statement no longer applies to iOS at all (1 m survives only on Android's
  foreground arm). `onListen` is the only `startUpdatingLocation()` site and REFUSES a
  background-capable start while `applicationState == .background`, pushing
  `background_start_refused` through the event SINK (an `onListen` return value is reported to
  `FlutterError` and never reaches the stream); together with the cold-cache shortcut now reading
  the native `backgrounded` status instead of an in-process hint, a relaunched process is
  receive-only BY CONSTRUCTION on both paths — which is what
  `INV-L-IOS-WAKES-RECEIVE-ONLY` may now claim, and what closes the hole the failure analysis
  recorded under its downgraded-hypotheses list. The refusal ends that session only: since W4
  (2026-11-12) the location service keeps its own stream open and the next foreground
  `resumeStream()` starts a new session (before W4 the stream stayed closed until the process
  died). Indicator/session policy moved onto one predicate,
  `HavenBackgroundSessionHandler.alwaysConfirmed` (false until a `CLServiceSessionDiagnostic`
  positively confirms Always on iOS 18+, and always false on iOS 17): confirmed Always releases the
  `CLBackgroundActivitySession` and clears `showsBackgroundLocationIndicator`; When-In-Use, a
  provisional Always and iOS 17 Always keep both. `arm()` never withdraws an in-use claim while
  backgrounded, `disarm()` always does. **What was NOT proven:** §6 item 0 is now four rows (0a
  confirmed Always, 0a-provisional, 0b When-In-Use, 0c stuck indicator) and all four are DEFERRED —
  there is no iPhone. P3 merged on the re-based CI bundle (`docs/POWER_EFFICIENCY_PLAN.md` §5.3
  WP3-2). **V-P3-3 — whether the confirmed-Always shape, with no activity session and the indicator
  flag false, keeps a foreground-started session delivering for HOURS — is UNKNOWN, and the closest
  physical neighbour of that configuration FAILED in the field on 2026-08-20** (the entry above).
  The containment is that every path P3 touches runs only while background sharing is ON, and that
  the fail-safe posture keeps provisional and iOS-17 Always on the When-In-Use shape, so only
  *confirmed* Always enters the un-evidenced one. The revert, if 0a ever fails, is one line in
  `arm()`.
- 2026-09-18 — **iOS reclaimed the drive inside P3's settle window, and the wrapper said nothing
  (CI run 35397118356, `always-live-sync`).** The drive printed every proof through
  `BACKGROUND_SHARING_DISABLED` and then died 42 s later, mid-window, with the test and its
  `tearDownAll` reported as "did not complete". Its own `sim-unified.log` names the sequence and
  the commit under test does not appear in it (that commit changed `toString()` renderings and
  field names only, no background manager, no SLC/BGTask handler, no silence path): at
  `22:18:26.05` the disable dropped every CoreLocation claim — `stopUpdatingLocation`,
  `setAllowsBackgroundLocationUpdates:0`, the service session invalidated,
  `stopMonitoringSignificantLocationChanges`, `cancelAllTaskRequests` — leaving the app holding
  only the two `Flutter debug task` UIApplication background tasks the DEBUG engine begins on
  backgrounding (taskIDs 4 and 6, created at `22:13:27`, never ended). At `22:19:03.899` RunningBoard
  delivered the expiration warning and the invalidation in the same 0.6 ms; unlike every healthy
  run, no `Expiration notification complete`, no `Firing background task expiration handlers` and no
  `Ending task … Flutter debug task` followed, and the process never logged again. The host's
  VM-service connection closed 4.9 s after that, which is what `IntegrationTestTestDevice` turns
  into a closed suite channel and package:test into "did not complete". The Dart heartbeat due 20 s
  after the disable — present in all four comparison runs (35376588206, 35311161479,
  35280144455 x2) — never printed, so the app had already stopped executing before the warning
  arrived. **Not proven, and not provable from the artifact:** which process ended it. `Suspending
  task`/jetsam/watchdog lines belong to `runningboardd`, `SpringBoard` and the kernel, which the
  Runner-scoped export excludes by predicate and the device-wide export excluded by its blind 64 MiB
  TAIL cap — that export's window began at `22:21:56`, 2 min 52 s AFTER the death. Fixes: the
  workflow adds a third, predicate-scoped export (`sim-lifecycle.log`: every non-Runner process's
  lines that name the app, uncapped in practice), so the next occurrence is attributable; and
  `run-ios-bg-publish.sh` shortens the exposure it controls — `bgp_wait_until` measures WALL CLOCK
  instead of summing its own sleeps, and the DISARM budget is anchored on the drive's own disable
  append (`bgp_budget_after_lag`, one-sided so it can never wake the app early), which takes the
  measured 216.8-222.0 s wake-up back to ~210 s and restores the margin to the 238 s kind-445
  eviction bound past which P3's re-fetch collects silence and the wire half passes VACUOUSLY.
  **What no wrapper can fix:** from the disable the app has no execution claim — that is the
  guarantee under test — so the OS may take the process at any point in those 200 s. The DISARM
  wait's drive-exited branch now says so, with the app's process state beside it (calibrated at
  READY, so a read that never saw the app reports `unknown` rather than blaming iOS), instead of
  leaving an rc=79 to be read as an assertion failure.
- 2026-09-21 — **It was `runningboardd`, and P3 no longer needs the app to survive its own window
  (CI run 35622556197, job 106414462583, `when-in-use-live-sync`).** The 2026-09-18 entry above left
  one thing unproven — *which process ended it* — and added `sim-lifecycle.log` so the next
  occurrence would answer it. This is that occurrence, and it does. The drive printed every proof
  through `BACKGROUND_RECEIVE_OK`, disabled at `16:50:04.64`, and died 38 s later. In order:
  `16:50:04.44` the app releases every CoreLocation claim (`stopLocation_nl`, the SLC unsubscribe,
  `CLBackgroundActivitySession … dealloc`, `cancelAllTaskRequests`) — so **P3's native half
  demonstrably ran, from the app, before anything killed it**; `16:50:05.49` `runningboardd`
  invalidates the assertion `locationd` held on the app *because* the app stopped being a location
  client, and activates the delayed shared `FinishTask` assertion in its place; `16:50:34.74`
  "Assertions for process will expire soon"; `16:50:37.84` "Assertion did invalidate due to
  timeout"; `16:50:41.43` "Timed-out waiting for process … to invalidate assertion … Suspending
  task."; `16:50:41.82` "Terminating with context: `<RBSTerminateContext| code:0x2182BAD2 …
  maxTerminationResistance:Interactive>`"; `16:50:42.05` `launchd_sim` records
  `OS_REASON_RUNNINGBOARD`, "ran for 396864ms". **No jetsam of the app, no crash report, no
  `EXC_*`, no `0x8badf00d` watchdog** — and the assertion nobody ever ended is the DEBUG Flutter
  engine's own `Flutter debug task` (taskIDs 4 and 6, created at the backgrounding), which UIKit
  itself warns about in every run of this lane: *"was created over 30 seconds ago. In applications
  running in the background, this creates a risk of termination."* So the terminator is the ordinary
  RunningBoard expiry that follows an app losing its background claim, and the app lost it because
  the disable worked. **Not a product defect: the reclaim is the privacy-best outcome.** Whether the
  frozen process acknowledges the suspension inside RunningBoard's few seconds is an OS scheduling
  race, which is why the same leg was green in 35524002720 (the app stayed suspended for the whole
  207 s and finished P3 after the wake-up).
  Fix: P3's wire half moved to a witness the OS cannot reclaim. `tooling/e2e/ci/bgp-wire-probe.dart`
  (standalone Dart, `dart:io` only) asks the lane's own relay, on EVERY path once the window has
  elapsed, whether any kind-445 was created inside it; `run-ios-bg-publish.sh` holds the window open
  when the drive dies early (capped by the wake-up budget it replaces, so the lane costs no extra
  wall clock) and ends on one of four PROVEN verdicts — `holds`, `leak`, `relaunched`, `unproven` —
  with no default-to-green. Only `holds` excuses anything, and only the two markers a dead process
  could not print. The native half on that path is carried by the reclaim itself: an app still
  holding a location keep-alive is an app iOS keeps executing, which P2a/P2b measure for 400+ s
  every run, and a simulator has no jetsam. What it does **not** prove is that the release was
  *prompt* — the drive's own disarm poll owns that, and the other two legs run it. The count is an
  answer only because the drive disposes the synthetic peer before P3 (the host cannot tell two
  authors apart: ephemeral per-message keys, one shared `h` tag), and the probe carries a control
  question whose answer cannot be zero, so an unread relay is never reported as a silent window.
  Guard **check 19** of `scripts/ci/check_ios_background_publish.sh` pins all four premises (one
  window across three files, the peer disposed first, the probe's control and range, the excuse's
  single source and exact width), mutation-tested; the probe proves itself on the runner in the
  wrapper's preflight.
- 2026-11-26 — **owner-directed OD-R1/R2/R3/R4: sharing survives close, reboot and update.**
  *iOS (OD-R1, OD-R4):* `INV-L-IOS-WAKES-RECEIVE-ONLY` is reversed and replaced by
  `INV-L-IOS-RELAUNCH-RESUMES-ONLY-UNDER-ALWAYS-AND-CURRENT-CONSENT`. A process iOS relaunches for a
  location event (`launchedForLocation`) takes MapShell's pause at mount whatever lifecycle state it
  mounted under, and with sharing on and the v2 disclosure accepted starts the native session
  background-capable (`startBackgroundLaunchSession`) and bursts; the native owner refuses every
  background start except that one (`backgroundStartPermitted`: the launch, Always,
  `resumeConsented()`), the wake handlers stay receive-only, and the plugin one-shot stays
  unreachable. The relaunch region shrinks to 200 m for a user `resumeConsented()` holds for
  (500 m otherwise, so a receive-only relaunch gains no relay contact) and both wake kinds share a five-minute
  catch-up floor per process. While-Using users get copy that states the limit and points to
  Always; no `CLLocationUpdate.liveUpdates`. *Android (OD-R2):* the plugin `RebootReceiver` and
  `autoRunOnBoot` are removed; `BootResumeReceiver` (BOOT_COMPLETED + MY_PACKAGE_REPLACED) applies
  `decideResume`, starting the service or posting one resume notice; every system start of the
  service passes `SystemStartGate` first; "Allow all the time" is requested after the disclosure on
  Android 11+; a UI launch no longer stops a running service (the per-build stop removed, the
  start/stop serialized). New lane `e2e-android-resume.yml` (deleted; since 2026-12-29 the `resume` and `resume-stop` rows of
  `tooling/e2e/lanes.json`); the Android JVM unit tests run in
  `build-check.yml`. *Consent (OD-R3):* the background disclosure is versioned
  (`kBackgroundDisclosureVersion` = 2, `INV-L-RESUME-NEEDS-CURRENT-DISCLOSURE`); a user with an older
  acceptance sees the updated text once, at a foreground, and "Not now" keeps sharing while Haven
  runs but never resumes it by itself. §5 runbook steps 7–8 and §6 items 0b, 2 and 2b rewritten;
  items 2c–2l and the Android rows A1–A5 added, all DEFERRED for want of hardware.
- 2026-11-28 — **Xcode 27 toolchain, iOS 15.0 floor, UIScene (owner decisions D1–D4).** An app
  built with the iOS 27 SDK must adopt UIScene to launch, so Haven does: `SceneDelegate`
  (`FlutterSceneDelegate`) shows the one `FlutterViewController` that `AppDelegate` keeps for the
  process's life on the one `FlutterEngine` it runs from `didFinishLaunching` (a controller freed with
  a disconnected scene would send Dart `detached` and stop live sync in a process still sharing); the
  main storyboard is gone and `Info.plist` carries `UIApplicationSceneManifest` (one scene). The UI
  hooks moved to the scene: the foreground re-arm and the A3 background re-arm are
  `AppDelegate.sceneWillEnterForeground()` / `sceneDidEnterBackground()`, called from
  `SceneDelegate`, and the app-switcher blur is installed at scene connect and on
  `SceneDelegate.sceneWillResignActive`, removed on `sceneDidBecomeActive`. UIKit passes a scene-based app no launch options, so `launchOptions[.location]`
  is no longer read: under D4 (owner-chosen, consequences accepted) a process no scene has brought to
  the front becomes a location launch at the first location event delivered to `HavenSLCHandler`
  (`onLocationEvent` → `AppDelegate.noteLocationLaunch()`, once per process, cleared by
  `sceneWillEnterForeground`) and tells Dart with the fieldless `locationLaunch` call on
  `haven.app/ios_location_stream`, which `ForegroundStartUpGate` answers by reading the launch again
  until a lifecycle change reaches the shell. That event includes the fix iOS delivers whenever
  significant-change monitoring restarts, so a background-refresh launch can now resume sharing
  without movement; the iPhone background disclosure says so and is version 3 (Android stays at 2, its
  behaviour unchanged), so iPhone users re-accept once. `BGTaskScheduler.register` now delivers on the
  main queue. §6 items 0a-provisional, 0b, 1, 2, 2b, 2c, 2d and 2g amended; UIScene rows 2m–2r added,
  DEFERRED for want of hardware.
- 2026-12-11 — **Two more official iOS launch sources, and their diagnostics.** A `BGProcessingTask`
  (`app.haven.resume`, `UIBackgroundModes` `processing`) is registered on the same main-queue handler
  as the refresh task and submitted beside it by `scheduleNextCatchup()`, behind the same enable
  predicate, needing a network and not external power, 15 minutes out; iOS runs it only while the
  device is idle, and an Apple DTS engineer says it can still run after a force-quit (thread 793189,
  undocumented). It adds no resume path: like a refresh launch, it becomes a location launch through
  the significant-change fix `didFinishLaunching`'s restart delivers (D4). `HavenSLCHandler` also
  monitors visits, started with SLC only while `resumeConsented()` holds (stopped otherwise, Rule 10,
  as the 500 m circle) and stopped by `stopMonitoring()`; `locationManager(_:didVisit:)` takes the
  region-exit path (the launch hook, the region re-centred, the shared catch-up floor, the receive-only
  `runCatchup`) and never reads the visit. The session channel answers `devicePolicy` (Background App
  Refresh, Low Power Mode) and `backgroundStarts` (whole seconds since the last location launch,
  refresh task and processing task, kept only under the current consent, forgotten at opt-out) for the
  Diagnostic report. Guards: `check_ios_background_publish.sh` 9b/13/13b (three delivery callbacks),
  9f, 9g; `check_m7_native_wake_guards.sh` check 5 (both identifiers, both modes). §6 items 1, 2c and
  2h amended; items 2t and 2u added, DEFERRED for want of hardware.
- 2026-12-11 — **Android resume watchdog.** `ResumeWatchdog` (`ResumeWatchdog.kt`), WorkManager
  periodic work at the 15-minute minimum with no constraint, unique and kept (`KEEP`; `UPDATE` since
  2026-12-24, entry below), is armed at
  every start of the sharing task and runs the boot path's own rule (`BootResume.watch`): it restarts
  the service after a stop Android gives Haven no callback for (Task Manager's Stop, a kill Android
  does not follow with a restart), and cancels itself once sharing is off or the plugin status reads
  `API_STOP` (a stop Haven made, the gate's refusal of a system start included); the opt-out's
  `Workmanager().cancelAll()` cancels it too. From the background
  Android 12+ lets it start the service only with the battery-optimization exemption; without it the
  run posts the resume notice, once per stop (a latch in Haven's own `haven_resume_state`
  preferences, set only once a notice was posted, cleared at every task start). A force stop removes
  its job by design, so a force-stopped Haven stays stopped until the user opens it. A permitted
  sticky restart now repaints the service notification's text natively (`repaintSharing`).
  Guards: `check_m7_native_wake_guards.sh` 14l (both new files) and 14p; lane legs W and W2.
- 2026-12-11 — **User choice is final (owner-directed; supersedes the two entries above where they
  differ).** Android: the resume watchdog no longer restarts sharing, or posts a notice, after the
  user's Task Manager Stop. Every task start records its pid and instant (`ResumeState.recordTaskStart`);
  `REASON_USER_REQUESTED` in Android's newest exit record for that pid, at or after that instant, is
  the user's stop (on Android 11–13, where an update's kill is recorded the same way, only for a
  process started since the installed version's `lastUpdateTime`), latched by the first run that
  reads it because Android writes exit records to disk up to 30 minutes late; then no boot, update or
  watchdog run starts sharing or notifies, and the watchdog cancels itself, until the user opens
  Haven. Residuals: a reboot after a Stop and before any run read its record — or, on Android 11–13,
  an update in that window — can resume sharing; an OEM swipe-kill Android reports as
  `REASON_USER_REQUESTED` is honoured as a stop (AOSP never kills a process with a foreground service
  on a swipe). iOS: the `BGProcessingTask` is requested only while `resumeConsented()` holds and
  cancelled at the next arm otherwise, and a processing launch without the consent completes at once
  (`HavenBGTaskHandler.requestedIdentifiers`, RunnerTests
  `testTheProcessingTaskIsRequestedOnlyUnderTheResumeConsent`, guard `check_ios_background_publish.sh`
  9f). Lane legs W and W2 rewritten; guard 14p extended.
- 2026-12-12 — **The user's Stop holds at all times (owner-directed; supersedes the two 2026-12-11
  Android entries above where they differ).** One verdict, `stopVerdict` (`ResumeRule.kt`), read
  through `UserStop` by every boot, update, watchdog and catch-up run, answers NONE, STOPPED or
  UNKNOWN ("cannot tell"); where Haven cannot tell, it starts nothing. Every task start records its
  pid, instant, `Settings.Global.BOOT_COUNT` and the keys of the package's existing exit records
  (`known_exits`, from `getHistoricalProcessExitReasons(package, 0, 0)`), so "a new record" no
  longer compares clocks. A task from an earlier boot is NONE only with a proof that it outlived
  its boot — `alive_at_shutdown`, written by `ShutdownProof` (a not-exported `ACTION_SHUTDOWN`
  receiver registered at every task start, for its own task only), or `ended_by_system_boot` (a
  non-user exit of the task's own pid read in that boot) — else STOPPED with a persisted Stop record
  and UNKNOWN without, on every SDK: while both boot counts are readable, this closes the 2026-12-11
  residual of a reboot after a Stop whose record was not yet written. Both proofs are used up by every bring-up of the service
  (`onEngineCreate`, `BootResume.start` after `startForegroundService`, the task start's record). On
  Android 11–13, which record an update's kill as the user's Stop, a task older than the installed
  version is UNKNOWN — always with a new Stop record, and without one unless a new record shows its
  own process ended for another reason — so an update there starts nothing unless the task had
  already ended so (closing the other 2026-12-11
  residual); a read that throws is
  UNKNOWN, not latched. A latched verdict also cancels `haven.background_catchup` and
  `haven.resume_watchdog`; the catch-up is declined natively by `CatchupStopGate`, WorkManager's
  worker factory (the default initializer removed; documented throw from `createWorker`), before
  any engine starts, whenever the verdict is not NONE; the Dart task's `onStart` re-registers it
  once the start gate lets a start run (`armBackgroundCatchup`, never `initialize`). The resume
  notice is owed once for each cause (`notice_causes`, replacing `notice_posted`, which is no
  longer read): consent, location, background, a refused start (owed again after each task start),
  and UNKNOWN, which only a boot or update run posts. The
  settings intro has an Android 11–13 variant, chosen by the native `resumesAfterUpdate` status
  flag, and the all-time step was reworded without a disclosure-version bump. Residuals: an abrupt
  power loss, a crash or a reboot that skips the framework's shutdown leaves no proof (nothing
  resumes; the notice once); another app's `killBackgroundProcesses` of a cached Haven process reads
  as a Stop; a start an older version recorded, or whose exit records could not be read then, falls
  back to "a record at or after the start" and, from an older version, to the same-boot rules (once,
  at the upgrade); an unreadable `BOOT_COUNT` falls back to the same-boot rules; on a device whose
  exit-record read always fails the watchdog never restarts sharing after a kill and an update never
  resumes it. iOS unchanged. Guards `check_m7_native_wake_guards.sh` 14p extended, 14q–14t added,
  `check_ucrop_runtime_deps.sh` (WorkManager's initializer stays out of the APK); JVM
  `UserStopTest.kt` and `BootResumeTest.kt`; the lane split into two jobs, legs U1 R U2 B1 B2 U3 WU F
  and K S N W W2 C; `INV-L-ANDROID-USER-STOP-HOLDS`.
- 2026-12-24 — **The watchdog and the catch-up are armed with `UPDATE`.** WorkManager schedules a
  periodic work's next period in two transactions: `Schedulers.schedule` commits the work as
  schedule-requested, then `SystemJobScheduler.schedule` writes its `SystemIdInfo` and registers the
  JobScheduler job. CI run 51654857302 caught an update's force stop landing between them, 4 ms into
  the watchdog's post-run reschedule: the work stayed enqueued and marked scheduled with no
  `SystemIdInfo` and no job, which WorkManager's start-up repair never sees (`reconcileJobs` reads
  only works that have a `SystemIdInfo`, and `ForceStopRunnable` schedules only works not yet marked
  scheduled, short of a detected force stop), and `KEEP` made every later arm a no-op, so the
  watchdog stayed dead across task starts and reboots. `ResumeWatchdog.arm` and
  `_registerCatchupTask` now pass `UPDATE` (the plugin maps Dart's `update` to it): an existing
  work keeps its state, run count, last enqueue time and period count, so its next run, and unless
  it is running in the app's process its job is cancelled and registered again under the next
  generation. A cancelled work is enqueued afresh exactly as under `KEEP`, and no new call site
  arms either job, so the user's Stop holds as before. Proof: `ResumeWatchdogArmTest.kt` (Robolectric,
  the app's own WorkManager: the orphan is registered again at the next arm, red under `KEEP`; a
  healthy schedule's next run does not move, red under `REPLACE`), guard 14p (`UPDATE` required,
  any other policy refused), `background_catchup_rearm_test.dart`. Residuals: the repair is the next
  arm, so an orphan left by a kill of the whole process inside a run's own post-run reschedule
  stays until the next task start (a boot or update resume, or the user opening Haven), and the
  sharing service is not watched until then if Android does not restart it; the test emulates
  Android 13, as Robolectric has no shadow of the JobScheduler namespace WorkManager uses from
  Android 14; there the cancel, the pending-job read and the schedule go through that namespace by
  the same code path (read in the source, not run).
- 2026-12-25 — **An Android 14+ update is no longer read as the user's Stop (owner-directed; corrects
  the 2026-12-12 entry, which assumed Android 14+ records an update's kill apart).** An update kills
  Haven by whichever of two system paths reaches the process first: the installer's freeze kill,
  `REASON_PACKAGE_UPDATED`, or the force stop AOSP's `ActivityManagerService` makes on the
  system-only `PACKAGE_REMOVED` broadcast with `EXTRA_REPLACING`, `REASON_USER_REQUESTED` (CI run
  51706723370, leg U1: the second order latched `user_stopped` and posted nothing). From Android 14 a
  record whose `getDescription()` is exactly `[FORCE STOP] stop <package> due to pkg removed`
  (`isUpdateKill`, compared in memory in `UserStop.exits`, never kept or logged) is not a Stop; no
  Stop a user makes writes that text, and a Stop record beside it still counts. Owner decision
  (option b): an Archive on Android 15+ sends the same broadcast and keeps the record, Haven's data
  and its jobs, so such a record is the update's only when it is no older than the installed
  version's `lastUpdateTime` (an update's is written after its own install, an Archive's before the
  restore's) or an earlier read took it so (`update_kills` in `haven_resume_state`, keys of records
  still new, dropped at every task start); any other is UNKNOWN, ahead of a boot's proof. Android
  11–13 unchanged. Residuals: a device that words the update's force stop otherwise reads such an
  update as a Stop (the safe direction); the getter's `[FORCE STOP] ` prefix is verified from AOSP
  source only, and the lane cannot choose which kill runs first (a root-sent replacing broadcast
  before the install would write its record before `lastUpdateTime`, which this rule reads as an
  Archive's); an update's kill first read only after a later update reads UNKNOWN; an Archive whose
  delete freeze kills Haven first is recorded `REASON_OTHER` (pre-existing: its restore can resume
  sharing). JVM `UserStopTest.kt` and `BootResumeTest.kt`; guard 14r extended;
  `INV-L-ANDROID-USER-STOP-HOLDS`.
