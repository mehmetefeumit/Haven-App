# CI restructure plan

Status: **phases 0 to 6 built (§8.1–§8.17); two background-publish legs in one job (B.1(vi)) and E2 (B.7) are not.** Drafted 2026-12-17 from a full
read of the CI tree and from GitHub Actions run history, then reviewed by
three independent validators whose findings are folded in (§11). The
owner's decisions, all answered, are in §7.

The requirement this plan answers: make the CI simpler, more reliable, faster
and easier to extend, **without losing any test coverage**.

Two words are used precisely throughout:

- **Measured** — read from the Actions API on 2026-12-17: the last 70 completed
  `ci.yml` runs (91 attempts, 6,276 job rows, 2026-12-09 → 12-17), the step
  timings of green main run 49990216024, the logs of the 86 failed jobs in that
  window, the changed files of the last 70 pull requests, and the 41 cancelled
  runs that had executed jobs.
- **Estimate** — arithmetic on those measurements. No estimate below has been
  observed on a real run. Every one is marked.

Appendices A, B and C carry the detailed design per layer; this front part is
the overview and the decisions. Where an appendix and §4–§8 differ, §4–§8 win
(§4.6 lists the reconciliations).

---

## 1. What the CI tests today

Nothing in this list is removed by the plan.

**Static invariants (Repo Guards).** 93 `scripts/ci/check_*.sh` scripts, run as
168 steps: 83 enforcing runs and 85 self-tests (each guard's own mutation
fixtures). They hold the Security Rules and the Non-Negotiables at source
level: no committed secrets; log anonymity (Rule 15) across four languages; no
key logging; `Debug`/`Display` redaction coverage; the one verifying relay
client (Rule 16); publish-before-apply (Rule 13); single MLS session (Rule 14);
no exporter-label override (Rule 11); MDK supply chain and lockfile universe;
SQLCipher first-use gate and logger omission; no Google services; Android
no-backup, FLAG_SECURE, foreground-service declarations; iOS background
publish wiring and privacy blur; location-access and power invariants; the
privacy manifest ratchet; release wiring (launch-gated, version stamp, upgrade
fixtures); coverage-floor lint; and the CI's own shape (timeouts, budgets,
log-scan wiring, verdict wiring). A second job runs 50 self-tests of the E2E
harness scripts against stubbed devices.

**Rust.** `fmt` + `clippy --all-targets -D warnings` + `cargo metadata
--locked` for six Cargo roots; haven-core doctests; a release `--lib` build
(catches `debug_assertions`-only code); haven-core's whole suite **twice on
purpose** (floating stable, uninstrumented; pinned toolchain, instrumented,
80 % aggregate + per-path floors); rust_builder's tests and its own coverage
floors; the mixed-version exchange with the previous release's peer; the
hermetic relay, wire proxy, Blossom mimic, log scanner (with an inline mutation
check) and soak rig crates, each with tests and self-tests; soak-graph
assertions (test-utils and the local relay absent from shipped graphs, adapter
features, reconnect constants).

**Flutter.** `flutter analyze`; the full unit/widget suite with 50 % aggregate
+ per-path floors; the flag-off (poll rollback) unit re-run; gen-l10n drift and
cross-locale ARB parity.

**Every test transcript** is scanned for Rule 6/15 leaks (`scan-logs.sh
--rules-only`) and held to the declared-skips list.

**Cross-compiles and builds.** `cargo check` for macOS, iOS, Windows, Android;
debug APKs for arm64/arm/x64 (+ Android JVM unit tests on arm64, the SQLCipher
logger probe on every ABI); iOS device build held to the SDK floor, with the
same probe.

**Dependency state.** `cargo audit` over six lockfiles, live-ignore check, pub
advisories, vendored packages at latest upstream.

**Device lanes (the real app on an emulator or simulator, hermetic relays).**

| Lane | Proves (uniquely) |
|---|---|
| Core flow Android, poll + live-sync | three-user flow through the production UI; invitee join/decline/remove; the **wire-privacy oracles** (allow-listed kinds/tags/filters, ephemeral authors, no MLS group id on the wire, four-plane separation, canaries); NIP-42-gated inbox; app-UID egress verdict |
| Core flow iOS, poll + live-sync (+ bg-mirror) | the same flow and wire oracles on real iOS traffic; NSUserDefaults mirror + teardown channels |
| Integration (Android, 9 targets) | FFI-level targets, forced Rule-14 contention, Welcome redelivery, online onboarding read per relay plane |
| Relay management (5 targets) | custom relay set honoured on the wire; two-plane no-leak; mixed NIP-77 routing; every Relays-page state |
| Background catch-up | WorkManager cold-process delivery; survives guest reboot; no-op gates |
| Android resume, 2 jobs (14 legs) | sharing resumes after update/restart with no UI; the user's Stop holds against restart, watchdog and catch-up; notices once per cause |
| FGS publish | foreground service publishes while UI hidden, same process; cadence; power/lock ceilings |
| Real GPS Android / iOS | coordinates a **peer decrypts** equal the injected fix |
| Clock skew | ±6 h device clock: classified, surfaced, sharing survives |
| KeyPackage rotation | a rotated package still works for an inviter, 70-day aged |
| Location provider toggle | OS location switched off: publishing stops, user told, recovery |
| Permission revocation | app-op deny and `pm revoke` mid-session |
| Network reconnect | airplane mode + re-dial + backlog decrypted after |
| iOS auth tier | When-In-Use vs Always observed and honest per-tier copy |
| iOS background publish, 3 legs | real OS backgrounding; tier posture; publishes continue; receive (P2c live / P2d poll); toggle-off silence with a host wire probe |
| Public profile Android, Android UI, iOS | kind-0 + Blossom: redirect, fallback, clock skew, delete; real Photo Picker + uCrop. **Release gate** |
| Launch gate Android (API 34 AOSP, API 35) | the **release** APKs: cold launch, relaunch, upgrades, photo pick, loadability, no Google services |
| Launch gate iOS | production `main()` in Release native config: fresh, relaunch, two upgrade sources, the app's XCTest bundle. **Release gate** |
| Soak (pr profile) | four durability scenarios over real engines under injected faults |

Every lane also passes its logs through the runtime log-privacy scanner before
anything is echoed or uploaded.

**Scheduled / release.** Nightly E2E subset, soak nightly (4 slots) and weekly,
weekly audit; `release-build.yml` gates a tag on the main run's verdict and
publishes only the bytes the launch gates launched.

## 2. How it is structured today

- **44 workflow files, 19,510 lines.** `ci.yml` calls 33 jobs through 24
  reusable workflows; one run starts **55 jobs** (43 Linux, 1 Windows, 11
  macOS).
- **One workflow file per lane** (13 Android, 6 iOS), each ~400 lines, about
  85 % identical to its siblings. A lane is really six parameters: targets,
  defines, runner script, extra infra, deadline, diagnostic commands.
- **`repo-guards.yml` is 3,199 lines**, 70 % comments; each guard's rationale is
  written three times; 221 copies of one `if:` line implement "every guard
  runs even if an earlier one failed".
- **Every lane builds the app itself.** 30 Android debug APK builds in 16 jobs
  (each a cold Rust cross-compile; the resume APK is built twice) and 11 cold
  iOS native builds per run.
- **Supporting code:** 76,086 lines in `scripts/ci/`, 67,442 in
  `tooling/e2e/ci/`. Many scripts are more self-test than logic.
- **Meta-guards police the copy-paste.** About a dozen guards (≈ 15,000 lines)
  parse workflow text to hold the 20 lane files to the same wiring: timeout
  ordering, wait budgets, log-scan wiring, oracle reachability, SDK
  provisioning, offline Gradle, verdict `needs:`. Several pin lists by
  equality.
- **Adding one lane touches 12–18 files** and 6–9 pinned lists. Adding one
  guard touches the script plus two or three YAML edits; two existing
  self-tests are wired nowhere and never run.
- **Exit codes disagree.** "Infrastructure" is rc 75 in six runners, rc 3 in
  the launch gates, and plain text elsewhere; rc 3 also means "unusable
  instrument". Nothing acts on rc 75.

## 3. What is wrong, measured

**3.1 A run takes most of a day.** Attempt 1, first job queued → last job
done (the 65 runs whose first attempt is in the data): median **9.7 h**, p90
19.0 h. The work itself is 18.7 runner-hours (median). The rest is queueing:

- GitHub allows **5 concurrent macOS jobs** on Free, Pro and Team alike (20,
  40 and 60 jobs in total). Merge queues are organisation-only, so this
  user-owned repository cannot use one.
- One run needs 11 macOS jobs, **486 macOS-minutes** (sum of medians). Five
  runners give 7,200 minutes a day: room for 14.8 clean runs and nothing else.
  Measured again over 13 runs of 2026-12-24/25: still 11 jobs, **447** minutes
  (sum of medians), room for 16.1. Batching's saving is the same minutes off
  the smaller number.
- On 2026-12-13 → 12-16 completed runs occupied 61–86 % of that capacity, and
  68–93 % once the runs later cancelled are added (93 % on two days).
- macOS jobs waited a median of **43–319 min** for a runner, by job (p90
  6.2–12.8 h). Linux jobs waited 0–32 min.
- macOS minutes in the window: 31,294 in completed runs (447 per run), of
  which 1,134 (3.6 %) were re-run executions, and about 4,500 more in runs
  that were cancelled when a newer push superseded them.

Two readings follow. The pool is close to full from first attempts alone, so
the minutes one clean run needs, and how many runs are started, set the queue.
And a re-run is cheap in minutes but expensive in time: each re-run job joins
the same queue again.

**3.2 Half of all attempts are red, and it is rarely the change.** 47 of 91
attempts had a failed job; 26 of 70 runs needed a second attempt. From the
logs of all 86 failed jobs (80 real executions):

| Cause | Incidents | Failed jobs | Examples |
|---|---|---|---|
| Network | 9 | 28 | Docker Hub refused the strfry pull → **16 lanes red at once**; `flutter-action@v2` unresolvable (7); 2 GB Gradle-set download hit its 7-min cap (2); Plugin Portal; Ubuntu archive |
| External state | 12 | 13 | a new upstream release of a vendored package; three new RustSec advisories — every open PR red, re-run never helps |
| Device infrastructure | 11 | 11 | Android `system_server` death; Play-services reap; XCUITest "no process ID"; simctl crash |
| Harness / test race | 8 | 8 | a marker or job state read once; each fixed one by one |
| Product, caused by the PR | 6 | 8 | five Dependabot bumps needing code changes; a coverage ratchet |
| Runner infrastructure | 5 | 5 | runner lost; broken image filesystem; linker crash |
| Product, latent on main | 3 | 3 | two real intermittent bugs |
| Unknown | 3 | 4 | resume "did not publish within 300 s" |

Only **6 of 47 red attempts (13 %)** contained a failure caused by the pull
request's own change.

**3.3 Where the time goes inside a job.** Android lanes spend 8–17 min building
and 2–12 min testing (160 min of builds per run). iOS lanes spend 10–18 min
pre-building, 3–7 min booting, 11–29 min testing.

**3.4 Who is using the pipeline.** Of the last 70 pull requests, 37 touched
product code, 8 only dependency manifests, 3 only Android native files, and
**22 changed only the CI itself** — workflows, CI scripts, the E2E harness or
tests. None was documentation-only. (The split depends on how a file is
classed; an independent recount with other definitions gave 24 for the last
group.) A third of the pipeline's load is the pipeline being repaired.

## 4. The new structure

### 4.1 Principles

1. **One source of truth per layer.** Guards are discovered from the tree;
   lanes are rows in one manifest. What must not be removable by a single edit
   (the lane ids, the release-gate job names, the floor counts) stays pinned in
   a second place, on purpose.
2. **Workflow YAML holds no logic.** Scripts do the work, so a developer runs
   locally exactly what CI runs.
3. **Build once, test many** — where the platform allows it (Android).
4. **A lane's network needs are met once per run**, not once per lane.
5. **A lane goes red exactly as it does today**: its drive step fails on the
   runner's exit code and its oracle/scan step fails on its own. No verdict
   is routed through a step that is allowed to fail.
6. **No new retry.** A red is re-run by a person, as today; the plan makes the
   re-run cheap and the red labelled.
7. **A pull request's verdict is about the pull request.**
8. **No test, oracle or assertion is rewritten** while the structure moves.
   Scenario scripts stay intact; only what surrounds them is unified.

### 4.2 Layout of one run

```
fast tier      guards (static)   guards (harness)   flutter: analyze + l10n
               rust core group: fmt+clippy+doctests+release build,
                                rust_builder, e2e tooling, logscan tooling
               gradle-deps       plan
unit tier      haven-core suite (stable)   coverage ×3   soak tooling → soak (pr)
               cross-compile Windows/Android   dependency audit ×3
build tier     android-build ×2 shards  (29 debug APKs)
               debug builds arm64, arm   launch-gate candidate (release APKs)
device tier    e2e-android: 16 lanes (one matrix; the 2 profile lanes gate a release by name)
               launch gate Android ×2
               e2e-ios batches: ios-core, ios-location, ios-profile, bg-publish ×3
               launch gate iOS      ios-build (device build + Apple cross-check)
verdict        every ci.yml job green, and the lane ids equal the pinned list
```

- Device lanes wait for the rust core group, as today: its tooling jobs test
  the log scanner and the wire proxy before any lane trusts them.
- The iOS tier additionally waits for guards static and analyze, so a change
  that does not lint never spends macOS time. It starts after about 12 min
  (estimate) instead of the 20.7 min it waits today.
- `android-build` needs only `plan` and `gradle-deps`: it is itself the
  Android compile check.

### 4.3 Guards: a registry and one runner (Appendix C.1)

- Scripts stay where they are. Every `scripts/ci/check_*.sh` is an enforcing
  guard; every script that handles `--self-test` is a self-test. A small
  `guards.manifest` lists only the exceptions.
- `scripts/ci/run_guards.sh` runs every row, one log per row, prints a
  PASS/FAIL table, annotates each failure, and exits non-zero if any row
  failed. "All violations in one run" becomes one loop, proved by the runner's
  own mutation self-test, instead of 221 copied lines policed by a guard.
- `repo-guards.yml` keeps its file name and both job names (the release gate
  pins them) and shrinks from 3,199 to about 60 lines. The same runner is the
  pre-commit hook (`--fast`) and the local entry point.
- An unregistered script or self-test is an error, so the three self-tests CI
  never runs today start running. A guard that disappears needs a `retired`
  line: the runner compares its row set with the base commit's.
- The privacy-manifest ratchet's wrapper fails closed when a pull request or
  push gives it no baseline. Today's step silently runs without the ratchet in
  that case; carried over unchanged into a runner that did not forward the
  baseline, it would have switched the ratchet off for good and stayed green.

### 4.4 Android lanes: one manifest, one workflow, built once (Appendix A)

- `tooling/e2e/lanes.json`: one row per lane — targets, `env` (one object
  feeding both the build's defines and the runner, typed twice and matched by
  hand today), device image and memory, infra, drive invocations, deadline,
  oracles, diagnostics. Step and job timeouts are **derived** from the row.
- `e2e-android.yml` becomes the one manifest-driven lane workflow. One lane =
  one job = one fresh emulator, as today: device faults happen mid-run, and a
  fresh device per lane is a reliability feature.
- `android-build.yml` (two shards) builds all 29 APKs. Runners already take a
  prebuilt APK path and drive with `--use-application-binary`, so no runner
  changes. A lane job no longer needs Rust, the NDK, the 2 GB Gradle set, or
  its own registry pull.
- The log scanner and host tools are built by the jobs that test them and
  handed to the lanes with a digest that travels outside the artifact.
- `tooling/e2e/ci/lane.sh` is the single entry point (`plan`, `prepare`,
  `drive`, `finish`, `judge`). It wraps the existing `run-*.sh` unchanged. The
  115-line inline oracle block and the ~70-line diagnostics block copied into
  ten workflows move into it — so they run locally too — behind **one dispatch
  table**, with a self-test row per oracle and exit code.
- What a lane uploads is staged by one function, after the scan, and is
  closed-world: only scanned files, nothing else.

### 4.5 iOS lanes: batches on a warm build (Appendix B)

- iOS drives with `flutter test`, which rebuilds with its own target and
  defines, so a built app cannot be handed across jobs the way an APK can.
  What can be shared is a **warm build inside one job**: a later lane pays an
  incremental rebuild (3–9 min observed) instead of a cold one (10–18 min).
- `e2e-ios.yml` becomes the one batch workflow (three lane slots, the existing
  single-signature retry kept per lane, tools built in-job as today). Batches
  are static callers: `ios-core` (core poll → bg-mirror → core live-sync),
  `ios-location` (auth tier → real GPS), `ios-profile` alone (release gate,
  semantics unchanged), the three background-publish legs each alone at first.
- Between lanes the simulator is reset and the reset is verified (app removed,
  privacy grants, location, keychain); each lane's logs are scanned against
  its own needles before the next lane starts.
- `ios-build` merges the iOS device build and the Apple cross-check (built,
  §8.15).
- The bg-mirror target runs once instead of twice: both runs compile the same
  defines and assert the same things (confirmed by two reviewers).
- **This layer cannot be made much smaller by structure alone** (§6).

### 4.6 Reconciliations between the appendices

- File names: the manifest-driven workflows keep today's names
  **`e2e-android.yml`** and **`e2e-ios.yml`** once migration ends (temporary
  names while old and new coexisted, Appendix C.6). Both have them (§8.11,
  §8.17), and the privacy manifest's `#workflow=` citations name them.
- The scanner binary is shared by artifact only with the Android device lanes;
  unit-tier jobs, iOS batches and the launch gates keep building it in-job.
- Gating: `android-build` needs `plan` + `gradle-deps`; device lanes need the
  rust core group; the iOS tier also needs guards static and analyze, and does
  not need `gradle-deps`.

## 5. How coverage is kept exactly

1. **A coverage ledger** (`scripts/ci/migration/ledger.tsv`, Appendix C.7):
   one row per existing step, guard × {enforce, self-test}, harness self-test,
   integration target, drive marker, oracle invocation **with its arguments**,
   define set, assertion switch and release-gate job, each with its new home.
   It also records what a list of steps cannot see: per-step environment,
   conditions, step order, device shape, timeouts, toolchains, and how many
   jobs a check runs in. A script enumerates all of this from the tree and
   fails if an item has no row or a row's new home does not resolve.
2. **Existence is not strength**, so parity has three parts before anything
   old is deleted: five consecutive green main runs side by side; the argv of
   every oracle and scan call diffed between old and new; and a **red drill**
   per lane class — a broken marker, a planted needle, a forbidden kind on the
   wire, a removed capture, a missing oracle binary — showing both paths red.
3. **Meta-guards keep their invariant.** Every guard that parses workflow
   shape — 20 of them, including six the first draft missed — is listed with
   its invariant and its new home (Appendices A.5, B.6, C.1). None is dropped;
   each re-pointed guard gains a fixture for the new shape in the commit that
   moves its first lane.
4. **Pinned literals stay pinned.** The lane ids, the release-gate job names
   and the minimum-capturing-jobs floor remain literal lists compared by
   equality, so removing a lane or a gate still takes two edits.
5. **Nothing is skipped, quarantined or loosened**, and no assertion changes.

Two executions are removed, both recorded in the ledger and both checked by
the validators: the duplicate bg-mirror run (§4.5), and haven-core's
`cargo test --no-run`, whose test targets the suite job compiles and links on
the same toolchain — with the examples built in a step of their own in the
suite job (§8.3), because that command was also the only place three example
programs were linked.

## 6. What it gains — and what it does not

| | Today (measured) | After (estimate) |
|---|---|---|
| Workflow files / lines | 44 / 19,510 | 28 / roughly a third |
| `repo-guards.yml` | 3,199 lines, 221 copied conditions | ~60 lines |
| Guards wall-clock | 13.6 + 16.0 min | ~5–6 + 16 min; harness ~6–7 once its rows are shown parallel-safe |
| Add a guard | script + 2–3 YAML edits | the script |
| Add an Android lane | 12–18 files, 6–9 pinned lists | manifest row + runner + Dart target + one line in the pinned id list (+ up to 4 conditional) |
| Android cold app builds per run | 16 jobs, 30 builds | 2 jobs, 29 builds |
| Android device-lane runner-minutes | ≈ 346 | ≈ 215–225 (−35 to −38 %) |
| Re-running one red Android lane | 16–30 min | 6–17 min (if a re-run can read attempt 1's artifacts — canary) |
| Registry pulls / 2 GB downloads per run | 16 / ~20 | 1 / ~6 |
| macOS jobs / minutes per run | 11 / 486 | 8 / ≈ 436–450 (phase 1); 7 / ≈ 412–431 (phase 2) |
| Local run of a lane | not possible (stale script) | `lane.sh all <id>` |

**Reliability, estimated from the 80 measured failed executions.**

- Phase 0 addresses the causes of 26 of them. 23 of those 26 are two
  incidents (the registry pull, the unresolvable action tag) whose fixes are
  likely but not proven; the other three are certain.
- Decision D1 addresses a further 13.
- Fourteen fewer cold Android builds and two or three fewer simulator boots
  remove exposure.
- New exposure, counted honestly: about 30 more artifact uploads and 16
  downloads per run; one of the 80 failures was an artifact-service error.
- **Not fixed by structure:** harness races (8), the unexplained resume reds
  (3–4), device faults (11). Those stay red and are re-run by a person; the
  re-run is cheaper on Android and not cheaper on iOS.

**Speed — the honest position.**

- Android idle-pool wall-clock is unchanged (≈ 48–51 → ≈ 50–52 min, estimate).
  The gain there is compute, failure exposure and cheap re-runs.
- iOS batching saves 7–15 % of macOS minutes — about 1.1–1.2× throughput.
  Lane drive time, diagnostics and the launch gate are 53 % of the 486 minutes
  of 2026-12-16 (447 on 2026-12-24/25)
  and are untouched.
- Time to verdict is queue time, and the macOS pool is 61–93 % full on busy
  days. What moves it, in order of expected effect:
  1. **Fewer pipeline-repair pull requests.** A third of the load is the CI
     being fixed (§3.4), and most red attempts are not the change's fault
     (§3.2). Every failure class removed takes its repair run out of the queue
     too. This is the largest lever, and its size cannot be estimated ahead.
  2. **Fewer macOS minutes per run** — batching (in the plan) and arm64-only
     simulator builds (experiment E1, adopted 2026-12-28, B.7). E2 (cached Rust
     target) overlaps with E1 and is measured before it is counted.
  3. **Not starting macOS work that cannot pass** — the fast-tier gate.
  4. **More macOS capacity** — decision D5.
- Re-runs themselves are only 3.6 % of macOS minutes; their cost is that each
  re-run job queues again for hours.

Queueing is not linear: a pool at 90 % waits far longer than one at 75 %, so
a 10–15 % cut in minutes should shorten waits by more than 10–15 %. That is
reasoning, not a measurement; §9 lists how it will be measured.

## 7. Owner decisions

Each is presented with the case on both sides. Recommendations are mine and
are marked as such.

**D1 — Should dependency-state checks block pull requests that do not touch
dependencies?** (Appendix C.3)
- *Keep blocking everywhere, as today:* a known-vulnerable dependency can
  never be ignored; no reliance on issue triage in a one-maintainer project;
  no logic that could be wrong; "vendored packages held to latest" is
  strongest as a gate.
- *Scope by changed paths:* run on main, daily, and on pull requests that
  touch a dependency input. The verdict describes the pull request; 12 of the
  measured red incidents go. But a job that "succeeds without running" sits
  against the 2026-11-26 decision that nothing skipped passes.
- *Compare head with base:* every pull request is still audited, and fails
  only on an advisory it introduces. Vendored-currency moves to main and the
  daily run. No path list to get wrong.
- In every form: a daily run that files an issue (from a separate scheduled
  workflow — a pull-request job must not hold `issues: write`), and an audit
  of the tagged commit in the release gate. Today a release can ship with a
  known advisory; this closes that.
- Recommendation: head-versus-base, with the daily run and the release-gate
  audit.
- **Owner ruling (2026-12-19): head-versus-base.** Above all, Haven never ships
  with a dependency on which any of these checks reports a finding: an audit
  must no longer redden pull requests for a finding they did not bring, and the
  release must refuse every one. Built in phase 2 (§8.5).
- **Owner ruling (2026-12-20): the reviewed exceptions stay, and are never
  forgotten.** The reviewed ignores in `haven-core/.cargo/audit.toml` keep being
  honoured at the release, but must be visible to future agents at all times
  and removed as soon as they can be. Built in phase 2 (§8.5, "Exceptions").

**D2 — Should a pull request run only what it can affect?** (Appendix C.5)
- *For:* 22 of the last 70 pull requests changed only CI, harness or tests,
  and 3 only Android native files; each cost about 8 macOS-hours on a nearly
  full pool.
- *Against:* per-pull-request coverage is reduced, contrary to the stated
  requirement; the classifier is new critical code whose failure is silent;
  with no merge queue a wrong classification is found on main hours later.
  And the measured history is unkind to it: **none** of the 70 was
  documentation-only, so the safe class saves nothing, and almost all the
  benefit sits in the per-lane class, the one hardest to get right.
- Recommendation: **do not adopt.** Coverage per pull request stays exactly as
  today.
- **Owner ruling (2026-12-19): not adopted.** Every pull request runs every
  test; maximum coverage and reliability outrank speed. Phase 7 is dropped.

**D3 — May anything new be retried automatically?** (Appendices A.4, B.8)
- The first draft proposed one in-job retry on an infrastructure verdict.
  Validation showed it would retry after a test had reported (the
  `system_server` verdict is set after the drive, and an app regression can
  cause it), which the repository's existing mechanisms each forbid in
  their own words. **It is withdrawn.**
- What remains for the owner: two narrow candidates where no app has run —
  the simulator boot crash inside `boot-ios-sim.sh`, and Xcode's "No Xcode
  build settings" line before any test starts (one failed job each in the
  window).
  - *For:* each matches the repository's own rule (evidence written before any
    test started) and costs hours of macOS queue per occurrence.
  - *Against:* each widens a list the repository deliberately keeps at one
    admitted signature, for two failures in 70 runs.
- Recommendation: decline for now; revisit if either recurs.
- **Owner ruling (2026-12-19): declined for now**, to be revisited later.

**D4 — One small tightening of what gates a release.** (Appendix B.4)
- Merging the iOS device build into the Apple cross-check job makes the gate
  stricter by the device build, SDK floor and SQLCipher probe (all repeated on
  the TestFlight archive anyway). Alternative: keep two jobs (~3 macOS min,
  one slot).
- Nothing else about the gate changes: the profile lanes and the launch gates
  keep their own jobs, their own names and today's retry behaviour.
- Recommendation: accept.
- **Owner ruling (2026-12-19): merge** (phase 5).

**D5 — macOS capacity.** The cap is 5 concurrent macOS jobs on Free, Pro and
Team alike. Three ways to lift it:
- *Ask GitHub Support.* The limits page says Support can raise job
  concurrency on request. Free to try; no code change.
- *Enterprise plan* (50 macOS jobs): a cost decision.
- *A self-hosted Mac:* fastest and cheapest per minute, with real risks on a
  public repository. A `runs-on:` restriction is not a control — a pull
  request can edit the workflow — so the runner must never be reachable from
  pull-request code. A persistent machine also keeps what the design assumes
  dies with the runner (raw wire journals, needle files, the simulator
  keychain); release-gate proofs would come from a machine that ran earlier
  jobs; the launch gate edits the host firewall with `sudo`; and host name and
  paths would appear in public logs.
- Recommendation: the Support request first. The rest is the owner's cost and
  trust call.
- **Owner ruling (2026-12-19): no change.** The 5-job macOS cap stands.

**D6 — Should the Flutter SDK stay in the Actions cache?** (§8.3, measured
2026-12-19)
- *Keep it:* a hit sets Flutter up about 10–15 s sooner on Linux (17–24 s
  against 33 s) and 20–50 s sooner on macOS (64 s against 83–117 s), on every
  Flutter job, with one less download from Google's storage per job.
- *Drop it* (`cache: false` on the 29 `subosito/flutter-action` steps): its
  three entries hold 5.5 GB of a 10 GB store that one main run overfills by
  two thirds (16.5 GB saved, with four iOS lanes cancelled before they
  saved), and what it evicts returns more per byte: the
  Rust caches of the jobs that start a run, haven-core's (1.0 GB) among them,
  whose job took 15.4 min with none. A miss already downloads today, on half
  the jobs measured.
- Neither alone stops the eviction: Rust saves about 12.5 GB a run. Phase 4
  removes about 3.4 GB of that (the Android lanes' own builds) and phase 5
  part of the iOS lanes' 1 GB; with the SDK cache too, a run's saves come near
  or under the limit, and without dropping it they stay well over.
- Recommendation: drop it, now or with phase 4. The pub cache (91–98 MB an
  entry) can stay: the pinned action takes `pub-cache: true` as an input of
  its own, which `cache` only stands in for when it is unset.
- A third option, found after the recommendation: GitHub's documentation now
  lets a repository administrator raise the cache store above 10 GB, billed
  beyond it (about $2.80 a month for 50 GB, its own example), behind a
  payment method and a budget that, set too low, makes the cache read-only.
- **Owner ruling (2026-12-19): keep the Flutter SDK cache as it is.** No
  `cache:` input changes; the store's eviction is what phases 4 and 5 reduce.

**D7 — Should CI re-run a job once when GitHub loses its runner?** (asked
2026-12-26)
- *Re-run it:* such a job reached no verdict, so a re-run hides no failure, and
  a pull request is not held red by a lost machine.
- *Leave it red:* every automatic re-run is machinery that must tell a loss
  from a real failure for ever, and it takes away the pressure to remove the
  cause.
- **Owner ruling (2026-12-26): no automatic re-run.** The one that existed,
  `rerun-runner-losses.yml` (deleted) with `rerun_runner_losses.sh` (`CI` and
  `Soak Nightly`), is deleted, and a person re-runs a lost job. Making such
  losses rarer is later work, not urgent.

## 8. Phases

Each phase is shippable and revertible on its own, gated by the ledger and
the three-part parity of §5 before anything old is deleted. Detail:
Appendix C.6.

| Phase | Scope | Size |
|---|---|---|
| 0 Hygiene | pin actions by SHA; relay image obtained once per run (mechanism by canary); job timeouts on the 16 jobs that have none; prebuilt cargo-audit, version-pinned; coverage HTML rendering cannot fail a job; second attempt for the 2 GB download. No structural change | S |
| 1 Guard registry | `run_guards.sh` beside the 218 steps, parity shown, then the steps and comments are deleted (each rationale first confirmed present in its script header) | M |
| 2 Dependency-state checks | per decision D1 (built, §8.5) | S |
| 3 Unit-tier tidy | drop the duplicate test compile (examples kept); analyze + l10n in one job; fast-tier gate; measure and trim cache keys (37 today against a 10 GB limit) | S–M |
| 4 Android lanes | manifest, `lane.sh`, `android-build.yml`; one lane first (clock-skew), then in batches; rename at the end (built, §8.4–§8.11) | L |
| 5 iOS lanes | batch workflow, `ios-build`, lane-boundary reset; experiments E1/E2 measured first (built, §8.12 to §8.15; the old jobs gone, §8.17) | L |
| 6 Scheduled / manual | nightly calls the reusables (built, §8.10) with a filter, in place of `e2e-live-sync.yml` (deleted) (built, §8.16) | S |
| Last step (owner-directed 2026-12-27) | once phases 4, 5 and 6 are complete and merged: every open Dependabot pull request is rebased on the newest main with Dependabot's own rebase command, and a fresh CI run is confirmed on each new head. Those pull requests are not fixed, merged or driven as part of this plan | S |

Canaries before the phase that depends on them: whether a re-run of failed
jobs can read attempt 1's artifacts (phase 4); whether a loaded relay image
answers to its digest (phase 0); the simulator reset commands on Xcode 27
(phase 5).

### 8.1 Phase 0 as built (2026-12-17)

| Item | Built | Differs from the row above |
|---|---|---|
| Actions by SHA | all 391 `uses:` are a local path or a 40-hex commit with its release in a comment; `scripts/ci/check_actions_pinned.sh` holds it | `dtolnay/rust-toolchain` is pinned to its `master` branch with `toolchain: stable`: its `stable` branch is re-created at every Rust release, so a commit taken from it ends up on no branch. Dependabot will propose that pin's bumps one by one |
| Relay image once per run | `relay-image.yml` pulls once, proves its saved copy, uploads `relay-image`; the 15 jobs that start strfry fetch and load it (`tooling/e2e/ci/relay-image.sh`); `scripts/ci/check_relay_image_once.sh` holds the wiring and one digest | the canary's answer (run 50147224156, Docker 29.4.2, containerd image store): a loaded image keeps the pinned digest as its id but not its repository name, so the load names it, requires `name@sha256:` to resolve, and requires a container to be creatable from it (`docker load` exits 0 on a copy with a damaged layer; measured on a local Docker 29.9.3). `start-strfry.sh` is unchanged and no image id is pinned. Neither candidate of A.3 as written; no GHCR copy. Each lane's job cap grew by the two step caps (5 min). One more workflow file |
| Job timeouts | the 15 `ci.yml`-path jobs that had none, sized from the slowest green run of each since 2026-11-08 (211 to 352 runs a job) | 15, not 16. The ten uncapped jobs outside `ci.yml` (release, certificates, the AI reviews) are not capped: no measurements |
| Prebuilt cargo-audit | `taiki-e/install-action`, `fallback: none` | not pinned to a version: it installs the newest release the pinned action revision knows (0.23.0 today), so it moves with that SHA. A hard pin would one day refuse a newer advisory-database format |
| Coverage HTML | a failed render is a warning | as planned |
| Second attempt for the Gradle-set download | **not built** | a `uses:` step cannot be retried without `continue-on-error`, which `check_gradle_build_hardened.sh` G5 forbids for good reason; the measured failures were slow transfers that ran past the 7-minute cap, not errors a retry wrapper can classify; and replacing the action with a scripted download in 17 steps changes a transport and a guard for 2 failures in 70 runs. Phase 4 removes this download from every lane that stops building |

**Where each item was checked.** `ci.yml` runs only for `main` and pull
requests, so on the branch a temporary push-triggered workflow (deleted when
phase 0 closed) called the changed workflows on GitHub's runners:

| Run | Commit | What it showed |
|---|---|---|
| 50147224156 | `24b9cf1` | Pinned actions resolve, and the new job caps hold, in rust-check (its `core` group), cross-check, coverage, audit, l10n and flutter-check: every job that ran was green. Prebuilt cargo-audit 0.23.0 installed and all six audits ran, the job taking 18 s against 157 s in main's run 49990216024. Flutter coverage with its HTML step green (the warning path itself did not fire). The image-naming answer above. Its one red, the guards' "Wire oracles are reached by a lane", was that round's own throwaway job starting a relay; the job is gone |
| 50156657863 | `2619ea4` | `relay-image.yml` as built: pull, save, reload, the reference resolves, a container is created (15 s). Two lanes on fresh runners, provider-toggle (one relay) and KeyPackage rotation (two): fetch 1–2 s, load 3–4 s, every relay start "already local — skipping the pull", no pull in either log, tests green, the emulator step 122 s and 105 s against 105 s and 113 s in main's run. Its guards job was red on the re-run gate's cap table (above), found locally first and fixed in the next commit |
| 50182873456 | `20ea315` | Both guard jobs green on the tree as phase 0 leaves it, less this record and the deletion of the temporary workflow |

Not run on a runner: the whole of `ci.yml` (it needs a pull request), so
build-check with its new cap, the
other 13 relay jobs, the three `relay-image` callers and `verdict` with its new
need are held by `check_relay_image_once.sh`, `check_all_jobs_passed.sh` and
actionlint only; a re-run of `relay-image` replacing its artifact
(`overwrite: true`); a lane meeting a damaged copy (local Docker only); a
failed HTML render.

### 8.2 Phase 1 as built: the registry beside the steps (2026-12-18), then in their place (2026-12-26)

Phase 1 ships in two halves. **1a** (the first record below) adds the registry and runs
it in two new jobs of `repo-guards.yml` beside the 228 old steps; nothing
old is removed. **1b** deletes the old steps, their comments and
`check_repo_guards_step_conditions.sh`, points `run_source_guards.sh` and
privacy rule 6 at the registry, and gives the registry jobs the old jobs'
names — after the parity of C.6 (five green main runs side by side, and a
red drill) has been shown. Its record follows 1a's.

| Item | Built | Differs from C.1 |
|---|---|---|
| Discovery | `scripts/ci/run_guards.sh`: every `scripts/ci/check_*.sh` is an enforcing row; every `.sh`, `.py` or `.dart` directly in `scripts/ci/` or `tooling/e2e/ci/` that mentions `--self-test` is a self-test row (`static` for the scripts in `scripts/ci/`, `harness` for those in `tooling/e2e/ci/`). Today the static job runs 85 enforcing and 95 self-test rows, and the harness job 52; 17 more are recorded as run elsewhere or by hand | the launcher follows the extension (`bash`, `python3 -I`, `dart`), so there is no `interp` directive |
| Manifest | `scripts/ci/guards.manifest`, directives as in C.1 plus `advisory-elsewhere` (a workflow runs it, but in a step that cannot gate: `check_ai_finding_anchors.sh`, whose step is `continue-on-error`) and `local-only` (`check_coverage.sh`, which no workflow runs) | `enforce-elsewhere` accepts a conditional step (`if: always()`, a tag, a skip output): four of the scripts it names run only that way today, and a condition is the workflow's decision, not a gap. A `continue-on-error` step does not count. `check_l10n_parity.sh` is enforced in `l10n-check.yml` (deleted), not `flutter-check.yml` (phase 3 then merged the two, §8.3); 13 `no-self-test` lines, not 12 (that one). The default cap is 600 s, not 300: the old steps had no cap of their own beyond the job's 30 minutes, and the slowest uncapped row took 166 s here (the iOS launch-gate self-test) |
| Completeness (rc 2) | an unknown or malformed directive, a duplicate, a path that does not exist, two run forms for one script, a check with no self-test and no `no-self-test` line (or one with that line that has a self-test), an `*-elsewhere` workflow that does not run the script, a `timeout`/`network`/`serial`/`changed` line naming no row, an output directory an earlier run used, and an empty row set | as planned |
| A guard cannot vanish | `--baseline auto` reads the run's base commit (`PR_BASE_SHA` on a pull request, `PUSH_BEFORE` on a push; `scripts/ci/lib/ci_baseline.sh`), lists its rows from `git archive` of the two script trees, and fails on any row gone without a `retired` line, or run another way (its kind or command: an enforcing row made `local-only`, its arguments swapped) without a `changed` line. A pull request or push with no base is rc 2, and so is a base commit that does not exist; a base that has no registry yet compares with nothing and says so | C.1 compared the row set only, which a one-line manifest change could pass while turning a guard off; the plan's `retired` gains a twin, `changed` |
| Privacy ratchet | `scripts/ci/privacy_invariants_ratchet.sh`: the old inline step, except that a pull request or push handed no base fails (rc 2) instead of running without the ratchet. `workflow_invocations` moved to `scripts/ci/lib/workflow_invocations.awk` so the registry reuses it; the privacy check's own output is byte-identical before and after | as planned |
| Running | `static` rows side by side (`xargs -P $(nproc)`), `harness` rows and `serial` rows one at a time; each row under `timeout --kill-after=10`, stdin closed, its own log, rc and duration; every row runs whatever failed before it | as planned. No `serial` line was needed: three consecutive local runs of the static group side by side gave the same verdict for every row and wrote nothing into the working tree |
| Reporting | a table (PASS, FAIL with rc, timed out, killed by a signal, never finished) to the log and the step summary; each failure's log in a group with one `::error` | as planned |
| Parity | `scripts/ci/migration/check_guard_parity.py` (temporary, deleted in 1b) parses the two old jobs and fails unless every command they run is a registry row of the same group, kind and cap, and unless the registry jobs run their whole group (no `--fast`; the static one against the baseline); an old step whose command it cannot read fails it. It runs in the registry job with its own self-test | it lists the five rows the old jobs never ran: the three self-tests C.1 names, the ratchet wrapper's and the runner's own. All five pass |
| Jobs | `guards-registry` ("Static checks (registry)") and `harness-registry` ("E2E harness self-tests (registry)"), 30-minute caps, each step on the standard condition; `check_ci_verdict.sh` requires both names (its own guard holds the list to `ci.yml`'s jobs) | 1b renames them to the old names |

**Measured here** (4 cores, 2026-12-18): the static group in 283 to 321 s
when nothing else ran; the harness group one row at a time in 1,136 s, its
slowest rows the Android launch-gate self-test (441 s, cap 720), the photo
scenario (179 s, cap 480) and the iOS launch gate (166 s). Every row passed
except three, each red or unrunnable on this machine alone: the privacy
check's own self-test fails here on the base commit too (one fixture, an
escaped split literal in Dart) and passes on runners; the two Dart
self-tests need a Dart SDK, which the harness job installs, and pass with
one.

**Where it was checked on runners.** `ci.yml` runs only for `main` and pull
requests, so a temporary push-triggered workflow on the branch (deleted when
1a closed) called `repo-guards.yml` as `ci.yml` does:

| Run | Commit | What it showed |
|---|---|---|
| 50365770720 | `b3dd45b3` | The registry's static job green: 180 rows in 300 s, the job 5.5 min. Its other jobs were cancelled by the next round |
| 50370889887 | `03780c50` (the review fixes) | All four jobs green. Old static 15.4 min, registry static 8.9 min (attempt 2: attempt 1's checkout could not reach github.com three times, before any guard ran). Old harness 17.7 min, registry harness 22.1 min, most of the difference in one row, the Android launch-gate self-test (532 s against the old step's 342 s on another runner). Timed locally three ways back to back, plain, stdin closed, and wrapped as the registry wraps it, it took 385, 395 and 388 s: the wrapping costs nothing, and the old step itself took 324 to 510 s (median 410) over the last 15 main runs that ran it. Its cap is 720 s on both paths |
| 50383576757 | `db28baa9` (the red drill, reverted in the next commit) | Three guards broken in one commit — the privacy ratchet (one invariant's status downgraded), a grep check (INTERNET stripped from the manifest) and a harness self-test (the drive-log failure pattern lost a signal). Old jobs: red on exactly those three steps. Registry: static red on exactly those two rows, the ratchet naming `INV-L-CIPHERTEXT-ONLY-EGRESS.status`, and the parity step after them still ran; harness red on exactly the drive-log self-test (1 of 52 rows, every row after it run). Each path named all three |


**1b as built (2026-12-26).** The precondition held: the old jobs ("Static
checks", "E2E harness self-tests") and the registry jobs beside them were all
four green on each of the 11 consecutive completed main `ci.yml` push runs
50447447716, 50509191253, 50590032925, 50654452372, 50685881877,
50720387300, 50846762331, 51524942587, 51625832487, 51691257989 and
51817294543 (read from the jobs API, both pages, `filter=latest`; the runs
cancelled between them ran no guard to completion; seven of the 11 were red
elsewhere), against C.6's five, and the red drill was run 50383576757 (above).

| Item | Built | Differs from C.1 / C.6 |
|---|---|---|
| The steps | `repo-guards.yml` has no guard step: 3,447 lines and 247 steps become 130 lines, two jobs, each a checkout, the tool install, the harness job's Dart and its own run of privacy rule 6, and one `run_guards.sh` step (`--group static --baseline auto`; `--group harness`). Before each step was deleted its rationale was found in its script's header, or moved there: eleven were moved (`check_lcov_aggregate.sh`, `check_no_tile_cache_secrets.sh`, `check_gradle_build_hardened.sh`, `check_sqlcipher_logger_omitted.sh`, `check_ios_app_sdk.sh`, `check-wire-planes.sh`, `check_e2e_step_timeout_ordering.sh`, `ensure_ci_tools.sh`, `summarize-created-at-gaps.sh`, `privacy_invariants_ratchet.sh`, and the harness job's own reason, into the workflow header); the rest were already there or said only where a step ran, which `guards.manifest` now says | — |
| Job names | the registry jobs are "Static checks" and "E2E harness self-tests", the names the release gate pins; `check_ci_verdict.sh` no longer requires the "(registry)" pair | — |
| Groups | `repo-guards.yml` takes a `group` input (`all`, `static`, `harness`) and refuses another in a `group` job, as `rust-check.yml` does; `ci.yml` calls it twice, `guards` (static) and `guards-harness` (harness), both named "Repo Guards", and `verdict` needs both. `check_ci_verdict.sh` exempts the skipped `group` job and accepts each group's skipped copy of the other's job | C.1 kept one caller. Two let a `needs:` name the static checks alone (§8.3) |
| Retired | `check_repo_guards_step_conditions.sh` and its self-test, with `retired` lines: its rule moved into privacy rule 6 (below), over the two jobs left, and `run_guards.sh --self-test` already proves the runner keeps going after a failing, timed-out or killed row. `scripts/ci/migration/check_guard_parity.py`, which ran only in the registry job and held nothing once the old jobs were gone | — |
| Pre-commit | `run_source_guards.sh` runs `run_guards.sh --fast` in a temporary output directory: 85 rows where its grep of the workflow found 81, the five it missed (`check_coverage_floors.sh --lint`, `check_no_google_services.sh --static`, `check_vendored_current.sh --static`, `app-install-lib.sh --check-installs`, `drive-log-lib.sh --check-manifest`) now in, the retired check out | — |
| Privacy rule 6 | a citation without `#workflow=` is wired when `run_guards.sh --list` has an enforcing row for it, and both runner steps of `repo-guards.yml` are intact whatever is cited: each is exactly its command (so no `--fast`, no `\|\| true`, the static one against the baseline), not `continue-on-error`, in a job whose `if:` selects its group alone, and some push/pull_request caller asks for each group; each job that runs the registry begins with `id: checkout` (no `if:`, no `continue-on-error`) and every later step carries exactly `${{ !cancelled() && steps.checkout.outcome == 'success' }}`. The check is a row of the static step, so an edit that skips that step, or swallows its failure, would hide the check with it and leave the job, `verdict` and the release gate green; the harness job therefore runs it too, in one step with no `if:` (so no step id can skip it), which the rule requires. A cited guard counts only when its row runs exactly `bash <path>`: a row with arguments (`enforce-args`) or a wrapper (`enforce-cmd`) may run a self-test, another mode or nothing, which no text check can tell from enforcement; such a guard is cited by `#workflow=`. `run_guards.sh` also refuses (rc 2) an enforcing row that runs a `--self-test`. `#workflow=` citations are read step by step as before. The fixtures are re-expressed against a fixture registry, with an excluded guard, a path named only in a manifest comment, a self-test-only row, a `--fast` step, an enforce-elsewhere path, `\|\| true`, a job `if:` naming no group, callers asking for one group only, and an unreadable registry, and the retired check's fixtures ported (a misspelt step id, a checkout without its `id:`, not first or conditional, a setup step with no `if:`, one commented out or inside `with:`), plus an `enforce-args` row (`--self-test`, any other argument) and an `enforce-cmd` wrapper (one that never runs its guard, one that runs its `--self-test`, one that runs it plainly), and the harness job's own run of the check missing, conditional, `continue-on-error`, swallowed or moved to the static job, and `continue-on-error` on either job; 139 fixtures | the caller check is new: a reusable workflow whose jobs all skip reports success to its caller, so `ci.yml` asking only for the harness group would have left every static row unrun and green. C.1 allowed a runner step with no `if:` and checked no setup step: a condition on a misspelt step id, or a checkout that lost its `id:`, skips every step and the job ends green with no row run, and a setup step with no `if:` is run 44523702729's wrong-cause cascade, so the retired check's whole rule is kept |
| iOS tier | the six iOS-only jobs (`launch-gate-ios`, `e2e-ios`, `e2e-ios-live-sync`, `e2e-ios-real-gps`, `e2e-ios-auth-tier`, `e2e-ios-background-publish`) need `[rust, guards, flutter]`, the static checks and analysis, which usually end before `rust` | `e2e-profile` was not among them while it ran its Android jobs too, which an analysis or guard failure would have held back; it is one since §8.11. Debug Builds keeps both guard jobs, as it had the one |

**Coverage, re-proved.** Every command the two old jobs ran at `origin/main`
(239, read with the parity script's own parser before it was deleted) is a
row of HEAD's registry with the same group, kind and cap, except the tool
install (still a step of both jobs, its self-test a row), the privacy check's
two inline forms (one row, run through `privacy_invariants_ratchet.sh`), and
the two retired rows. HEAD's `--list --group all` differs from `origin/main`'s
by those two rows and nothing else; the five rows the old jobs never ran stay.

Not run on a runner: the two-caller shape, the `group` input and the iOS
jobs' new edges; `check_all_jobs_passed.sh`, `check_ci_verdict.sh` and rule 6
hold them, and actionlint read the workflows.

### 8.3 Phase 3 as built: the unit tier (2026-12-19)

| Item | Built | Differs from C.2 / C.6 |
|---|---|---|
| One test compile for haven-core | The `haven-core` job no longer runs `cargo test --no-run`. The suite job builds the three examples (`upgrade_fixture`, `release_peer`, `mixed_version_exchange`) after its tests, with `cargo build --profile test --examples` | Not `--examples` on the suite's `cargo test`: that builds each example as a test harness, with `cfg(test)` on, where `--no-run` builds it as the plain binary it ships as. On a scratch crate, an example whose `main` calls a `#[cfg(not(test))]` function builds under `--no-run` and fails under `cargo test --tests --examples`. Cargo's unit graph (`--unit-graph`, read locally with `RUSTC_BOOTSTRAP=1`; nothing built) shows `cargo test --tests` plus `cargo build --profile test --examples` producing every one of `--no-run`'s 526 units except the doctest unit, which the `haven-core` job's `cargo test --doc` compiles and runs; the two profiles' settings are identical here, and Cargo keys an artifact by a profile's settings, not its name. The test profile is the one `mixed_version_exchange.sh` already builds two of the examples with, so its build finds them done. A test or example that does not compile still reddens the `haven-core` job, at clippy (`--all-targets` type-checks both; the drill below shows it); only a link error, which clippy does not reach, now waits for the suite job, which no device lane waits for — the run is red either way, as C.2 says |
| Analyze and l10n in one job | `flutter-check.yml`, job "flutter analyze + l10n parity": `flutter analyze --no-fatal-infos`, then `check_l10n_parity.sh` under `if: ${{ !cancelled() }}`, so it runs whatever the analysis concluded. The analysis runs first because the parity script regenerates `lib/l10n` in the checkout. Cap 15 min. `l10n-check.yml` (deleted) and ci.yml's `localization` job are deleted, ci.yml has four stages, and the registry's row for the parity script names its new workflow with a `changed` line | `check_ci_verdict.sh` is unchanged: neither job is in the release gate's workflows |
| Fast gate | The job every device lane waits for loses the duplicate compile (below) | The iOS tier's extra needs (guards static and analyze) waited for phase 1b, which built them (§8.2). A `needs:` names a whole `ci.yml` job, and `guards` ends with the harness jobs today (17.7 and 22.1 min in run 50370889887); analyze alone would add an edge, and an infrastructure failure of the Flutter job would skip seven iOS jobs, for a gate that catches only part of a static break. Phase 1b, which renames the registry jobs, is where `ci.yml` can call the static group alone |
| Timeouts | none left to add | phase 0 added every one C.2 lists |
| Cache keys | measured; **no key changed** | see below |

**The duplicate compile, measured.** Both cold (no cache restored), the `haven-core` job took 23 min in main's run 50439288045 and 15.4 min in the canary. Its `Compile the tests` step took 636 s there; without it, `Run doctests` grows from 27 s to 283 s, because the doctests now build the test-mode library themselves. The saving on the job every lane waits for is about 6.3 min, not C.2's 8.7. The suite job's new step took 6 s on the canary (`cargo build --profile test --examples`, 5.4 s of it the build), and `mixed_version_exchange.sh`'s own build of two of the examples after it finished in 0.2 s; the suite job took 45.5 min there against 43 min in that main run, its test step 44 min against 36 on another runner, with the release peer restored from the cache (the main run built it, 5.5 min).

**The cache, measured** (a runner's token, 2026-12-19; this session's proxy refuses the cache API; decimal units). The store held 13.9 GB in 30 entries, all on `main`, against its 10 GB limit (the usage endpoint, read the same moment, counted 28). One main run (50439288045) saved 16.5 GB, read from its jobs' save steps, and more had four of its iOS lanes not been cancelled before saving, so the store cannot hold a single run's caches and evicts the least recently used: haven-core's (1.0 GB, saved at 04:11) was gone by 05:37, and the jobs that run first in a run find nothing — that run's haven-core, suite, Rust coverage, rust_builder (both), cross-compile (Android and Windows) and tooling jobs all restored no cache. The largest entries are the Flutter SDK caches `subosito/flutter-action` keeps under `cache: true`, 5.5 GB together (Linux 3.50.1 and 3.50.3 at 1.7 GB each, macOS 2.1 GB): on Linux a hit set Flutter up in 17–24 s against a miss in 33 s, on macOS 64 s against 83–117 s. Rust saves about 12.5 GB a run, 3.4 GB of it twelve Android lanes' near-identical builds of 0.28–0.30 GB. C.2's trims would free 0.16 GB and drop the three logscan scanner caches (53 MB each), which return the most per byte stored; the two `release-*` keys hold nothing (no entry exists). So no key is changed here: what overflows the store is the per-lane builds, which phase 4 (and phase 5 on macOS) removes, and whether to stop caching the Flutter SDK is an owner decision (D6, §7).

**Where it was checked on runners.** As in phases 0 and 1, a temporary push-triggered workflow on the branch (deleted when phase 3 closed) called `rust-check.yml` (its `core` and `suite` groups) and `flutter-check.yml` as `ci.yml` does, and listed the cache store with a runner's token:

| Run | Commit | What it showed |
|---|---|---|
| 50449790860 | `3272fb46` | Every job green. `haven-core` 15.4 min cold, without the test compile; the suite job compiled every test target, built the examples and ran the mixed-version exchange; the Flutter job ran both checks in about 1 min. The cache measurements above |
| 50453962806 | `3cc1aa12` (the red drill, reverted after it) | Three breaks in one commit — an unused import (an analyzer warning), one German string removed, an example that does not compile. The Flutter job red on both steps, each naming its own break (the import; `appearanceThemeSystem` untranslated), the parity step run after the failed analysis. `haven-core` red at clippy (`--all-targets` builds the examples), so the job every lane waits for still catches a broken example, in 4 min. The suite job: `Run tests` green, `Build the examples` red on the example. Nothing else red |


### 8.4 Phase 4, step 1 as built: the first lane beside its old workflow (2026-12-19)

One lane moves first, clock-skew, chosen because it has no oracle, no proxy and one APK. It ran twice in every run until parity was shown: as before in `e2e-clock-skew.yml` (deleted), and as the one row of `tooling/e2e/lanes.json` through the new path. Parity is shown (below), and the old workflow and its `ci.yml` job are deleted.

| Item | Built | Differs from Appendix A |
|---|---|---|
| Manifest | `tooling/e2e/lanes.json`, schema 1, one row. `lane.sh` validates every rule: a known id that equals the pinned list (below), `env` of `HAVEN_*` strings that declares `HAVEN_LIVE_SYNC` (A.5 row 7's schema rule) and sets none of `lane.sh`'s own (`HAVEN_LOGSCAN*`, `HAVEN_LANE*`: a row may not choose the scanner, turn the scan off or move the lane's paths), APK targets that exist, a runner that exists and is a `run-*.sh`, `{apk:…}` placeholders that name one of the row's APKs, known `infra` and `diag` names, an integer deadline, and no unknown field | Two fields added: `uncapped_measured` (C6's provenance of `uncapped_min`, "33 runs, worst 31507917222", copied from the old workflow's line) and `logs` (the directories `finish` stages). Restricted until their homes exist: `oracles` empty (until §8.7), `logscan_profile` `host` (until §8.9), `release_gate` and `nightly` false (until §8.10), no `defines_extra`, and `drive` exactly one invocation of `argv` alone, because the step cap allows one deadline; relay-management's two invocations bring per-invocation deadlines when it moves. No `drive_env`: a row's `env` is rendered into its job's `env:`, where the lane budget reads a per-lane timeout such as `HAVEN_DRIVE_TIMEOUT`, and a per-drive mapping the rendering did not carry was invisible to it; a lane whose runner reads a variable outside `HAVEN_*` brings it back, rendered into the drive step's `env:`. An argv word holds only `[A-Za-z0-9_./{}:=+,-]`, so the rendered command reads as it runs |
| `lane.sh` | `plan`, `build`, `flutter-version`, `prepare`, `drive`, `render`, `finish`, `judge`, `discard-needles`, `teardown`, and `--self-test` (110 cases, the count pinned, a registry row in the harness group with its old `repo-guards.yml` step). Caps are derived: step = deadline + 10, job = the template's fixed caps (65, re-added from the workflow text by the self-test) + step + uncapped, rounded up. Clock-skew's come out at 41 and 110, the old workflow's | `--list-oracles` and the dispatch table wait for the first lane with an oracle (§8.9) |
| Build once | `android-build.yml`: ≤ 2 shards, longest deadline first (superseded by §8.6: by receive path and env); each builds its lanes through `lane.sh build` (G1–G3 hold it: the Gradle guard counts `lane.sh build` as a build site) and uploads `android-apks-shard-<n>` with a `build-info.json` per lane: commit, the row's `env` and its digest, the Flutter version, and every APK's sha256. `prepare` refuses inputs from another commit, env, APK list or digest, and a Flutter other than the build's. A shard whose lanes' `env` differ is refused (superseded by §8.6) | One artifact per shard, not per lane: an upload step cannot loop over a matrix leg's lanes. `build-info.json` records the env the build was handed, not the defines read back from the APK |
| Scanner | Built, tested and mutation-checked once in rust-check's `logscan-tooling` job, uploaded as `e2e-host-tools`, its sha256 published as a job output (`needs.rust.outputs.scanner_sha256`, outside the artifact it vouches for). `prepare` checks the file against it and installs it at the gate's default path; no lane builds the scanner any more | — |
| Lane workflow | `e2e-android.yml` (under a temporary name until §8.11, C.6), one job per row from `lane.sh plan`'s matrix: fetch the shard, the scanner and the relay image; `prepare`; provision the SDK; drive in the emulator action; `finish` and `judge` under the standard `if:`; upload the verdict and the staged directory; tear down; discard the needles last. `ci.yml` gains `lane-plan`, `android-build` and `e2e-android-lanes`, each in `verdict.needs` | The old diagnostics step's text moved verbatim into `lane.sh` as two named slices, `base` and `clock`. `finish` exits 1 on a leak only and a scan's own code otherwise, as the old step did (A.5 row 14), proved by the self-test |
| Staging | `stage` is the one writer of what a lane uploads: `*.log` files and three fixed-text markers, never a needle or canary file, scanned as a directory through the runners' own `logscan_gate_dir`. A leak empties the upload to its marker; a file the scan did not walk removes the upload; an unusable scan keeps its code and the captures. The copies are made and scanned beside the upload directory and renamed to it only after the verdict, so a cancel or a cap mid-scan leaves nothing for the `always()` upload. The self-test runs it through the real gate and wrapper with the shared fake binary: each of the four sink classes reaches the scan by name, and a leak verdict empties the upload | — |

**Guards** (A.5), each with fixtures in its own self-test:

| Guard | Change |
|---|---|
| step timeout ordering, SDK provisioning, lane budget | Read the workflows through `scripts/ci/lib/lane_render.sh`: the template rendered per row by `lane.sh render`, one job per row, the row's numbers, emulator options and drive command written in. The drive command is built by the one function `drive` runs (`drive_words`), so the guards read the command that runs; `render` replaces only the template's exact drive line and refuses a template whose drive line it did not replace (a second command after it, a block `script: |`) or that continues it on a deeper-indented line, so nothing on that line is hidden from the guards. The lane budget charges the rendered clock-skew drive exactly as the old one: 1834 s against 31 min, 26 s of headroom. Mutation-tested: a step cap at the deadline fails C2, a fixed-cap sum too small fails C6, emulator options without `-no-window` fail P7 |
| Gradle hardening | `lane.sh build` is a build site; new G7: the lane template builds nothing |
| logscan wiring | New rule (k): the template's one job runs `prepare` before `drive`, `finish` under the standard `if:` (not behind `\|\|`) before every upload, has no `continue-on-error` step, uploads only the staged directory and the verdict, and ends with an `if: always()` `discard-needles`. In `lane.sh`: `prepare` rotates the needle directory, the drive env turns the scan on, `finish` stages, `discard-needles` removes the three shapes. Every row's runner is in `RUNNER_PINS`. `MIN_CAPTURING_JOBS` is unchanged (the template is not counted) |
| wire proxy test-only | Rule 7 reaches `lane.sh` outside its self-test: no `HAVEN_LOGSCAN_BIN`; the scanner path is a constant with one writer, an `install` in `prepare` after `verify_inputs`. It reads `lanes.json` too: no key in it names `HAVEN_LOGSCAN*`, since a row's `env` is its lane's. The runners' own self-test boundaries vary, so rule 7 for them waits for a later step |
| wire oracle reachable | `KNOWN_UNWIRED_LANES` gains the template's job (no row may name `wire-proxy` yet; superseded by §8.9: one entry per row) and two jobs that only reference `lane.sh`, `lane-plan` and `android-build`, which start no relay |
| relay image once | A job running `lane.sh prepare` starts a relay, whether or not it names `STRFRY_IMAGE` (R1 would otherwise see the template only through that incidental line). The template sets `STRFRY_IMAGE` on the two steps that start a relay (prepare, and the drive, whose runner restarts its relay), never at job level |
| all jobs passed | New V6: the manifest's ids equal the literal `PINNED_LANE_IDS`; `lane.sh plan` refuses a set that differs |
| new: `check_migrating_lanes_frozen.sh` (the iOS lanes alone since §8.11) | C.6's freeze: each old workflow whose lane is a row is pinned by sha256, and every row has one pinned. The diff that deletes an old workflow writes `retired` for its hash, which then requires the file gone |

Not yet re-pointed, because nothing they key on has moved: privacy rule 6, `check_sqlcipher_logger_omitted.sh`'s `STIMULUS_LANES`, the M7 assertion, `app-egress-gate.sh`, `run-relay-management.sh`'s and `drive-log-lib.sh`'s self-tests. Each moves with its lane.

**Mechanics measured before building on them.** A re-run of failed jobs reads attempt 1's artifact: run 50456859878, a producer job uploading an artifact and its digest as an output, and a consumer job failing on attempt 1. On attempt 2 only the consumer ran, downloaded the artifact attempt 1 uploaded (the copy's start time unchanged), and read the same digest from the kept output. So a re-run lane needs no rebuild — within the 3 days the shard's APKs and the scanner are kept; a lane leg re-run later fails at its fetch, a harness red, and the whole run is re-run instead.

**Parity (C.6), shown.** (1) Nine consecutive completed main runs ran both paths, each green on both: 50509191253, 50590032925, 50654452372, 50685881877, 50720387300, 50846762331, 51524942587, 51691257989 and 51817294543 (51625832487, between the seventh and the eighth, skipped both). (2) The argv diff: the rendered drive command equals the old step's except the deadline's label (`"clock-skew drive"` against `"e2e-clock-skew drive"`); the emulator options and both caps are equal too. `lane.sh --self-test` compared them with the old file while both existed, and holds the old step's drive command and emulator options as literals since. (3) The red drill, run 51889295690 on draft pull request #209, closed unmerged: three breaks in one commit (`a4878ee2`). One lane run gives one runner exit code, and a leak in the logcat deletes the captures the oracle reads, so each break sits where it cannot hide another:

| Break | Old job (`e2e_clock_skew`) | New job (`lane (clock-skew)`) |
|---|---|---|
| `ClockSkewDetector.minCorroboratingSources` 2 → 3 | the emulator step red: the oracle's check 4 names `peer-corroborated`, `surface-behind` and `surface-distinct` and nothing else, then `B8-LANE-FAIL` and the NOTE that `flutter drive` exited 1 | `Drive` red on the same lines |
| the relay dump cut to one line, under its sealed floor of 7 | the same step: `sink class relay holds 1 line(s), below its declared floor of 7`, `META-FLOOR (rc 4)`, the captures kept for triage | the same in `Drive`; `Finish the lane`'s staging scan rc 4 as well |
| the canary coordinate mounted where the failure diagnostics' `df -h` prints it | the diagnostics step red: ten `LEAK:` lines on `diag.log:18` (nine coordinate encodings and `S5`), `scan-logs: LEAK (rc 1)` | `Finish the lane` red with the same ten lines, `finish: diagnostics scan rc 1, staging scan rc 4`; `Judge the lane` red, `product (drive rc 1, finish rc 1)` |

The artifacts were not opened (their storage host is outside this record's network), so that each path uploaded `DIAG_LEAK.txt` in place of the diag rests on the step code the leak verdict runs, not on a listing. The run was cancelled once these jobs and `Coverage / flutter-coverage` had finished, to free the macOS runners other pull requests waited on; of the 42 jobs that had finished, only those three were red. `flutter-coverage` failed exactly the tests that pin the two-source rule (four in `clock_skew_detector_test.dart`, one in `location_sharing_clock_skew_test.dart`, one in `test/e2e/clock_skew_oracles_test.dart`), as the product break must. So the old workflow and its `ci.yml` job are deleted, and three guards move with them: `check_migrating_lanes_frozen.sh` reads `retired` for it; `check_diag_scan_exit_codes.sh`'s floor of leak-reporting diagnostics steps falls from 7 to 6, re-counted by hand (A.5 row 14), the seventh now `lane.sh finish`'s, whose codes its self-test (5b) holds; and `check_wire_oracle_lane_reachable.sh` drops the old job's exemption, which it reds as stale once the job is gone. The guards left un-re-pointed above key on nothing of clock-skew's.

### 8.5 Phase 2 as built: dependency audits by owner decision D1 (2026-12-19)

The owner ruled head-versus-base (§7 D1), and above that: Haven never ships with a dependency on which any of these checks reports a finding. So an audit no longer reddens a pull request for what it did not bring, and the release refuses every finding.

| Item | Built | Differs from C.3 |
|---|---|---|
| What a finding is | `scripts/ci/dependency_audit.py`: a RustSec vulnerability **or informational warning** (unmaintained, unsound, notice) **or yanked crate** in any Cargo lockfile, after the reviewed ignores of `haven-core/.cargo/audit.toml`; an ignore that matches no advisory with the list off (an alias or related id does not count); a reviewed GitHub advisory against a package either pubspec.lock resolves; a vendored package behind its latest pub.dev release | Stricter: cargo-audit fails only on vulnerabilities by default, so every warning passed before. `haven/rust_builder/cargokit/build_tool/pubspec.lock`, the build tool that runs inside every release build, is audited for the first time. The script refuses a tree whose tracked `Cargo.lock` / `pubspec.lock` files are not exactly the ones it lists |
| One job | `audit.yml` is one job with a `mode` input; its three jobs (cargo, pub, vendored) are gone. `check_audit_ignores_live.sh` is folded into the script with its fixtures (registry `retired` lines); `check_pub_advisories.py` is imported, so one fetch of the pub database judges both trees; `check_vendored_current.sh --latest <root>...` asks pub.dev once and judges every tree named | C.3 kept the three jobs |
| `change` (ci.yml) | The base comes from `ci_baseline.sh` (a pull request's base, a push's previous commit), is read with `git archive`, and is audited by the change's own script. A finding fails only when the base does not have it: keyed by check, lockfile, advisory and package, so a bump inside an advisory's range is not new, while a move to another yanked version, the same advisory reaching another lockfile, or an ignore the change makes stale is. What the base has too is printed as a notice | as planned |
| One snapshot | Both trees are judged against one advisory snapshot: a first pass fetches the RustSec database and every lockfile's crates.io index entries, the second reads them offline and must name one database commit | New, found while building: cargo-audit reads the index per crate, and offline, a crate missing from the local copy is reported only as an `error:` line on stderr ("couldn't check if the package is yanked") and is left out of the JSON report — measured here on an empty cargo home. Any stderr in the offline pass is therefore "cannot vouch" (exit 2), as is a report that applied another ignore list than the tree declares or ran with settings narrower than cargo-audit's defaults. `audit.toml` may hold the ignore list and nothing else (found in review): any other key can turn off the yanked check, narrow the warnings, select targets or move the database, and none of that shows in a report |
| Canary | A planted lockfile naming two crates.io-yanked versions (`chacha20` 0.10.1, `yoke-derive` 0.8.3) must come back with at least one yanked warning, or the run cannot vouch | New: with `--json`, cargo-audit prints nothing at all when it cannot update the index, so the yanked check can stop running silently |
| `full` | Every finding fails: `audit-daily.yml` (`41 5 * * *`, and by hand) and the release gate | — |
| Daily issues | `audit-daily.yml` calls `audit.yml` in `full` with `contents: read`, and a second job with `issues: write` runs `scripts/ci/file_audit_issues.py` on its findings: one open issue per advisory, yanked crate, stale ignore, vendored package or Swift package behind upstream, labelled `dependency-audit` and found again by a marker in its body, rewritten only when what it lists changes, closed with a comment when the finding is gone. An audit that could not vouch changes nothing | as planned (C.3's "~30-line find-or-create" also closes what is resolved) |
| Release gate | `release-build.yml`'s `gate` job runs `python3 -I scripts/ci/dependency_audit.py full` right after the upgrade-fixture step, before it waits for ci.yml: a finding refuses the release before anything is built (with the `cargo update` probe of the exceptions, about 30 s on a warm cache locally). New G15 in `check_release_launch_gated.sh` holds it: every job of the release workflow that needs no other runs it as a whole step, with no `if:` and never continuing on error (5 mutations, 96 in all) | A step of the existing gate job, not a job of its own: G12 already holds every other job behind the jobs that need nothing |
| Built from what it audits (2026-12-20, owner question) | The audit refuses to vouch unless the app is built from the lockfiles it judges: `cargokit.yaml` passes `--locked` to the debug, profile and release `cargo build` of `rust_builder`; cargokit's build tool resolves from its own `pubspec.lock` with `--enforce-lockfile` (`run_build_tool.sh`), and the release's `flutter pub get` takes `--enforce-lockfile`, as do flutter-check's and build-check's, so a pull request whose `pubspec.lock` does not satisfy its `pubspec.yaml` fails there (4 self-test cases, each mutation-checked) | New, found by checking: cargokit built its tool through a generated wrapper package that depended on `build_tool` by path, and pub ignores a path dependency's lockfile, so the tool was resolved afresh at every clean build (reproduced with Dart 3.14.0, Flutter 3.50.1's: 7 of the 24 packages it runs at other versions than the audited lockfile, e.g. `async` 2.11.0 → 2.13.1, `meta` 1.9.1 → 1.19.0). `cargo build` without `--locked` used the lockfile already whenever it satisfied the manifests, which rust-check's `cargo metadata --locked` holds before merge; `--locked` makes the build itself refuse instead |
| Git-sourced crates (2026-12-20, owner request "cover all four") | cargo-audit (rustsec 0.34) skips every package that is not from crates.io, for vulnerabilities, warnings and yanked releases alike, so the 15 git-sourced crates the app compiles (the OpenMLS fork, MDK, `libsqlite3-sys` from `rusqlite@5ae7fdf`) were judged by nothing. Each lockfile's git packages are now written to a second lockfile as crates.io's and audited with the same ignores, without the yanked check (no index holds a git revision); a finding says it is a git source, matched by name and version. A package from any other source (an alternative registry) makes the audit refuse to vouch (6 self-test cases, each mutation-checked) | New. It found RUSTSEC-2026-0459 (SQLite before 3.54.0, crafted `-wal`), which applied on that date: the SQLCipher 4.17.0 Haven compiled bundled SQLite 3.53.3. MDK v0.10.4 needs `rusqlite ^0.40.1` and so `libsqlite3-sys ^0.38.1`, which only that revision satisfies; the first MDK with the fix is v0.22.0. The owner took it as a reviewed exception, with the MDK upgrade as its own project (`docs/MDK_UPSTREAM_TRACKER.md` T-LIBSQLITE-PATCH); the MDK v0.24.0 migration lifted it (below) |
| Flutter SDK (2026-12-20, owner request "cover all four"; exceptions by the same process, owner answer "Same process") | The SDK is compiled into every APK and IPA, yet 11 Setup Flutter steps (flutter-check, the gradle-deps job, the iOS lanes and launch gate, build-check's iOS leg, both release jobs) installed whatever stable was current, so nothing chose or audited it. `scripts/ci/flutter_pin.env` now names one version and its framework revision; every Setup Flutter step but coverage's installs it and the next step proves the installed SDK's version and revision are the pin's (`check_flutter_pinned.sh --verify`, held by the guard of that name: 31 steps), and `build_release.sh` refuses any other SDK (rc 5). The audit reports a pin behind the current stable release of Flutter's own release list (`releases_linux.json`), cannot vouch for a pin that is not a stable release at its own revision, and takes a release the owner declines as a reviewed exception: a comment block with its reason, lift condition and `review-by` at most 90 days out above a `HAVEN_FLUTTER_DECLINED=` line, named in CLAUDE.md's "Audit exceptions" line, kept open as a daily issue, and itself a finding once a newer stable replaces it (17 audit self-test cases, 4 issue-filer cases) | New. "Newest fix of its own line" was considered and refuted: across the stable releases in that list, no line was fixed after the next one shipped, so only the current stable is current. The coverage job keeps its own pin (`coverage_toolchain.env`, 3.50.1 against the shipped 3.50.4), because a move there re-measures every floor |
| Android Maven modules, the lock (2026-12-24, owner request "cover all four") | No Gradle lockfile existed, so the Maven modules the release APK packages (androidx, CameraX, zxing-cpp, uCrop and every plugin's) were recorded nowhere a tool could judge. `haven/android/app/gradle.lockfile` now locks the app's `releaseRuntimeClasspath`, STRICT, `io.flutter:*` left to the Flutter pin (138 modules). Its first audit (the next change) found guava 33.3.1-android, which CameraX's camera-video and media3-common bring in, inside GHSA-xxph-c9ww-hj94 (unbounded allocation on Java deserialization, fixed in 33.7.2); a constraint in the app's build file lifts it to 33.8.0-android, past GHSA-v5x9-67m3-7m56 too (hash flooding, fixed in 33.8.0, published by guava but not yet in GitHub's reviewed database, so the audit could not yet see it), which also moves failureaccess and three annotation modules and drops checker-qual. `scripts/ci/gradle_lock.sh check` holds it to what the tree resolves to afresh, in android-gradle-deps.yml once the run's set is packed and before it is uploaded (and after a resolution that failed, which a stale lock can cause), in the Gradle home the set was made in, and before release-build.yml's Android build: it deletes the lock (`--write-locks` leaves an unresolved configuration's lock as it was), writes it again through `:app:havenResolveLock`, a non-lenient resolution of that one configuration (a report task writes a lock without a module it could not fetch; the whole composite would need the network for what the lock does not involve), and compares; a mismatch uploads the fresh lock as `gradle-lockfile`. Seeded by the set, the check goes online only for what the set lacks, so a main set or a Plugin Portal outage costs it nothing, and its fetches never enter the packed set. `build_apk_with_retry.sh` gives Gradle's lock-state refusals a class of their own, after an offline miss and a failed fetch, since Gradle prints "Did not resolve ... which is part of the dependency lock state" for every locked module a 429 or an empty offline cache kept out (measured), and `havenResolveAll` prints every failure's causes so the class can see them. `dependabot-lockfile-sync.yml` re-writes the lock on a Dependabot bump of `pubspec.lock` or a Gradle file, in a job that runs only then and hands on that one file; its commit takes each job's artifact by name and holds it to what that job writes, and commits what each job that succeeded re-locked (14 lock-check self-test cases, retry-wrapper fixtures from measured output, eleven sync cases, each mutation-checked) | New, found by building: STRICT alone does not catch a stale lock, since a plugin's bump of a dependency the lock holds is pinned back down by the lock's `strictly` constraint and the build is green (reproduced on Gradle 9.9.4, a toy build and this repository). And the lock a fresh resolution writes is not one STRICT accepts here: enforcing it pulls kotlin-stdlib-common 2.4.21 (POM-only, no artifact) into the graph through kotlin-stdlib's constraints, which the unlocked resolution drops, and the build fails on it. So the write takes a second pass under its own lock with `--update-locks` naming no module, which keeps every version and adds what enforcing brings in. A re-write cannot see a build file that changes the locking itself, since the written and committed locks then agree, so both passes carry `gradle-lock-settings.init.gradle.kts`, which reads the settings Gradle applied once the configuration has resolved (Gradle finalizes them at its first locked resolution) and fails unless they are the committed ones; proved on this tree by `dependencyLocking.getIgnoredDependencies().add(...)` in the app's build file, `getLockMode().set(LockMode.LENIENT)` in an `afterEvaluate`, and `rootProject.allprojects { dependencyLocking { ignoredDependencies.add(...) } }` in a plugin's (`third_party/geolocator_android`), each failing the check; and on every check a canary of throwaway builds proves the assertion still refuses four drifts (LENIENT, a widened ignore set, locking deactivated, a lock read from elsewhere) and passes the committed settings. Maven advisories against the lock are the next change |
| Android Maven modules (2026-12-24, owner request "cover all four") | The modules the release APK packages are those `haven/android/app/gradle.lockfile` locks for `releaseRuntimeClasspath` (the engine, `io.flutter:*`, is left out: the Flutter pin covers it). `scripts/ci/check_maven_advisories.py`, imported by the audit, asks GitHub's advisory database (ecosystem `maven`, reviewed, unwithdrawn) about every module of both trees once: a first pass names the modules without versions, 40 to a query, and each module it returns an advisory for is then asked about alone as `group:name@version`, so each finding is attributed to the module GitHub matched (finding `maven`, keyed like `pub`). Every such answer is judged again with Maven's own version order (a port of maven-artifact 3.9's `ComparableVersion`, checked here against maven-artifact 3.9.11 on about 300,000 pairs of real and generated versions with no difference), and a disagreement is cannot-vouch, as are a failed canary (log4j-core 2.14.1 must hit GHSA-jfh8-c2jp-5v3q and 2.17.1 must not; guava 31.1-android must hit GHSA-7g45-4rm6-3mm3 and 33.4.0-android must not), a malformed lockfile line and any refused or failed query, a 403 or 429 included. The audit also refuses to vouch unless `app/build.gradle.kts` configures locking in one `dependencyLocking` block (`lockMode` STRICT, only `io.flutter:*` ignored) and activates it on `releaseRuntimeClasspath`, and no other mention of locking, in any letter case or getter/setter spelling, appears in any build file that joins the build (`haven/` and `third_party/`, cargokit's plugin script included, and the init scripts the release installs), unless `build_release.sh` runs `build_apk_with_retry.sh` only as `--provision-only`, and unless no release path (`release-build.yml`, `build_release.sh`, that branch, the init scripts `build_release.sh` installs, every such build file) writes the lockfile (`--write-locks`, `--update-locks`, or the Gradle API that sets them). Every tracked `*.lockfile` must be one the audit lists (33 checker, 32 audit and 2 issue-filer self-test cases; 53 mutations, each killed) | New. Requests: the workflow token has 1,000 an hour per repository, so one query per module (about 150) would let a few audits exhaust it; the first pass keeps an audit near ten. The live canaries and GitHub's `affects` matching are proved only on the runners: the advisory API is not reachable from the session that built it |
| iOS native packages (2026-12-24, owner request "cover all four") | Flutter's Swift Package Manager integration resolved `image_cropper`'s one remote Swift package, TOCropViewController, afresh at every iOS build to the newest release its `Package.swift` allows (`from: "3.2.0"`; 3.3.0 at `ed49bd95…` in the launch gate's run 50590032925), and nothing recorded which. Two files now pin it with the same pins, `haven/ios/Runner.xcworkspace/xcshareddata/swiftpm/Package.resolved` and `haven/ios/Runner.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved`, written by hand in Xcode's version-3 format without the `originHash` Xcode adds. `scripts/ci/check_ios_native_pinned.py` runs after build-check's iOS build, the launch gate's candidate and the TestFlight archive, and fails unless both pin the same at HEAD, the copy of each the build left holds those pins by identity, location and revision, and `<SourcePackages>/workspace-state.json` records exactly those checkouts; it refuses any other kind of pin or dependency, a remote binary artifact or prebuilt, and a pod in `Podfile.lock` from anywhere but a path, and cannot vouch (rc 2) when a file it needs is absent (53 self-test cases). `flutter build ios\|ipa` clones into `build/ios/SourcePackages`; the launch gate's own xcodebuild now passes `-clonedSourcePackagesDirPath` there. New G16 in `check_release_launch_gated.sh` holds the TestFlight job, the launch gate and that flag (17 mutations, 113 in all). The iOS launch gate's `flutter pub get` (its build is a release asset) takes `--enforce-lockfile`, and the audit refuses to vouch without it (2 self-test cases); the Android launch gate's build-mode `pub get`, which ships nothing, takes it too | New. A build resolves twice into one checkout directory: flutter_tools' prefetch (`xcodebuild -resolvePackageDependencies`, naming no workspace) against the project's `Package.resolved`, then the build against the workspace's, so both are committed with the same pins and each resolution prefers the same release (SwiftPM's resolver picks a pinned version its requirement still allows; with no `originHash` it resolves afresh, keeping the pins as preferences). Xcode re-resolves without a word when a manifest no longer allows a pin, so the committed files alone prove nothing: the check reads what the build left and checked out. `originHash` is not compared: it hashes the root manifests, whose plugin paths Flutter names with each plugin's version. That Xcode compiles a held-back pin is proved only on CI, by a pull request pinning 3.2.0 in both files. Swift advisories and a newer allowed release are the next change |
| Swift packages (2026-12-24, owner request "cover all four") | The iOS app's one remote Swift package, TOCropViewController (from `image_cropper`), is pinned in `haven/ios/Runner.xcworkspace/xcshareddata/swiftpm/Package.resolved` and, with the same pins, in `haven/ios/Runner.xcodeproj/project.xcworkspace/xcshareddata/swiftpm/Package.resolved`; `scripts/ci/check_swift_packages.py`, imported by the audit, judges each pin once, its findings named by the workspace's file. A tree holding one file without the other, or two whose pins differ in identity, kind, location, revision or version, cannot be vouched for. A reviewed GitHub advisory of ecosystem `swift` (named `github.com/<owner>/<repo>`; both sides lowercased, `.git` dropped) against the pinned version is a finding, `swift`, read through `check_pub_advisories.py`, now given the ecosystem as a parameter, so one fetcher and one range comparison serve both. A release newer than the pin that the requirement of the plugin depending on it allows is a finding, `swift-upstream` (keyed without versions, like `vendored`): the requirement is read from the plugin's iOS `Package.swift` inside the pub.dev archive of the version `haven/pubspec.lock` resolves, refused unless its sha256 is the lockfile's, and the releases are the `x.y.z` / `vx.y.z` tags `git ls-remote --tags` lists. A pin that is not `remoteSourceControl` at a released version, not at an https location, whose version's tag is not its revision, that no plugin in `REQUIRED_BY` needs, or whose requirement is not a released-version range, makes the audit refuse to vouch for the tree under judgement; in a change's base the pins are judged as having no finding. The audit also refuses a tree whose tracked `Package.resolved` files are not the two it lists, and a change's base is read with both (45 module self-test cases, 15 audit cases, 3 issue-filer cases, 4 advisory-module cases, each rule mutation-checked) | New, confirmation D1: a pin without the second finding would keep Haven from a fix that has no advisory yet, and Swift advisory data is thin. The live advisory query is read on the runners only; the requirement, tags and archive check were run live here against image_cropper 14.0.0 and TOCropViewController (3.3.0 passes, 3.2.0 is behind) |
| Guards | Registry: `enforce-elsewhere scripts/ci/dependency_audit.py audit.yml` (mutation-checked: `audit.yml` without the call is rc 2) and `enforce-elsewhere scripts/ci/check_ios_native_pinned.py build-check.yml`; the new self-tests also have their `repo-guards.yml` steps until phase 1b | — |

**What it finds today** (2026-12-19, locally, cargo-audit 0.23.0; the pub database is not readable from this session and is read on the runners): 33 findings, all warnings, none a vulnerability — 9 in `haven-core/Cargo.lock`, 14 in `haven/rust_builder/Cargo.lock` (the lockfile that ships), 3 in `tooling/e2e/local-relay`, 7 in `tooling/soak`. In the shipped lockfile: unmaintained `nostr-relay-pool`, `nostr-relay-builder` (a dev-dependency), `chrono`, `proc-macro-error2`, `zbus_names`, `zvariant`, `zvariant_derive`; unsound `anyhow`, `event-listener`, `lru`, `rustix`, `tokio`; yanked `async-executor` 1.14.0 and `async-utility` 0.3.1. `anyhow`, `event-listener`, `rustix` and `tokio` have compatible fixed releases; `lru`'s fix is a major; the unmaintained crates have none. Until each is resolved the release gate refuses every release — which is the ruling. The reviewed ignores in `audit.toml` (each with a reachability argument there) still apply at the release (owner ruling, 2026-12-20).

**First daily run and the compatible updates** (2026-12-20). The first `audit-daily.yml` run on main (50590089204, by hand after the merge) reported the same 33 findings on the runner — so no pub advisory and no vendored package behind — and opened issues #165–#185: one per distinct finding (16) and one per exception (5). The next change takes every compatible update that clears one, in all four lockfiles that held it: `anyhow` 1.0.105, `event-listener` 5.4.2, `rustix` 1.1.6, `tokio` 1.54.2 (in `rust_builder` by `--precise`: a plain `cargo update -p tokio` keeps `mio` and `socket2` locked and stays on 1.50.0), `async-executor` 1.14.1, `async-utility` 0.3.2, `chacha20` 0.10.2 and `yoke-derive` 0.8.4. That leaves 20 findings, none reachable by a compatible update: unmaintained `nostr-relay-pool` and `nostr-relay-builder` (nostr-sdk 0.44, which MDK's adapter also depends on; the builder only behind the test relay), unsound `lru` (inside nostr-sdk's pool and database; the fix is a major), unmaintained `chrono` (haven-core's own dependency), `proc-macro-error2` (under `hax-lib`) and `zvariant`/`zbus_names`/`zvariant_derive` (the Linux keyring store, in `rust_builder` only). Each needs a migration or an owner ruling, and the release gate refuses every release until then.

**Exceptions** (owner ruling, 2026-12-20). The reviewed ignores are kept, visible and never forgotten:
- **For agents:** CLAUDE.md's "Audit exceptions" line names each one, and the audit refuses to vouch while that line and `audit.toml` disagree.
- **For people:** the daily run keeps one open issue per exception, quoting its reason and lift condition, and closes it when the ignore is deleted.
- **When it can go:** besides the stale-ignore check (an ignore that matches nothing is a finding), mode `full` takes every compatible update (`cargo update`) in a copy of the tracked files, and an ignored advisory that the update clears from a lockfile is a finding, `cargo-ignore-liftable`. Its first run reported one, RUSTSEC-2026-0097 (`rand`): the advisory is fixed from 0.8.6, 0.9.3 and 0.10.1, and the one affected copy left anywhere was `rand` 0.9.2 in `rust_builder`'s lockfile. So the ignore's lift condition already held. This change takes 0.9.5 there (a patch release `tooling/soak` already resolves) and deletes the ignore, leaving five.
- **Periodic review:** each ignore carries `# review-by: YYYY-MM-DD` in its comment block, at most 90 days out (an ignore without a date, or with one further out, is "cannot vouch"). A date that has passed is a finding, `cargo-ignore-review`, so the daily run files it and the release is refused until the reason is re-checked and the date moved. A pull request is not failed by a date passing, since its base has the same finding. The first dates (2027-03-20) followed a re-check on 2026-12-20 of each remaining condition: nothing enables `hpke-rs-libcrux` in the three roots, MDK `fcc85ed` refuses every ciphersuite but the default and signs with k256 only under `cfg(test)`, `check_dalek_avx512_unreachable.sh` (deleted 2026-12-30) passed, and none of the five had a fixed release a compatible update reached. The first to be lifted was RUSTSEC-2026-0620: `curve25519-dalek` 4.1.4 came out on 2026-12-26 and the daily audit reported the ignore as liftable.

**The MDK v0.24.0 migration** (2026-12-24, brought onto the 2026-12-30 main). Of the exceptions main still held, two matched nothing once the migration's lockfiles were in: `instant` (RUSTSEC-2024-0384) left with nostr 0.45, as `nostr-relay-pool` / `nostr-relay-builder` did, and `libcrux-kem` resolves 0.0.10, so their ignores were deleted; `curve25519-dalek` resolves only 5.1.0, so the 4.x line whose RUSTSEC-2026-0620 ignore was lifted above is gone too; RUSTSEC-2026-0387 went with the CI tooling's move to k256 0.14, which left one `crypto-bigint` (0.7) in every lockfile. RUSTSEC-2026-0459, the exception main took on 2026-12-20 (the git-sourced crates row above), matches nothing either: the migration's `libsqlite3-sys` 0.39.1 at `rusqlite@0f1ab73` builds SQLCipher 4.20.0 on SQLite 3.54.1, so its ignore is deleted. Compatible updates cleared `lru` (RUSTSEC-2026-0253, 0.18.5) and the migration's own `faster-hex` 0.10.0 (RUSTSEC-2026-0306, 0.10.1). The migration brings nine `heapless` 0.8 advisories with no compatible fix, ignored by owner ruling (2026-12-20) on the ground that the code is compiled and never called (tracker T-NOSTR-FASTER-HEX). Nothing else was left: main had by then replaced `chrono` with `jiff`, taken `proc-macro-error2` out with the `hax-lib-macros` patch MDK itself carries (tracker T-HAX-MACROS-PATCH), and dropped the Linux keyring store with its `zvariant` / `zbus_names` / `zvariant_derive`.

### 8.6 Phase 4, batch 2 as built: four lanes beside their old workflows (2026-12-26)

`fgs-publish`, `real-gps`, `permission-revocation` and `network-reconnect` ran twice in every run until §8.11: as before in their own workflows, frozen by hash, and as rows of `tooling/e2e/lanes.json`. Chosen because each has one APK, one strfry relay and no oracle, so the row schema needed one new field.

| Item | Built | Differs from Appendix A |
|---|---|---|
| Rows | Each equals its old job: env, target, runner arguments, deadline, emulator options, log directory, failure diagnostics, measured uncapped minutes. `lane.sh --self-test` proves it from the frozen file, eight comparisons a lane, for as long as `check_migrating_lanes_frozen.sh` pins that file: the rendered job's text for the first five, and for the build, the diagnostics and the belt both sides are run under stubs and what they did is compared | Appendix C.6 asks for the argument comparison; the rest is new |
| Build shards | `plan` makes one shard per receive path (`HAVEN_LIVE_SYNC`), its rows sorted by env so that rows of one env are built together. No define is read back from an APK, and that one, carried over, would change what a lane proves without failing it, so no shard holds both. `build` removes `haven/build/app` and `haven/.dart_tool/flutter_build` when the env changes, so nothing compiled from one row's defines can reach the next row's APKs, and keeps cargokit's Rust output, which no define reaches. Flutter 3.50.4 also keys both by the defines; the removal does not rest on that. `plan` refuses a shard whose worst case (a cold build per env, a warm one per further APK, the retry budget) exceeds the Build step's 30-minute cap, which the self-test ties to that number: six APKs of two envs fit, three envs do not. | A.3 sorts by drive length. That spreads the long drives, but the shards only build; what costs build time is an env change |
| Real GPS's coordinates | `lane.sh build` hands every env key the shared builder does not bake itself to it as a define of the same name, so `build-integration-apks.sh` is the lanes' one builder. `build-b3-real-gps-apk.sh` stays for the old workflow only. Its one other define, the tolerance, restates the drive target's default (compared by the self-test) | — |
| Restoring the network | A row field, `restore`, names what a runner killed at its cap may leave behind; `lane.sh restore` undoes it in a step of its own, `if: always()`, between the drive and `finish`. A row whose runner sets airplane mode must name `network` | A.1 put it in `finish`, which does not run on a cancelled job; the old step did |
| Caps | The restore step's minute raises the template's fixed caps from 65 to 66. Drive caps equal the old steps'; each job cap is one minute above the old one (109, 101, 125, 107; clock-skew 111). `android-build.yml`'s caps are unchanged, and the larger shard, three APKs of two envs, takes 26.8 minutes at worst | — |
| Diagnostics | Every adb call of `finish`'s diagnostics is bounded, 30 s each and 240 s together, and `diag.log` names the ones that did not answer. A wedged guest would otherwise hold `finish` to its cap and cost a red lane every capture; half the cap is left to staging and scanning, which took 64 s in a red run | The old steps bounded only the wait for the device, at 60 s; it now has the same 30 s |
| Needles | `run-b3-real-gps.sh` and `run-b5-permission-revocation.sh` seal their needle manifest before they capture anything, as B1, B8 and B9 did. Killed at their cap, they had left the staging scan to seal one without their coordinates and floors. The old workflows run the same scripts | — |

What a lane uploads narrows as clock-skew's did: `*.log` files and the fixed markers, not the whole directory. Permission revocation's relay id files still arrive, since its runner renames each non-empty one to `.log` for the scan; one it had no time to rename, because it was killed, no longer leaves the runner unscanned.

**Guards.** `check_all_jobs_passed.sh` V6 and `check_migrating_lanes_frozen.sh` name the four. The step-timeout, SDK, lane-budget and logscan guards read every row already and needed no edit. `host_needles_tie.rs` ties the B3 coordinate the scanner searches for to the row as well as to the old workflow.

**What adding a lane touches.** `lanes.json`; `PINNED_LANE_IDS`, on purpose: a row lost with its id would otherwise leave no trace; and, since §8.11, its blocks in `tooling/e2e/lanes.pins.txt`. A new runner also needs its `RUNNER_PINS` entry and its `e2e_lane_budget.manifest` unit; a new kind of diagnostic, relay or restore, a case in `lane.sh`; a coordinate of its own, its host needle and tie.

**What goes, or is counted again, when the four old workflows are deleted:**

- `build-b3-real-gps-apk.sh`, with its entry in the Gradle guard's `BUILDERS` and in `check_live_sync_define_declared.sh`, the SDK guard's fixture that names it, and the references in `b3_real_gps_test.dart` and `run-b3-real-gps.sh`.
- `tooling/e2e/expected_drive_skips.txt`'s table of which workflow drives which target.
- Two floors, re-counted by hand: `check_diag_scan_exit_codes.sh`'s `MIN_STEPS` and `check_logscan_wired_everywhere.sh`'s `MIN_CAPTURING_JOBS`.
- `check_wire_oracle_lane_reachable.sh`'s four exemptions, and the workflow half of `host_needles_tie.rs`'s B3 tie.
- In `lane.sh --self-test`, each row's comparison with its old file, replaced by literal pins of its caps, emulator options and drive command, as clock-skew's was. `compare_with_old`, its readers and the reading of the frozen guard's table go with the last old workflow.

**Still owed before the old workflows go** (C.6): five consecutive green main runs of both paths, and a red drill for each lane. The first run (51921336231) passed on every row and measured the build after an env change, taken above as a whole cold build; §8.7 has the arithmetic since.

### 8.7 Phase 4, batch 3 as built: a second relay, the egress guard, several APKs (2026-12-26)

`kp-rotation`, `location-provider-toggle` and `background-catchup` ran beside their old workflows until §8.11, on the terms of §8.6; where two of these sections give different numbers, the later one is current.

| Item | Built | Differs from Appendix A |
|---|---|---|
| Build shards | Still one per receive path, so no new job. The poll shard now holds five APKs of three envs, which §8.6's arithmetic refused because it took an env change as a whole cold build. That run measured it: 75 s against 628 s, since cargokit's Rust output is kept. `plan` charges it 150 s, twice the one sample, and a warm build 64 s (measured 59-64). Worst cases: 21.5 minutes for the poll shard, 18.7 for the live one, under the unchanged 30-minute cap; 15 APKs of one env fit a shard, or seven envs | — |
| Second relay | `infra` `strfry-r2`: the old job's container, port and data directory. Two relay URLs in a row's env must be hermetic loopback ones and differ, which `build-kp-rotation-apk.sh` refused before | A.1 names only the NIP-77 variant, relay-management's |
| Egress guard | `infra` `egress-guard` and `oracles` `egress-report`, each refused without the other. The guard installs inside the drive's command, under its deadline: one that cannot observe fails the drive before the runner starts. The report's code is recorded, and `judge` is red without a recorded 0. The raw capture and its summary are staged on every outcome, scanned for key material by `finish` itself and withheld when that scan does not pass; nothing else of the guard's leaves | A.4 runs the report in `finish`, which a cancelled job skips. It runs, then the removal, in the `always()` step after the drive, whose cap rises from one minute to two; every derived job cap rises by one |
| Several APKs, a second boot | `drive_env` is back, for two names only: `M7_REQUIRE_DECRYPT` and `M7_EMULATOR_OPTIONS`, whose `{emulator_options}` is the row's own. `check_m7_background_delivery_assertion.sh` holds the row to `1` as it holds the old workflow | — |
| Diagnostics | Captured also when an oracle did not pass, as `if: failure()` did. `diag_on_pass` keeps background-catchup's, which its old job captured on every outcome | The field is new |
| Comparison with the old files | Ten a lane: the environment is now the one the drive step sees, and what is uploaded, when the diagnostics are captured, the report and removal, and the relays started and stopped are compared too | — |
| Needles | `run-b6-location-provider-toggle.sh` seals before it captures anything, as §8.6 made B3 and B5 do; the other two did already | — |

**What goes, or is counted again, when the three old workflows are deleted**, beside §8.6's list: `build-kp-rotation-apk.sh` with its guard entries; the workflow half of `check_m7_background_delivery_assertion.sh` and the comparison in `run-m7-background-catchup.sh`'s self-test; their `reaper` line and `KNOWN_UNWIRED_LANES` entries; the workflow named in `app_lifecycle_test.dart`.

**Only CI can show** that the three rows pass on an emulator, that the guard's rules and report work from inside `lane.sh`, and the poll shard's real length.

### 8.8 Phase 4, batch 4 as built: resume, resume-stop, integration, relay-management (2026-12-26)

`resume` and `resume-stop` (the two jobs of `e2e-android-resume.yml` (deleted)), `integration` and `relay-management` ran beside their old workflows until §8.11, on the terms of §8.6.

| Item | Built | Differs from Appendix A |
|---|---|---|
| Build shards | The live receive path now holds 20 different APKs, more than one Build step can take, so `plan` fills a path's shards in env order, each up to the cap, and opens another when the next row would not fit: three shards, one more than before. An APK that two rows share under one env (`resume`, `resume-stop`) is built once and copied. The Dart outputs are cleared before every row that builds, not only when the env changes: the builder gives onboarding a location relay that no row's env shows. `plan` charges a cold build 684 s, each further row's first APK 150 s, each further APK of a row 64 s and the retry budget 180 s. Worst cases: poll 24.4 minutes (five rows of one APK); live 25.8 (relay-management's five, background-catchup's three, fgs-publish's one) and 27.9 (integration's nine, network-reconnect's one, the resume APK), under the unchanged 30-minute cap | A.3 recommends two shards for every lane, with the core lanes still to come |
| Several invocations | `drive` may hold more than one. They share the row's one deadline and run in order, each whatever the earlier ended on, and the drive fails if any did: relay-management's old command, whose second invocation alone has the longer drive bound and a log directory of its own. Refused behind the egress guard | — |
| Onboarding's relays and define | `run-integration-tests.sh` still starts and stops the five plane relays, and `build-integration-apks.sh` still gives that target its location relay | A.1's `strfry-planes` and `defines_extra` are not built: one lane has either, and moving them would change a runner or a builder the old workflow shares |
| `{apk:…}` | May follow its own target and `=`, as two runners take it. A row is refused when it pairs an APK with another target, or builds one no drive names | — |
| Fault relays | `infra` `fault-relays`. `rust-check.yml`'s `e2e-tooling` job, which tests that crate, builds and uploads the binary with its digest as a job output, as `logscan-tooling` does the scanner; `prepare` checks the digest and installs the file where the runner looks. A row that needs it and did not get it is refused before the emulator starts. The runner still starts the processes, afresh for every target, and fails a target whose relays did not all start; teardown stops what a killed runner left | A.3 puts every host tool in one artifact; two jobs cannot write one, so the lane fetches `e2e-host-*` |
| NIP-77 relay | `infra` `strfry-r2-nip77`: the second relay with `strfry-negentropy.conf` | — |
| Diagnostics | Three slices, `foreground-services`, `meminfo` and `top`, and `diag_on_pass` on all four rows, as their old steps ran on every outcome. `diag.log` is written into the row's log directory, not beside it | — |
| Caps | The largest shard artifact is about 2.3 GB (its APKs were 154-201 MB each in run 51921336231), the size of the Gradle set, so a lane's APK fetch has that set's 7 minutes and the shard's upload its 10 (both fetches 11 since 2026-12-29, when a download ran past 7 and 458 others took up to 326 s; every derived job cap rose by four more). Every derived job cap rises by two minutes: 219, 234, 108 and 118 for the four. The last two are below the old jobs' 109 and 144, which held their builds | — |
| Comparison with the old files | The old job is found by the runner it calls, since one file holds two. The APKs' order is compared too | — |

**Not expressible yet:** `nightly` (built since, §8.10).

**What goes, or is counted again, when the three old workflows are deleted**, beside the lists of §8.6 and §8.7: `build-integration-apks.sh`'s `DEFAULT_TARGETS`, with `integration_lane_targets_test.dart`, which holds them to the old drive command; the halves of `run-relay-management.sh`'s and `resume-lane-lib.sh`'s self-tests that read the old files, which move to the rows; their two `reaper` lines and `KNOWN_UNWIRED_LANES` entries.

**Only CI can show** that the four rows pass on an emulator, that the fault relay built in one job runs in another, that the merged fetch lays the tools out as `prepare` reads them, and what the three shards and a 2.3 GB fetch really take.

### 8.9 Phase 4, batch 5 as built: core-poll, core-live, profile-android, profile-android-ui (2026-12-26)

`core-poll` and `core-live` (the two receive paths of the old `e2e-android.yml` (deleted, §8.11)), `profile-android` and `profile-android-ui` (the two Android jobs of `e2e-profile.yml` (deleted, §8.17), whose iOS job stays where it is) ran beside their old workflows until §8.11, on the terms of §8.6. With them every Android lane is a row.

| Item | Built | Differs from Appendix A |
|---|---|---|
| Recorder | `infra` `strfry-gated` and `wire-proxy`. `prepare` starts the proxy with the old routing table and keeps the journal's path and the sentinel for the later steps; `restore` stops it, which flushes the journal, under `always()` | The routing table is one constant in `lane.sh`, not a field: both rows use it whole |
| Sentinel | `lane.sh build` mints one per call, bakes it into the APKs of rows with `wire-proxy` only and writes it into their `build-info.json`; `prepare` refuses a row that needs it and did not get it. An APK built with it is never shared with a row without the recorder | A.1's `apks[].wire_sentinel` is not a field: it follows from `infra`, so the two cannot disagree |
| Oracles | One table, `oracle_cmd`, prints each command; `finish` runs that text and `render` shows it. The four over the journal judge a passed drive alone, as `success()` did; the proxy's own account and the app's egress verdict are taken whatever the drive did. A harness connection id, MLS group ids or an announced count that is missing makes the oracle it feeds 3 at the least, never a dropped argument. Each oracle has 20 s (the four took 3 s together in run 51921336231) | No `--list-oracles`: the guards read the rendering |
| All or none | `plan` refuses `wire-proxy` without all five of `proxy-sidecar`, `wire-journal`, `wire-planes`, `wire-correlation`, `wire-canaries` and the `proxy` profile, any of them without it, `app-egress-gate` without its verdict or without the host guard, and any URL in a row's env, inside a list too, that is not a loopback one | — |
| App's egress gate | Armed after the host guard and before the runner, read back after it whatever it ended on, in the one drive command, the old text | — |
| Logs | `logs` may name files. One the row names must be there and hold something, on every outcome, or `finish` ends 3; containers' logs are read by `finish`, and one that cannot be read leaves no file. The fallback Blossom server's log is reduced to counts before it is a file. All go through the one staging and its scan, on every outcome | The old jobs uploaded on failure only, and with `\|\| true` a log that could not be read was missing in silence |
| Host tools | `e2e-tooling` builds the four binaries it tests (fault relay, wire proxy, plane checker, local Blossom) into one artifact, with one output of `<name>=<sha256>` words; `prepare` checks and installs those the row's infra runs. `HAVEN_E2E_PREBUILT=1` makes the start scripts run them and refuse a missing one, where they otherwise build | §8.8's separate fault-relay output is gone |
| APK argument | `run-single-avd-scenario.sh` takes `<scenario>=<apk>`, so a row names the APK it drives instead of a shared `/tmp/scenario.apk` | — |
| Scan of a killed drive | The endpoints and declaration floors the runner's gate seals with are one function in `logscan-gate.sh`, which the staged scan passes too, so a run whose runner died first is sealed alike | — |
| Build shards | Four, one more than before. Worst cases by `plan`'s arithmetic: poll 26.9 minutes (six rows); live 26.2 (profile-android, profile-android-ui, core-live, relay-management), 19.0 (background-catchup, fgs-publish) and 27.9 (unchanged) | A.3 recommends two |
| Caps | Drive steps 48, 64, 45 and 60, the old ones; jobs 130, 146, 127 and 143, against 141, 157, 118 and 134 | The two profile jobs' caps rise by nine minutes, the template's fixed steps, though they build nothing |
| Guards | `check_wire_oracle_lane_reachable.sh` reads the rendering: the two core rows meet its six links, and `KNOWN_UNWIRED_LANES` names each other row in place of the template's one job | A.5 row 4 |
| Comparison with the old files | Eleven a lane: the oracles, by running the old steps and `run_oracles` under stubs over ten cases (a missing connection id, count, id file or last newline; each code) and comparing every argument and the code; the servers' and the recorder's start and stop with the relays' | — |

**Not expressible yet:** `nightly` (§8.8) and `release_gate` (both built since, §8.10).

**What goes, or is counted again, when the old jobs are deleted**, beside the lists of §8.6 to §8.8:

- `check_ci_verdict.sh`'s two `REQUIRED_JOBS` entries for the Android jobs of `e2e-profile.yml` (deleted, §8.17), and its self-test's fixture that reddens one of them; the two lanes stay (§8.10).
- `e2e-profile.yml` (deleted, §8.17) keeps its iOS job, so it is edited, not deleted: `check_migrating_lanes_frozen.sh` knows a pinned file or a file that is gone, and needs the new hash or a third state.
- What reads the old `e2e-android.yml` (deleted, §8.11) as text: `check_sqlcipher_logger_omitted.sh`'s `STIMULUS_LANES`, `app-egress-gate.sh`'s wiring self-test, `host_needles_tie.rs`'s set of `proxy` workflows, and the privacy manifest's `#workflow=e2e-android.yml` citations (A.5 rows 12, 15 and 16).
- `KNOWN_UNWIRED_LANES`' two Android profile entries, `check_logscan_wired_everywhere.sh`'s and `check_diag_scan_exit_codes.sh`'s floors, and the build halves of `start-wire-proxy.sh` and `start-local-blossom.sh` as far as no iOS lane or local run uses them.
- In `lane.sh --self-test`, `compare_with_old`'s oracle comparison, replaced by literal pins of each oracle's arguments: nothing else holds the floors, the planes and the pools of the core rows to a value.

**Only CI can show** that the four rows pass on an emulator, that the proxy, plane checker and Blossom server built in one job run in another, that the sentinel reaches the journal from an APK built in another job, that the profile rows' files stage and scan clean, and what the four shards really take.

### 8.10 Phase 4, the callers as built: the nightly, the manual live-sync run and the release gate (2026-12-27)

What had to change before an old Android workflow can go. Nothing `ci.yml` runs changes: the double run went on until §8.11.

| Item | Built | Differs from Appendix A and C |
|---|---|---|
| Selection | `lane.sh plan` takes one optional argument: `nightly`, the rows marked so, or a lane id. No argument is every row, which only `ci.yml` asks for. A selection no row answers to, an empty one included, is refused, never an empty matrix. The shards are packed over the selected rows only, so nothing else is built. `lane.sh --self-test` runs each caller's own plan line and compares its lanes and its shards' lanes with a literal, so a lane leaves a run by two edits, as a job did | — |
| Nightly | `e2e-nightly.yml` runs `core-poll`, `integration` and `relay-management`, the three lanes it ran, through `android-build.yml` and the lane workflow. Two shards: 14.4 minutes at worst for `core-poll`, 29.7 for the other two, under the 30-minute cap; the second holds 14 APKs, about 2.5 GB by the 176-185 MB each took in run 52070708418 | The dispatch `filter` input came in phase 6 (§8.16) |
| Manual live-sync run | `e2e-live-sync.yml` (deleted, §8.16) ran the `core-live` row; its iOS job was unchanged. It was kept here, since its replacement, the nightly's `filter`, runs an iOS lane as a one-lane batch, which phase 5 built | — |
| Host tools | Both call `rust-check.yml` with a new group, `lane-tools`: the two jobs that build, test and publish the scanner and the host binaries. With `core` a formatting or lint error in a shipped crate would keep their lanes from running, which it does not do today | A.2 names the core group, which `ci.yml` keeps |
| Release gate | `check_ci_verdict.sh` requires a lane by its leg's own name, `E2E Android Lanes / lane (profile-android)` and `… (profile-android-ui)`: listed exactly once in the push run on main, and passed. No other leg of that job is read. A leg missing, renamed, skipped, cancelled, red or listed twice blocks the release, as does the whole job skipped. The old copies stayed required beside them until §8.11. The two names are in the literal `REQUIRED_JOBS`; the static mode derives them from the manifest's `release_gate` rows, the one `ci.yml` job that calls the lane workflow and the template's job name, and refuses any other shape | A.2 and C.4 give each gate lane a `ci.yml` caller of its own. A leg's name keeps the other lanes out as well, with no job added to `ci.yml` |
| Manifest | `nightly` and `release_gate` are booleans the plan and the gate read, no longer refused | — |

**What the gate inherits.** The lanes need `android-build`, so an APK of any lane that does not build skips them all, and the release waits for a re-run or a fix, as it did for the run's Gradle set.

**Only CI can show** that the two callers' runs pass end to end, and what the nightly's second shard really takes to build and to fetch. Both have `workflow_dispatch`. `check_ci_verdict.sh` was run here over the real job lists of runs 52070708418 (both copies green: passes) and 51973000531 (before the two rows existed: refused). The first is a re-run, whose jobs GitHub mostly answers with a 502 when asked for 100 at a time, so the script now asks for 30.

### 8.11 Phase 4 as finished: the old Android workflows are gone (2026-12-28)

Every Android lane is a row and runs once per run. `ci.yml` has 31 jobs, 12 fewer: the callers of the eleven deleted workflows (two of them of the old `e2e-android.yml`). The lists "what goes, or is counted again" of §8.6 to §8.9 are done, and what they missed is marked below. The lane workflow then took the name of the first of them, in a change of its own ("The rename" below); so `e2e-android.yml` is a deleted file in every record of the time before, and the manifest-driven workflow in every other text.

| Gone | In its place |
|---|---|
| The old `e2e-android.yml`, `e2e-android-resume.yml`, `e2e-background-catchup.yml`, `e2e-fgs-publish.yml`, `e2e-integration.yml`, `e2e-kp-rotation.yml`, `e2e-location-provider-toggle.yml`, `e2e-network-reconnect.yml`, `e2e-permission-revocation.yml`, `e2e-real-gps.yml`, `e2e-relay-management.yml` (deleted) | the 13 rows of those names (the old `e2e-android.yml` was `core-poll` and `core-live`) |
| The two Android jobs of `e2e-profile.yml` (deleted, §8.17) | `profile-android`, `profile-android-ui`. Its iOS job stayed; with no Android job beside it, its caller joins §8.3's iOS tier and needs neither `gradle-deps` nor `relay-image` |
| `lane.sh --self-test`'s comparison with the old files | `tooling/e2e/lanes.pins.txt`: per row, the literal caps, uncapped minutes, emulator options and drive command, step environment, build calls, oracle arguments over ten cases, relays and servers, diagnostics and when, belt, uploads. Written from the old files while they existed: what the comparison read from them (176 values) was dumped and equals the pins but for the differences it had always allowed (each job cap, the relay image's variable at the drive step, the scenario APK's path, real GPS's tolerance define). It must name exactly the manifest's rows |
| `check_migrating_lanes_frozen.sh`'s Android rows | The guard stays for phase 5: it holds each old iOS workflow, and every lane of a batch to one, and names no Android row any more. F1 and F2 (each old file unchanged, or gone) have no Android subject. F3 (every row accounted for) is the pins file's rule and V6's there. F3 also refused a new row whose runner another workflow ran; nothing refuses that for an Android row now: it would be duplicate work, not lost coverage. `e2e-profile.yml` (deleted, §8.17) needs no third state: its iOS lane is pinned at the file's new hash. The comments edited in three other old iOS workflows, which named deleted files, take new pins too; no step of theirs changed |
| `build-b3-real-gps-apk.sh`, `build-kp-rotation-apk.sh`, `build-integration-apks.sh`'s `DEFAULT_TARGETS` | `lane.sh build`, from the row's env. What they refused, `plan` refuses (a relay URL that is not loopback, two that are equal, an unset `HAVEN_LIVE_SYNC`), or `run-b3-real-gps.sh` (a malformed coordinate) |
| `check_ci_verdict.sh`'s two old Android entries | 18 required jobs. The fixture that reddened one now reddens the iOS profile job, and a new one judges a run whose gate lanes were skipped whole |

**Guards that read an old file as text, and read the rows now:** `check_sqlcipher_logger_omitted.sh`, `check_m7_background_delivery_assertion.sh`, `app-egress-gate.sh`, `run-m7-background-catchup.sh`, `resume-lane-lib.sh`, `run-relay-management.sh`, `host_needles_tie.rs`, `integration_lane_targets_test.dart`, `app_lifecycle_test.dart`. Privacy rule 6 reads `#workflow=` files through `lane_render.sh`, and its citations name the lane workflow; `render` shows the diagnostics scan too, and refuses a template whose `prepare`, `drive`, `restore`, `finish` or `judge` line is not exact, so no step swallows its code, or whose `strategy` is not exactly the planned matrix, so no leg goes missing. A guard that finds no template, or a rendering with no lane, is red, so the rename cannot leave one checking nothing. New, on no list: `drive-log-lib.sh --check-manifest` found a scenario's Android runner only in the old workflows, so once they were gone it would have stopped holding `run-single-avd-scenario.sh` to the scenarios' end markers, and stayed green; it reads the rendering now.

**Floors, counted again by hand.** `check_logscan_wired_everywhere.sh`'s `MIN_CAPTURING_JOBS` was 21 of 40 capturing jobs, the six iOS batches among them. The 14 that left are rows, which its rule (k) holds; 40 − 14 = 26, and the floor is that count, tighter than the four fifths of the count the old one was set by (20). `check_diag_scan_exit_codes.sh`'s `MIN_STEPS` was 6, the six Android scenario workflows' diagnostics steps; 6 − 6 = 0, so the constant goes, and `lane.sh --self-test` holds `finish`'s codes. `check_wire_oracle_lane_reachable.sh` loses the 13 old jobs' exemptions, and `e2e_lane_budget.manifest` three `reaper` lines whose rows had their own.

**The red drill (C.6, part 3).** Two throwaway commits on main 76d0000f, never merged and never a pull request: run 52160832872 broke all 15 lanes, run 52160834942 the two core lanes a second way, since a failed drive skips the wire oracles on both paths. In every lane the old job and the row's job were red for the same planted reason, with the predicted codes. M is a broken promise or marker, N a planted coordinate, K a forbidden kind on the wire, R a cut or removed capture, B a missing oracle binary or scanner.

| Lane | Planted | Red on both paths |
|---|---|---|
| fgs-publish | M N | the platform location request; the diagnostics' scan |
| real-gps | M R | the peer's decrypt marker; the relay log's floor |
| permission-revocation | M N | the refused-fix marker; the diagnostics' scan |
| network-reconnect | M R | the network change that re-dialled nothing; the relay log's floor |
| kp-rotation | M R | the peer's decrypt marker; both relay logs' floor |
| location-provider-toggle | M R | the missing banner; the egress report that could not see |
| background-catchup | M B | the sweep marker; the missing scanner |
| resume | M N | the notice never posted; the diagnostics' scan |
| resume-stop | M R | the Stop never latched; the drive log's floor |
| integration | M R | the failed target by name; its empty relay log |
| relay-management | B | the missing fault relay |
| core-poll | K B N, then M N | kind 10063 on the wire, the missing plane checker, the scan; then the scenario's end marker and the scan |
| core-live | R, then K B N | the wire oracles' floors over a cut journal; then as core-poll |
| profile-android | M N | the scenario's end marker; the diagnostics' scan |
| profile-android-ui | M R | the photo rounds that do not add up; the egress report that could not see |

`judge`'s word was `product` for 13, `unproven` for core-live (first run) and `harness` for profile-android-ui. The paths differ in four ways, none of which lets the new one pass what the old one refused: (1) a relay container that is gone is red on the new path only, since the old one wrote `docker logs`' error into the capture and passed it; (2) a red egress report or proxy account no longer skips the wire oracles; (3) the class word reads `product` when the drive failed too, whatever instrument was missing, and the step is red either way; (4) the egress report's code reddens `Restore` and `Judge`, not `Finish`. One gap both paths share is not fixed here: a sink class's line floor sums its files, so one of several relay logs cut short still passes.

**The argv diff (C.6, part 2)**, taken once more on this change merged with main 27582cbd, in a throwaway tree that held the old files again (27582cbd's; clock-skew's, deleted before, as its last version stood). All 16 rows were compared, clock-skew's again too:

- *Drive, oracles, build.* Main's own comparison (`lane.sh --self-test` there) of eleven things a lane — the environment, the emulator options and drive command, the caps, the uncapped minutes, the uploads, the build, the diagnostics and when, what runs under `always()` after the drive, the relays, and the oracles with their arguments and codes — finds all 176 equal but for the differences it has always allowed.
- *Scan calls*, which nothing had recorded. A runner's own scans are one script on both paths, given the environment and arguments just compared. The one scan an old workflow made in its own steps was run from its text, and `lane.sh`'s two (the diagnostics', and the staged upload's) through its own functions, each with the scan wrapper or the scanner replaced by one that records its arguments. The old calls name 37 class-and-file pairs over the 16 lanes; each is in the new calls under the same class, with the same needle directory. For the four rows that upload single files (core and profile) the staged scan also reads the logcat and drive captures, which the old call did not name. None of these calls sets a line floor or a file count, so the scanner's own floors and the sealed ones hold on both paths.

**Five consecutive green main runs with both paths (C.6, part 1).** Each is a push run of main at its first attempt; the runs between them were cancelled by a newer push:

| Main run | Commit | Result |
|---|---|---|
| 52138804746 | 76d0000f | green, both paths |
| 52181999995 | f1cb3393 | green, both paths |
| 52219993693 | 411600d7 | green, both paths |
| 52340883683 | 318726d3 | green, both paths |
| 52411703706 | 27582cbd | green, both paths |

**The rename (2026-12-29).** The lane workflow left its temporary name for `e2e-android.yml`, and what names the file followed: its three callers, `lane_render.sh`, `lane.sh`, the guards' constants and exemptions, the 14 `#workflow=` citations with their fixtures, comments and documents. Nothing any run does changed.

- *The names a run shows stay*: the file is renamed, not the job. A release reads its required jobs from the main run of the tagged commit by their display names, `E2E Android Lanes / lane (<id>)` (§8.10), so another name would refuse every commit whose run used this one. The job key `e2e-android-lanes` in the callers stays with it.
- *Records of the old file say so.* `e2e-android.yml` names two files over time, so each record of the first is marked: here, in the hardening backlog, in the rollout plan and in the manifest's measured minutes. Where an appendix says what a lane does "today", with a job or a line number, it means the old files. `check_logscan_wired_everywhere.sh`'s self-test had an invented lane in a file of that name, which its rule for the lane workflow would now have judged; the invented file has another name.
- *C.4's guard* is `check_workflow_names_exist.sh`, on the registry like any other. A `<name>.yml` in tracked text is a workflow, another tracked file's name, or followed by `(deleted…`; it found 33 unmarked names, all history, which are marked now. In scripts it reads comments only, since their self-tests invent names. It cannot see a name that has passed to another file, which is why the records above were read by hand.

**Only CI can show** that `ci.yml` without the old callers runs through, that the iOS profile job starts from its new needs, and that a release gate over such a run reads its 18 jobs.

### 8.12 Phase 5, step 1 as built: the iOS batch runner and `ios-core` (2026-12-28)

One macOS job builds the app once, boots one simulator and drives three lanes on it: `ios-core-poll`, `ios-bg-mirror`, `ios-core-live`. The old jobs, `e2e-ios` and `e2e-ios-live-sync`, ran beside it, unchanged, until §8.17. The batch gates no release.

| Item | Built | Differs from Appendix B, and why |
|---|---|---|
| Rows | `ios_batches` in `tooling/e2e/lanes.json`: a batch is an id and up to three lanes; a lane is its scenario, its defines, the servers it talks to, its attempt minutes and, for a transcript of the reporter's skeleton alone, its `drive` floor. Step caps, scan profile and oracles follow from those. The ids are pinned a second time, `PINNED_IOS_LANE_IDS` (V6). A new lane is a row and its id there | A.1 has one list with a `platform` field. `lane.sh` and V6 hold every row of `.lanes` to Android's rules (APKs, an image, a deadline), so the iOS rows have a list of their own in the same file |
| Workflow | `e2e-ios.yml` (then under a temporary name, §8.17): setup, tools, `configure`, boot, `prebuild`, then three fixed slots of three steps (attempt under `nick-fields/retry`, stop, finish), upload, needle discard, `Batch verdict` | B.3's `finish` stops the servers after the oracles. The recorder writes its account of itself when it stops, and an oracle reads it, so the stop comes first, as in the old job; it is a step of its own because every guard wants it under `always()`. B.3 builds the app before the boot; here the boot comes first, so that the host settles before the first launch (below), and a lane runs only if the build succeeded |
| Runner | `tooling/e2e/ci/ios-batch.sh`: `plan`, `configure`, `prebuild`, `attempt`, `stop`, `finish`, `verdict`, `render`. The oracles moved from `lane.sh` to `wire-oracles-lib.sh`, one text for both platforms | — |
| Reset | Before a lane's first attempt, once: first the job's checkpoint (`ios_sim_checkpoint`), which boots a dead simulator again, since no app of the lane has run (if it does not boot, the lane is `infra` and nothing is driven); then no `flutter` or `xcodebuild` of a killed attempt left, ports closed, the last lane's logs, journal and needles gone, app and container gone (the simulator's own list is asked), keychain, permissions, location, state Booted. Each step prints one line: done, refused (with the code), or could not tell. Any step not done: nothing is driven, the lane is `unproven` and red, and the retry step's second attempt refuses too. The next lane resets again for itself | `simctl privacy … reset all` names no app, which was meant as the wider reset. It is not one: on Xcode 27 it leaves every app's location answer, and Haven's goes with the uninstall (§8.13). For `ios-core`, whose lanes grant nothing, that changes nothing. The host half is new: B.1 lists the shared paths, and this proves them gone |
| A lane's logs | `finish` ends and removes the app, collects the simulator's log from the lane's start instant and exports it, and refuses an export that is empty or holds an earlier line; a read that fails, or is cut off when the three have used their 360 s, makes the lane `unproven`, though what there is of it is still scanned and kept; scans what it staged; a leak leaves only a notice to upload, and so do logs that could not be searched for identifiers (§8.13); then `ios_sim_lane_boundary` boots a lost simulator again for the next lane, and charges the loss to this one only if it ran an app | The boundary has 7 fixtures, not 4. The collection takes `--start`, which B.1 left open: the third lane ends hours after the boot, and an archive of all of it could outlast the bound. In the old jobs all three reads took a median of 80–103 s and at most 200 (11 main runs each) over about half an hour of log; a lane's window is shorter |
| Caps | 10 (scanner) + 10 (relay and recorder) + 10 (`configure`) + 15 (boot) + 35 (`prebuild`) for setup, 205 for the drives, 3 × (2 + 20) for stop and finish: 351, and 5.4 without a cap: 357, just under GitHub's 360 | B.1(vi) has 325, an estimate made without the stop steps and with one shorter pass per lane; `finish`'s own bounds add up to 19.5 minutes with every one of them used (3 × 30 s for the app, 6 × 60 s for the oracles and the summary, 360 s for the log, 300 s to boot again, 60 s for the scan), and the self-test holds that sum below the cap |
| Old and new compared | `ios-batch.sh --self-test` runs each old step of `e2e-ios.yml` (deleted, §8.17) and the new lane under the same stubs and compares the whole environment each drive starts with (the job's, what every step before it leaves in `GITHUB_ENV`, each run under the stubs, and the step's own) and the actions before it, the servers and the drive, caps, every oracle's arguments, the two log queries, the scan's sinks by class and the uploaded files | — |
| Freeze | `check_migrating_lanes_frozen.sh` pins `e2e-ios.yml` (deleted, §8.17) for the three lanes | — |

**What the mirror lane does differently.** It runs once a run, not twice (B.1(i)). It has no recorder, so its logs are scanned with the host's needles alone; the old job scanned them with the core lane's too, and here nothing of that lane is left for them to find. Its transcript is no longer read beside the core lane's, so it carries its own floor of 4 lines, as the real-GPS, auth-tier and background-publish lanes do. And the target now loads the Rust library: the scan requires a line of Haven's Rust and of its Swift in each lane's window of the simulator's log, and the old job's window had them from the core drive.

**What a batch shares, and what it costs meanwhile.** The poll and the live-sync lane compile different defines, and `flutter test` builds for its own target each time, so no lane reuses another's app. The three share one setup, one build of the tools, one cold build and one boot; each still pays its own incremental rebuild. Estimates from the medians of §3.1's second measurement: the batch takes 65–80 macOS-minutes; beside the two old jobs it adds that to every run, 15–18 % on 447. Once they go (93.5 minutes), a run is 14–28 minutes shorter: 22–25 for the shared part and 4–7 for the second mirror run, less the resets and the servers' own build. It has no cargo cache: the old job's cannot be read under another job's name, a hit saves 90 s, and the store is over its size (measured for all batches in §8.15).

**Guards (B.6).** `lane_render.sh` renders both templates, one job per batch, each slot's environment, commands, caps, oracles and scan written in, and fails when the workflow is missing or renders no batch. `render` refuses the workflow unless everything from the first slot on is exactly the text it knows, so a `||`, a `continue-on-error`, a weaker `if:` or another upload path is red. The rendering is what `check_e2e_step_timeout_ordering.sh`, `check_e2e_lane_budget.sh`, `check_wire_oracle_lane_reachable.sh` and `check_logscan_wired_everywhere.sh` judge; the last has a rule for it, (l): every drive is followed by the scan of its own lane before the next one starts. `HAVEN_LIVE_SYNC` is required in every row. The six `#workflow=e2e-ios.yml` (deleted, §8.17) citations and the SQLCipher stimulus check stayed on the old file until §8.17.

**A launch that never comes up.** On these Macs the app's first launch sometimes hangs. The lead is a host still overloaded after the simulator's boot (drills on the launch gate, 2026-12-28: a 1-minute load of 300 to 700 for 11 to 20 minutes; with a peak above 400, 8 of 42 launches took 150 s or more, one of which failed; at or below it, none of 90). `simctl install` is not the cause: the installer ends the app before that command returns. So the batch builds the app between the boot and the first lane: about 16 minutes, and that lane's own rebuild, about 5 more, before its launch. The price is a cold build beside a running simulator, against a median of 15 to 16 minutes before a boot: 17 to 22.4 minutes in the first four batches built for arm64 alone (the cap is 35), and for both architectures 26.6 in the first run below and 34.7 in `ios-profile`'s, whose cap is 55 (§8.14); the first run is below; whether the first lane still meets a busy host takes more of them. Such a hang reads as the launch stall the runner admits, whose one retry is the old one.

**Xcode slow to answer after a boot.** Flutter gives Xcode's build settings query 60 s and one more try, and on a host that has just booted a simulator that can be too little: 59 of 258 first builds after a boot spent more than 60 s before Xcode's build step, and one job (161464269967) lost both tries. A build straight after the boot is the worst moment, and here it would cost three lanes. So `boot-ios-sim.sh` ended by asking the same question with more time, 120 s for each and 415 s in all, until an answer took at most 45 s; without one it warned, and the job went on (`docs/E2E_TROUBLESHOOTING.md` failure mode 36). It was one place for every iOS lane, the old ones included, and spent the boot step's cap, no attempt's. It was no retry: nothing had been built or tested when it asked. The question needs a configured project, and Flutter's configuring pass asks it too, under Flutter's limit; so the batch configures before the boot (`configure`), where that query took at most 22 s, and the old jobs already did. **Since 2026-12-29 a batch does not wait and does not need to:** two of 45 jobs lost both tries right after answers of 14 and 16 s, an old job's `flutter test` (162287550220) and a batch's cold `flutter build` (162287550172), and nothing the wait sees told them from those that passed. So a batch makes its cold build with `xcodebuild` itself, under the step's cap alone and with Flutter's arguments (`prebuild-ios-app.sh --build-only`), and Flutter asks next in the first lane, after a whole build, where it took at most 48 s in 220 jobs. The wait went with the old jobs (§8.17), and so did building the whole app in one call of that script: nothing else used either. Not chosen: waiting for the load to fall (11 to 20 minutes, and time alone did not shorten the first answer), or building the tools between the boot and the first query (the same few minutes that did not help).

**The first run** (run 52233607283, 2026-12-28; every lane green at its first attempt, and both old jobs with it). The job took 61 minutes: 9 to the end of the boot step, 26.6 for the cold build beside the booted simulator, then 9.8, 4.6 and 11 for the three lanes, `finish` included. Xcode's own part of that cold build was 22.4 minutes, against 12.4 to 16.1 in the eight single jobs that built before their boot. The first lane got part of it back: its own build ended 3.7 minutes after its drive started, against 9.3 in the old poll job. The two old jobs took 48 and 50 minutes in the same run.

| Asked of a Mac | Answer |
|---|---|
| How long Xcode takes to answer straight after a boot | Nine jobs of that run asked. The first ask took 31, 50, 81, 82, 88 and 100 s, and in three jobs it was cut off at its 120 s; those got theirs at the second ask, after 35, 57 and 65 s |
| Whether the next ask is quick with no build between | Yes: 6, 10, 12, 13, 15, 25 and 25 s in the seven jobs that asked again after an answer above 45 s |
| What the wait costs | 31 to 207 s in the eight single jobs, 122 on average; 87 in the batch, which no longer waits. It makes the failure rarer and does not rule it out (`docs/E2E_TROUBLESHOOTING.md` failure mode 36) |
| The `reset:` lines on Xcode 27 | All that prove something were `done` before each of the three lanes: the list of apps, the keychain, the permissions without an app, the location, the ports, the processes, the files. For the permissions that said only that `simctl` exited 0, which it does without clearing a location answer (§8.13). Ending Haven and Settings was refused with exit 3 each time, as for an app that is not running |
| The simulator's log | `log collect` takes `--start`, and both `log show` commands exit 0. Each lane's window met the `ios` sink's floor and its Rust and Swift lines, the mirror's too. The unfiltered export reached its 64 MiB cap in every lane, as in the old jobs |
| Numeric caps from an output | The retry action read the planned `timeout_minutes` |

**Only CI can still show** that `log show --start` cuts the window to the second (the unfiltered export is cut at its cap, so its first line is hours of output later than the start, and the filtered one has no line of an app that was not running yet); that a planned step cap really ends a step (none was reached); how a batch reads when a lane is red or a simulator is lost; and whether the times above are typical, since one run is one sample.

**Not in this step:** `ios-location` (§8.13), `ios-profile` and the background-publish legs (§8.14), `ios-build` (§8.15), E1 and E2, the ledger file, and parity's red drill.

### 8.13 Phase 5, step 2 as built: `ios-location` (2026-12-28)

The second batch, on the runner of §8.12: `ios-auth-tier` (B7), then `ios-real-gps` (B4), in the job `e2e-ios-location`. The old jobs, `e2e-ios-auth-tier` and `e2e-ios-real-gps`, ran beside it, unchanged, until §8.17. It gates no release.

| Item | Built | Differs from Appendix B or §8.12, and why |
|---|---|---|
| Rows | Three fields changed. `servers` says what a lane talks to: `none`, `relay` (one plain relay) or `recorder` (both relays and the recorder); it replaces the yes or no of `recorder`. `runner` names a lane's own script, which takes the simulator alone, prepares it (grant, simulated location) and calls the shared `run-ios-sim-scenario.sh`. `logs` names the transcripts that script keeps, which are staged, scanned as `drive`, and gone before the next lane | B7 and B4 need one plain relay and no recorder, which a yes or no cannot say. `plan` refuses a runner whose own scenario is not the row's |
| Order | B7 first: the cold build is made for its target, as in its old job. B4's target is built warm by its own drive | — |
| Not determined at the start | Every lane's reset, in both batches, now proves it by reading the store of the simulator's location daemon, since `simctl` can grant and reset a permission but not tell one. Maps is granted location first, and the store has to show it; then Maps' is reset by name, and neither Maps nor Haven may have an answer left. Haven's goes with its uninstall, a few steps before. A reset that names no app exits 0 and leaves every location answer, although `simctl`'s help calls the name optional (run 52276149342). A store that is missing, moved or written differently, a grant that does not show, or a reset that exits 0 and did nothing: the lane is not driven, and a `reset:` line says which | B.1(iii) asks for an assertion that the second lane starts there. An empty answer alone would not be one: a store that can no longer be read has none either, hence the grant to Maps |
| The simulated location | `simctl` offers no way to ask which location is set, so the reset can show only that `location … clear` exited 0. The rest is order: `plan` refuses a batch in which a lane whose runner sets a location is followed by another, so no lane can meet one. The self-test pins which scripts set one: B4's and background publish's | A proof by reading it back is not possible; this one needs none. B4 also compares its first fix with its own coordinate, so a leftover from anywhere else is red there |
| The simulator's re-boot | `attempt` spends the lane's first checkpoint before the reset. A lane with a `runner` gets another once the reset is proven, because its runner builds on the host first and asks again before it installs: a simulator that died beside that build has run no app of the lane, and is booted again as in the old job. If it does not boot, the lane is `infra`, not charged with a loss. One that dies after the lane's app ran is still lost. `plan` refuses a runner that does not ask | So a lane can boot twice, before its reset and after its build, 10 minutes at worst. The attempts took 17 and 15.5 minutes of their 45 and 35, whose cold-build share is spare since the pre-build |
| A runner's refusal | `harness` for a lane's own runner too: those record a verdict for every failure, exit 2 included, and it read as `product` | — |
| Caps | 80 for setup as in §8.12, 95 + 75 for the drives, 3 × (2 + 20) for stop and finish (the unused slot counts), and 5.4 without a cap: 322 | B.1(vi) has 270, made without the stop steps and with one shorter pass per lane. The attempts keep the old 45 and 35 minutes |
| Old and new compared | §8.12's comparison, for each lane against its own old workflow, plus: every script the old job runs is one the batch's job runs | — |
| Guards | (l) of `check_logscan_wired_everywhere.sh` sees any `run-….sh` as a drive, not the shared one alone. The tie of B4's coordinate to its needle reads the new row as well | — |

**What the lanes do differently.** The needles are rotated once, as in the old jobs, and by each lane's reset; only a lane behind the recorder also rotates them with every attempt, since its needles are each drive's own. So a second attempt that is killed before it seals leaves the first one's manifest, which holds the same constants, and the scan still has its needles. If no manifest is left, as after a launch stall behind the recorder, the old jobs upload logs checked for key material alone. A batch, `ios-core` too, seals in `finish` what the test declared, or else the constants of `host-needles.sh` and the lane's own coordinate, and scans the logs with that. They are kept if clean; the lane is red all the same. If that seal fails, or the scan does not finish, a notice (`NOT_SCANNED.txt`) is uploaded in their place. What is not searched for by value, in either, is what the test minted in an earlier attempt behind the recorder: the simulator's log covers every attempt and the needles only the last one, so for those lines there are the constants and the structural rules. Neither has a cargo cache (§8.12). B4 no longer starts on a simulator that has run nothing: it follows B7, on what the reset leaves.

**Minutes.** The batch took 64.6 minutes in its first whole run (52285499371): 34 to the first lane, 17 for B7 and 12 for B4, `finish` included. The old jobs took 33.7 (B4) and 43.6 (B7) built for arm64 alone (run 52279786734), 46.7 and 45.6 before that (52233607283). Beside them the batch is added to every run; once they go, a run is about 13 macOS-minutes shorter. These are single runs.

**Goes with the old workflows (done, §8.17):** their two rows in `compare_with_old_jobs` and in the freeze; their lines in `KNOWN_UNWIRED_LANES` and `e2e_lane_budget.manifest`; the workflow named for each in `app_lifecycle_test.dart`, which reads there that the engine is compiled out and must then read it from the row.

**What three runs on a Mac showed** (Xcode 27). In run 52270990193 the batch granted Maps location and saw it in the store at once, but `privacy … reset all` without an app left it there for the 10 s allowed, so the proof refused both lanes and drove neither. Run 52276149342 then read the store after each command, up to 37 s, all of them exiting 0:

| Command | Location answers in the store |
|---|---|
| `privacy … reset all` or `reset location`, no app named | all stay, a test app's and Maps' |
| the same with an app's id | that app's is gone at once |
| `uninstall` | that app's is gone at once, and stays gone after a reinstall |

A fresh simulator's store holds no location answer, and the file survives all of these. The reset now names Maps, and the self-test's `xcrun` behaves as in the table; with the old reset it is red.

Run 52285499371 drove the batch with the new reset, alone on one Mac: the reset was proven before both lanes, and B7, then B4, passed at the first attempt. A small app that prints its own `authorizationStatus` then agreed with the store: While Using and Always after the grants, not determined after a reset by name and after an uninstall and reinstall. After the reset that names no app it printed no status, so for that one there is the store alone.

**Still open:** what `reset all` does to permissions other than location. If the store moves or changes its form, every lane of both batches is red and undriven, and names it; that is the instrument's fault and no lane's.

**Not in this step:** `ios-profile` and the background-publish legs (§8.14), `ios-build` (§8.15), E1 and E2, the ledger file, and parity's red drill.

### 8.14 Phase 5, step 3 as built: `ios-profile` and the background-publish legs (2026-12-28)

The last simulator lanes, on the runner of §8.12, one lane to a batch: `ios-profile` (the public profile and its photo) and `ios-bgp-when-in-use-live-sync`, `ios-bgp-always-live-sync` and `ios-bgp-when-in-use-poll`. `e2e_profile_ios` and `e2e-ios-background-publish` ran beside them, unchanged, until §8.17. None of the four gated a release until then: a release required `E2E Public Profile (iOS) / e2e_profile_ios` (`check_ci_verdict.sh`), and that name moved to the profile batch in the change that deleted the old lane.

They stay four jobs. The profile lane is alone because a release will require it, so no other lane may hold it up. A background-publish leg may take two attempts of 70 minutes, and two such legs in one job are over GitHub's 360 (B.1(vi)). So these batches share no build and no boot: what they bring is one mechanism to maintain instead of three, not minutes.

| Item | Built | Differs from Appendix B or §8.12, and why |
|---|---|---|
| The profile lane's servers | `servers: profile`: the relay, the three relays of the profile pool and both Blossom servers, with the old command's arguments, control ports included. The reset proves all their ports closed and their logs gone; `finish` stages, scans and uploads each log by name | The old scan listed whichever profile relays had left a log. One that is missing here is a file the scan cannot read, so the lane is not a pass |
| Two architectures | `two_archs: true` on the batch. `plan` leaves `FLUTTER_XCODE_ARCHS=arm64` in the job's environment for every batch but that one, before anything is built; `prebuild` ends with the old job's `lipo` check, word for word. `check_ios_simulator_arch.sh` holds the batch to B.7's rules, and every other batch to arm64 | The variable stood in the workflow's own `env:`, which cannot leave it out for one batch; an empty value would reach Xcode as `ARCHS=` |
| Order | `configure`, boot, `prebuild`, as in every batch. So the first build after the boot is Xcode's own, and Flutter's query comes after a whole build (§8.12); `render` refuses another order | Both old jobs build before the boot, and the first build after it is their drive's own. For the profile batch this costs most: its cold build took 34.7 minutes beside the simulator, and the order stays (§8.12) |
| Built servers | A verb, `servers`, builds the relay and the recorder, and Blossom for the batch that has it, outside the attempt, as the old jobs do | — |
| The system's lines about the app | `lifecycle_log: true`: the old jobs' third query (every other process that names the app), cut to its last 16 MiB, scanned under `ios` and kept. It may be empty, and then says so in the old job's words; a line from before the lane makes the lane `unproven`, as in the other two | — |
| Time to read the log | A lane with no recorder has the time its oracles would have had as well: 720 s in all. `finish`'s bounds still add up to 19.5 minutes under its cap of 20 | The old legs took a median of 3.1 to 3.7 minutes to read the log and up to 7.5 (25 runs each), more than the 360 s of a lane with oracles |
| The simulator's re-boot | `run-ios-bg-publish.sh` builds and then asks for the simulator before it installs, so its lanes get the fresh checkpoint of §8.13 | A leg can boot twice, 10 minutes at worst, where check 15 of `check_ios_background_publish.sh` prices one in an attempt's 27 minutes around its drive. Those still hold 15 for a cold build, which the attempt no longer makes |
| Caps | Setup 80 as in §8.12, and 100 for the profile batch: `plan` gives a batch of two architectures 55 minutes for its cold build, not 35 (`prebuild_cap_of`). Profile: 65 for the drive, 66 for stop and finish, 5.4 without a cap: 237. Background publish: 145 or, on the poll path, 139, the same 66 and 5.4: 297 and 291. The self-test holds every job's cap to that sum, and each cold build's cap to half as long again as the slowest measured. Attempts keep the old 30, 70 and 67 minutes | B.2 has 135 and 230/230/224, the old jobs' own, which had no cap on their diagnostics or on the servers' build |
| Old and new compared | §8.12's comparison, for one job of `e2e-profile.yml` (deleted, §8.17) and for each leg of the old matrix, plus: the legs are exactly the lanes; the old jobs' own collection and scan steps are now run under the stubs, not read, so a sink list built in a loop is compared as well; the sizes the log is cut to; and the architecture check | — |
| Who runs them | `ci.yml`, in every run, like the first two: after the static checks and the analyzer, and in `verdict` | — |

**The background-publish verdicts** (`holds`, `leak`, `relaunched`, `unproven`) are reached inside the attempt, by `run-ios-bg-publish.sh`: it owns the wire probe that outlives the app, and waits for it, before it returns. The runner's `stop` and `finish` come after, so the relay is up for as long as the probe reads it, and nothing of the runner's touches the simulator before the verdict stands. The self-test compares the command and the environment that runner is given with the old leg's. What changes is around it:

- The simulator is reset inside the first attempt, before the runner starts, which took 12 to 15 s before each lane of `ios-core`'s first run.
- `finish` ends and removes the app before it reads the log. So the system's lines may end with that; a line about the app that is later than the runner's verdict is the runner's doing.
- A leg whose P3 is `unproven` is red as `product`, not as `unproven`: its script records every failure of its own as final (`genuine`), and the runner reads that. The leg's log says `P3 has NO verdict` and why; the word in the table only says where to look.

**What else the lanes do differently.** There is no cargo cache (§8.12). When no attempt sealed needles, `finish` seals the constants and the logs are kept if they are clean, the lane red all the same (§8.13); the self-test holds what that seal exempts, the three profile relays and both Blossom servers too, to what the lane's own runner exempts. Location is the only permission any of the four is given, by `simctl privacy … grant`, and the old jobs give no other; so it does not matter here that nobody has measured what `reset all` does to the rest, and each has its simulator to itself.

**Guards.** Checks 15 and 18 of `check_ios_background_publish.sh` (every leg's attempt outlasts its drive's own timeout by what surrounds it; a poll leg exists and runs under While Using) read the old matrix; check 20 holds the lanes of the manifest to both (since §8.17 they read nothing else).

**Minutes.** The old profile job took a median of 38.9 minutes (at most 48.1) and the legs 53.9, 54.0 and 55.5 (at most 65.9), 25 green jobs each. In their first run on a Mac (52298948447) the profile batch took 58.3 minutes, 34.7 of them for the cold build, the only one still for two architectures, and the leg `when-in-use-live-sync` 51.1, with 17.5 for its own. If the two legs that have not run take as long, the four add about 210 macOS-minutes to every run that has them beside the old jobs, and save none when those go. Until then the four also share GitHub's five Mac slots with every other Mac job, so main's run ends later, and a release tagged before it has ended is more likely to meet the gate's deadline of 180 minutes.

**Goes with the old workflows (done, §8.17):** their rows in `compare_with_old_jobs` and in the freeze; their lines in `KNOWN_UNWIRED_LANES` and `e2e_lane_budget.manifest`; the first line of `BOTH_ARCHS` in `check_ios_simulator_arch.sh`; checks 15 and 18's own reading of the old matrix; and the release's required name, which becomes the batch's. With that name, two limits made for the old job's cap of 135 minutes: the gate's own deadline of 180 (`DEADLINE_SECS` in `check_ci_verdict.sh`) and the 190 of the job that runs it in `release-build.yml`. The batch's cap is 237, so both must be set anew in the same change, or a slow run that is still going fails a release.

**What the first run on a Mac showed** (52298948447: `ios-profile` and `ios-bgp-when-in-use-live-sync`, both green at the first attempt, every scan clean):

- The profile lane's servers behave under the batch. All four relays and both Blossom servers answered, the media port with them; the peer got the photo, which the first server gives only from that port, and the refused upload went to the fallback.
- The cold build for two architectures took 34 min 42 s, 18 seconds under the cap it had then. The two builds it was set by had taken 1597 and 1649 s.
- The leg's app was seen in the background 17 s after its drive was ready, published and received there, and after the disable the probe read the relay and found nothing in the settle window.
- The whole of `finish` took 95 s for the profile lane and 139 s for the leg, and no read of the log was cut off.

**Only a Mac can show** what is still open: the other two legs; a run where iOS reclaims the app in P3's window, since here it survived and none of the four verdicts was called for; what the system says of the app in the leg's log, which was scanned clean but is uploaded only from a red run; and how far the times above vary.

**Not in this step:** `ios-build` (§8.15), E2, the ledger file, two background-publish legs in one job (B.1(vi)), and parity's red drill.

### 8.15 Phase 5, step 4 as built: `ios-build`, and the shared cargo cache not built (2026-12-29)

One macOS job, `ios-build` in `.github/workflows/ios-build.yml`, runs what `build-check.yml`'s `ios` and `cross-check.yml`'s `apple` run (B.5, owner decision D4). Both old jobs ran beside it, unchanged, until §8.17. It gated no release until then: a release required `Cross-Platform Compile / Apple (macOS + iOS)` (`check_ci_verdict.sh`), and that name moved in the change that deleted the old jobs.

| Item | Built | Differs from Appendix B, and why |
|---|---|---|
| Commands | The device build and its three checks (native pins, SDK floor, SQLCipher's logger), then `cargo check` for `aarch64-apple-darwin` and `aarch64-apple-ios`, each as in its old job. Every step of the build is unconditional; the two `cargo check` steps run whatever became of the steps before them, because the two proofs were independent as two jobs | B.5 does not name the native-pins check, which is newer than it is |
| Configuration pass | `flutter build ios --debug --no-codesign --config-only` under `retry_on_network_failure.sh`, a step of its own before the build. It is where `pod install` and the Swift packages meet the network; the build itself is still tried once | — |
| `needs:` | `[rust, guards, flutter]`, as every iOS-only job. Dropping `gradle-deps` is right: the job runs no Gradle, and `build-check.yml` waits for it only for its Android jobs | — |
| Cargo cache | `shared-key: cross-apple-xcode27-apple`, the name rust-cache gives the entry of the old `apple` job, whose workspaces and toolchain are the same. So nothing is added to the store. On `main` the job that looks later usually finds what the other saved; if neither found it, both try to save it and the later one logs that it could not, as the second Android core lane does today | A key of its own would have been one more entry of 0.5 GB |
| Cap | 60 minutes, twice the sum of the slowest green runs of the two old jobs (11.9 and 17.9) | — |
| Old and new compared | `check_ios_build_matches_old_jobs.sh` derives the whole of `ios-build.yml`, comments aside, from the live text of the two old jobs and compares it: any step, flag, condition, environment or runner that is in one place only is red, whichever file it was changed in | Used instead of a frozen hash (`check_migrating_lanes_frozen.sh`), which holds whole files: these two also hold the Windows and Android jobs, which stay |
| Guards | G9 (SDK floor) reads this file as it reads `build-check.yml`, with five mutations more, one of them of G10; G10's test for a job that builds for iOS (`flutter build ios`, `aarch64-apple-ios`) was read against it and matches. `check_live_sync_define_declared.sh` lists the file among those that build the shipped default. The Flutter pin, the pinned actions and `verdict` hold it without a change | — |

**Minutes.** In main runs 52219993693 and 52340883683 and in pull request 242's run 52312481657 the two old jobs took 17.8, 18.6 and 15.2 minutes together. What the merge saves of that is one setup, about 20 s, and on `main` one cache save, about 23 s: less than B.5's estimate of 3 minutes. Its worth is the Mac slot. Until the old jobs go it adds 15 to 19 macOS-minutes to every run.

**How much parity it needs.** §5 asks for five green main runs side by side. That stands, but the commands are held equal by the guard, so what a Mac can add is only that they work in one job: the first green run shows that, and a red drill (a failed `cargo check` and a failed probe, each turning the job red) shows the rest. Further runs beside the old jobs would show the same text running again.

**Goes with the old jobs (done, §8.17):** `ios` in `build-check.yml` and `apple` in `cross-check.yml`, whose other jobs stay; `check_ios_build_matches_old_jobs.sh` (a `retired` line in `guards.manifest`); G9's reading of `build-check.yml` with its three mutations; and the release's required name, which becomes `iOS Build / Device build and Apple cross-check`, with `ios-build.yml` added to `GATE_WORKFLOWS`. The two `enforce-elsewhere` lines of `check_ios_app_sdk.sh` and `check_ios_native_pinned.py` move to `ios-build.yml`. The old `apple` job starts at once and this one waits for the static checks, so the gate then hears of it later.

**One cargo cache for the simulator batches: measured, not built.** The question was whether one key shared by the six batches would shorten their cold build. Read from the logs of the three runs above (decimal units):

| Asked | Measured |
|---|---|
| Does the kind of entry the old lanes have shorten it? | No. It holds the scanner's and the relay's builds and the crate downloads, about 371 MB, and nothing of the app's Rust, which cargokit builds in Xcode's own directory. Pre-build with the entry and without, by run: 853 s against 783 to 1173, 533 against 536 to 1187, 629 against 485 to 681 (lanes for arm64 alone). It saves the 80 to 90 s of tool builds, as §8.12 says |
| What could an entry with cargokit's own directory save (E2)? | At most the crates that are not Haven's: done after 216 s in E1's arm64 job. The five arm64 batches took 995 to 1387 s for that build, so 16 to 22 %, or 18 minutes a run if every batch found the entry, before its restore. Built beside a simulator the same crates may take longer than 216 s, which was not measured. Haven's own crates and the link are built again in any case |
| Its size | 468 MB for arm64, compressed; 0.84 GB with the tools |
| Can the batch for two architectures share it? | It can read it, and would find its arm64 half but not the x86_64 one (281 and 192 s of the build in E1's job for two architectures; the profile batch's own log does not split them). rust-cache does not add to an entry it found, so the half that is there is that of whichever batch saved first; if that is the profile batch, every batch loads both halves, a size not measured |
| Would the entry be there? | Mostly not. The two main runs saved 17.6 and 17.8 GB into the 10 GB store, 8.5 and 14.4 GB of it before their first simulator lane looked. Of the 33 Mac jobs in the three runs that look for a cargo cache, 5 found their entry: 2 of them because a twin with the same key had saved it about two hours earlier in the same run, 3 in the pull request's run, saved by that day's main run at 06:00 or later. What it had saved from 05:10 to 05:39 was gone |

So it is not built. It would add 0.5 to 0.8 GB to a store that a main run fills nearly twice, where `haven-core`'s 1.0 GB, which the job every lane waits for would use, was missing in all three runs; and it is unproven that cargo accepts such a directory after a restore. The entries of the old iOS lanes (7, 2.6 GB) and the old Android ones (14, 4.4 GB) go with their workflows. A main run then still saves about 10.8 GB. E2 is worth its trial once that is clearly under 10; the trial is a Mac job that restores the directory and shows how many crates cargo builds again.

**Only a Mac can show** that the configuration pass and then the build pass in this job, that the cross-check passes after them on the same machine, that the job finds the entry `apple` saved, and what it takes.

**Not in this step:** E2, the ledger file, two background-publish legs in one job (B.1(vi)), and parity's red drill.

### 8.16 Phase 6 as built: one lane by hand, and `e2e-live-sync.yml` (deleted) (2026-12-29)

`e2e-nightly.yml` takes a `filter` when it is started by hand: `nightly`, the default, for what the schedule runs, or the id of one lane, on any branch: `gh workflow run e2e-nightly.yml --ref <branch> -f filter=ios-core-live`. That replaces the two jobs of `e2e-live-sync.yml` (deleted), now three starts, `core-live`, `ios-core-live` and `ios-bg-mirror` (the old iOS job's mirror step), and gives every other lane the same.

| Item | Built | Differs from the plan, and why |
|---|---|---|
| The schedule | Runs the jobs it ran, with the same inputs, permissions and caches: it reads no input, its plan is given the word `nightly`, and the Gradle, relay image and Rust jobs still wait for nothing. One job more is listed, the iOS one, skipped | — |
| The filter | Text someone typed. The workflow hands it to `lane.sh plan` through the environment, and every job after that gets an id from the manifest, never the text. It is compared whole. What answers to nothing, an empty filter, a batch's id and an id with something after it included, ends the plan with exit 2 and one line that quotes it. The plan job is then red, no lane starts, and the run is red | — |
| An Android lane | The row, as `e2e-live-sync.yml` (deleted) ran `core-live` | — |
| An iOS lane | `lane.sh plan` finds the id among the batches' lanes, has `ios-batch.sh plan` accept it, and answers `platform=ios` and the id. `e2e-ios.yml` gets that id as its `batch`: where `ios-batch.sh` takes a batch's id it takes a lane's too, as a batch of that lane alone, with its own cold build, its own servers and a verdict that asks for no other lane. `ios-profile-sharing` stays a build for two architectures | None (B.2). The template is unchanged, and the guards need no rendering of such a batch: what it runs is one slot of the batch that holds the lane |
| Its job's cap | 357, a literal: `ios-core`'s, the largest. `ios-batch.sh` refuses one below any batch's, since no lane takes longer than the batch that holds it. Each step has its own cap as always | A cap of its own for each lane would be the template's fixed caps added up in one more place |
| What is skipped | For an iOS lane the Gradle set, the relay image and the Rust jobs do not start: their `if:` reads the id's prefix, `ios-`, which `ios-batch.sh` requires of every iOS id. So nothing on the schedule waits for the plan | — |
| `verdict` | It has to tell a job the plan left out from one skipped because something failed. `check_all_jobs_passed.sh` holds the two lists of jobs, by platform, and is told the platform by the plan's output. Only the other platform's jobs may be skipped; the plan itself never, and a plan that failed excuses nothing. V7: no other workflow's verdict may be told one, and this one only by that output. `ci.yml`'s knows no exemption, as before | C.4 has only the set of files the script reads. "A skipped job is red" cannot stand word for word in a run that may hold either platform; a job wrapped so that it always succeeds would have hidden the skip from the verdict |

**Couplings.** `check_all_jobs_passed.sh` holds three workflows to a `verdict`, not four; `check_wire_oracle_lane_reachable.sh` loses that file's exemption; `lane.sh --self-test` its two lines. `check_relay_image_once.sh` and `check_gradle_build_hardened.sh` name no caller and needed no change. The comment of `e2e-ios.yml` (deleted, §8.17) that cites runs of the deleted file marks it so, and the file's pin in `check_migrating_lanes_frozen.sh` is new for that; no step changed. `gradle_deps.sh` still trusts a set only from the nightly's schedule, never from a start by hand.

**Proved in CI, on f9536fe1.** Run 52435682299, started with the default, ran the jobs of the last scheduled nightly, 52441212173, compared name by name, and skipped the iOS one: the green nightly through the reusables that C.6 asks for. Run 52435709203, started with `ios-bg-mirror`, ran the plan, that lane alone on a Mac and `verdict`, and skipped the rest. Both passed at the first attempt. Not shown yet: the schedule's own start of this file, which reads the default branch.

### 8.17 Phase 5 as finished: the old iOS workflows are gone (2026-12-29)

Every iOS lane is a row of a batch and runs once per run, and `ios-build` is the only device build. `ci.yml` has 26 jobs, 6 fewer, and a run has eight Mac jobs: the six batches, `ios-build` and the launch gate. The lists "goes with the old workflows" of §8.13 to §8.15 are done, and what they missed is marked below. The batch workflow then took the name of the first of them, in a change of its own ("The rename" below); so `e2e-ios.yml` is a deleted file in every record of the time before, and the batch workflow in every other text.

| Gone | In its place |
|---|---|
| The old `e2e-ios.yml` (deleted), called twice | `ios-core-poll`, `ios-bg-mirror`, `ios-core-live`. The mirror ran twice a run and runs once: both runs compiled the engine out and asserted the same (B.1(i)) |
| `e2e-ios-auth-tier.yml`, `e2e-ios-real-gps.yml` (deleted) | `ios-auth-tier`, `ios-real-gps` |
| `e2e-ios-background-publish.yml` (deleted), three legs | `ios-bg-publish-when-in-use-live-sync`, `ios-bg-publish-always-live-sync`, `ios-bg-publish-when-in-use-poll` |
| `e2e-profile.yml` (deleted) | `ios-profile-sharing`, which still builds both simulator architectures and checks them |
| `ios` in `build-check.yml`, `apple` in `cross-check.yml` | `ios-build.yml`, every command unchanged (§8.15) |
| `ios-batch.sh --self-test`'s comparison with the old files | `tooling/e2e/ios-lanes.pins.txt`: per lane its caps, environment, servers and drive, oracles with their arguments, log queries and cuts, scan sinks, staged files; per batch its setup actions, cold build, stops and scripts, all literal. Written in the commit before this one, where the comparison still ran beside it: one run of the self-test found the same lanes equal to the old files and to the pins. It must name exactly the manifest's batches and lanes |
| The wait for Xcode at the end of `boot-ios-sim.sh`, and `prebuild-ios-app.sh`'s build by Flutter | Nothing: only the old jobs used either. A batch builds with `xcodebuild` after its boot (§8.12), and the launch gate always did |
| `check_migrating_lanes_frozen.sh` | Retired: no old file is left to freeze. That every batch lane is accounted for is the pins file's rule and V6's |
| `check_ios_build_matches_old_jobs.sh` | Retired with the two jobs it compared `ios-build.yml` to. G9, the live-sync guard and the Flutter pin guard hold the file as they held the old ones, and G18 of `check_release_launch_gated.sh` holds what only that comparison did: the SQLCipher probe and the two `cargo check` targets |

**The release gate.** 18 required jobs, as before: `E2E iOS (profile batch) / batch` for the old profile job, `iOS Build / Device build and Apple cross-check` for the old Apple cross-check, which makes the gate stricter by the device build and its three checks (owner decision D4). One workflow serves all six batches, so `check_ci_verdict.sh` finds a gating batch by the one `ci.yml` job that calls it for that batch, and a batch that is not on its list is not required. Its deadline is 330 minutes, not 180, and the job that runs it 350, not 190: the profile batch's cap is 237 minutes, it starts after the rust stage, and eight Mac jobs share GitHub's five slots. More is not to be had, since GitHub ends a job at 360. A main run in which the batch waits longer than that for a Mac fails the release, which is then re-run by hand once the run is over.

**Guards that read an old file as text, and read the batches now:** `check_ios_background_publish.sh` (checks 15 and 18, through check 20), `check_ios_simulator_arch.sh`, `check_sqlcipher_logger_omitted.sh`, `host_needles_tie.rs`, `app_lifecycle_test.dart`, and the six `#workflow=` citations of the privacy manifest, which rule 6 reads through `lane_render.sh`. On no list: `check_ios_app_sdk.sh`'s and `check_ios_native_pinned.py`'s `enforce-elsewhere` lines need a `changed` line each, since the workflow is part of how a row runs.

**Floors and lists, counted again by hand.** `check_logscan_wired_everywhere.sh`'s `MIN_CAPTURING_JOBS`: 26 less the five old iOS jobs is 21, and the floor is that count. `check_wire_oracle_lane_reachable.sh` loses four exemptions and `e2e_lane_budget.manifest` five lines, the old jobs'; the batches had their own. `ios-batch.sh --self-test` runs 347 cases, the 94 of the comparison fewer.

**Parity (C.6), shown.** (1) Consecutive completed main runs with every old job and its batch green. The attempts of 52781931728 from the third on are full re-runs of one commit (`49bd1dd9`), which the owner let count (2026-12-29 and 2026-12-31).

| Batches | Green runs in a row | Which |
|---|---|---|
| core, location | 9 | 52411703706, 52456968957, 52560850548, 52689278962, 52781931728 (attempts 1, 3, 4, 5, 6) |
| profile, both live-sync background-publish batches | 8 | the same without the first, which did not have them yet |
| `ios-build` | 6 | 52689278962, 52781931728 (attempts 1, 3, 4, 5, 6) |
| poll background-publish batch | 5 | 52781931728 (attempts 1, 3, 4, 5, 6) |

Run 52560850548 was red outside these lanes and skipped the old build job, so `ios-build` does not count it. Two jobs got no Mac (failure mode 10) and are counted by their one re-run: the location batch in 52560850548, the old Apple cross-check in 52781931728's first attempt. The poll batch's count starts again after 52689278962, where it failed (163069475299): the app was not in front within 60 s. The old job beside it passed, and so did the batch's re-run, which is not counted. The cause is unknown; that failure now names the app's last state (failure mode 35).

(2) The diff of every oracle and scan call: the self-test's comparison named above covers each lane's oracles and sinks; a runner's own scans are one script on both paths, given the environment and arguments just compared. (3) The red drill of each lane class and of `ios-build`, next.

**The red drills (C.6, part 3), 2026-12-29.** Two throwaway branches over `eda7034b` and the batches' own cold build (`3afcc05a`), never merged and never a pull request: run 52517171038 broke every lane and `ios-build`, run 52508023537 the core lanes a second way, since a failed drive skips the wire oracles on both paths. All 20 Mac jobs were red, and in every lane the old job and the batch for the same planted reason.

| Lane | Planted | Red on both paths |
|---|---|---|
| ios-core-poll | the end marker is not printed; then a kind Haven never publishes, and no plane checker once the drive has passed | the missing `INV-ui` and the scan's floor (rc 4); then kind 10063 on the wire (rc 1), the plane oracle that could not run (rc 3), the correlation's floor (rc 4) |
| ios-bg-mirror | the app mirrors the opposite of its catch-up flag | the test's assertion |
| ios-core-live | the canary coordinate in the proxy's log; then the journal's second half cut off | the scan's leak; then the wire oracle's missing sentinel (rc 4) |
| ios-auth-tier, ios-bg-publish-always-live-sync | the blue bar asked for under a confirmed Always; the canary in the relay's log | the indicator's assertion; the scan's leak |
| ios-bg-publish-when-in-use-live-sync and -poll | a pause stops the publishing; the canary in the relay's log | the paused-publish assertion; the scan's leak |
| ios-real-gps | the peer's proof is not reported; the relay's log is gone | the missing `[b4] PEER_DECRYPT_MATCH`; the scan that could not see (rc 3) |
| ios-profile-sharing | the end marker is not printed; the canary in the relay's log | the missing `PROFILE-peer`; the scan's leak |
| `ios-build` | a tracer string of SQLCipher's in the app; an error only `cargo check` for the Mac meets | both, in one job; in the old build job and the old Apple cross-check, one each |

Not broken on a Mac, and held by the scripts' self-tests alone: the MLS-id finding of the correlation, a canary on the wire, the proxy's sidecar check, a leak in the unified-log exports or the transcript, the background-publish phases after the first pause, the auth tier's while-using run, `ios-build`'s pins, SDK floor and `aarch64-apple-ios` check, the profile build's two-architecture check, and the infrastructure outcomes. The old real-GPS job (162477175302) got no Mac in two hours and was cancelled by GitHub (failure mode 10); its one re-run (162555777962) is the result above.

**The rename (2026-12-29).** The batch workflow left its temporary name for `e2e-ios.yml`, and what names the file followed: its seven callers, `lane_render.sh`, `ios-batch.sh`, the guards' constants and exemptions, the six `#workflow=` citations, comments and documents. Nothing any run does changed. As on Android (§8.11), the display names stay, since a release reads its required jobs by them, and the records of the first file say it is deleted. `check_logscan_wired_everywhere.sh`'s self-test had an invented lane in a file of that name, which its rule for the batch workflow would now have judged; the invented file has another name.

**Only CI can show** that `ci.yml` without the old callers runs through and that a release gate over such a run reads its 18 jobs.

## 9. Measures of success

Recomputed from the Actions API with the same queries, re-run copies of jobs
removed (Appendix C.9):

| Metric | Baseline (measured 2026-12-17) |
|---|---|
| Attempts with a failed job | 47 / 91 (52 %) |
| Red attempts not caused by the PR | 41 / 47 (87 %) |
| Runs needing a second attempt | 26 / 70 (37 %) |
| Time to verdict, attempt 1 | median 9.7 h, p90 19.0 h (65 runs) |
| Runner time per run | median 18.7 h |
| macOS minutes per run | 486 sum of medians; 447 measured mean (2026-12-24/25: 447 sum of medians over 13 runs) |
| macOS queue wait | median 43–319 min by job |
| macOS pool use, busiest days | 61–86 % completed runs; 68–93 % with cancelled runs |
| Pull requests that only repair the CI | 22 / 70 |
| Files to add a lane | 12–18 |

## 10. Not verified

- Cache sizes (the cache API was not readable from the planning session).
- Which guard and harness self-tests are safe to run in parallel.
- Whether every script header already holds the rationale in the comments to
  be deleted.
- Whether SHA pinning would have prevented the `flutter-action@v2` failures
  (only that tag failed to resolve, in one 36-second window, which points
  that way).
- Whether a re-run of failed jobs can download attempt 1's artifacts; whether
  a sibling job can replace a same-run artifact.
- ~~Whether a `docker load`ed image answers to its digest reference.~~
  Answered in phase 0 (§8.1): not until it is given a name in its repository.
- `flutter test`'s architecture selection on iOS; ~~the simulator reset
  commands on Xcode 27~~ (answered in phase 5, §8.12: each exits 0; what the
  permission reset leaves is proven per lane, §8.13); whether any iOS lane's
  assertions depend on a fresh keychain beyond what the reset restores.
- Define carry-over across consecutive APK builds in one tree.
- Self-hosted runner rules for user-owned public repositories (the GitHub
  docs site was not reachable; the limits and merge-queue facts were read
  from the docs' source repository).
- Every estimate. The iOS incremental rebuild (3–9 min) rested on three
  observations; it has been measured since, over 64 lane jobs (B.0).

## 11. Validation record

The plan was drafted by three planning agents (Android lanes; iOS lanes;
guards, unit tier and migration) on top of six inventory agents and a
failure-log analysis, then reviewed by three independent agents that had not
seen the drafting: a coverage-preservation audit, a GitHub Actions
feasibility and arithmetic check, and a security / privacy / release-gate
review. None asked for a redesign. What they changed:

| Finding | Was | Now |
|---|---|---|
| A lane's red was routed through a `continue-on-error` drive and a single `judge` step; the privacy-manifest guard could no longer prove an oracle's failure reddens a job | "the judge decides" | drive and oracle steps fail on their own; one dispatch table; a self-test row per oracle and exit code; red drills (§4.1-5, A.4, A.5 row 12) |
| The in-job retry would re-roll after a test reported | recommended as optional | withdrawn (D3) |
| The upload directory would have blunted the bans on uploading unscanned logs and the raw wire journal | upload `out/` | closed-world staging function (A.4) |
| The privacy ratchet could switch itself off, green, when moved into the runner | "moved verbatim" | baseline forwarded; fail closed without one (C.1) |
| macOS minutes were double-counted: a re-run repeats every already-passed job as a new row | 40,661 min; "re-runs are a third" | 31,294 min; re-runs are 3.6 % (§3.1, §6) |
| iOS warm rebuild taken from one code comment | 2.5 min; −11/−16 % | 3–9 min; −7 to −15 % (B.2) |
| Profile lanes as matrix legs would have made all 16 Android lanes gate a release | names derived from the manifest | own static callers; literal list kept (A.2, C.4) |
| Lanes would have scanned with a scanner whose tests had not finished | lanes need only the build | lanes need the rust core group (§4.2) |
| The egress guard was armed before the SDK and emulator downloads | in `prepare` | inside the drive, in today's order (A.4) |
| The host egress report, per-drive timeouts and the two-invocation relay lane had no home in the schema | — | `egress-report` oracle, `drive_env`, `drive[]` (A.1) |
| Deleting a lane, a gate flag or a guard script would have been one silent edit | derived everywhere | pinned literals; `retired` rows (§5, C.1) |
| Six workflow-text parsers were missing from the meta-guard table | 14 rows | 20 rows (A.5) |
| `--no-run` was the only link of three example programs | "same tests" | the suite job builds them (C.2; as built, §8.3) |
| The launch gate would have depended on an artifact its release caller does not have | reuse the tools artifact | unchanged, builds its own (A.6) |
| The simulator reset left the keychain; logs could span two lanes | — | keychain reset; export window asserted (B.1) |
| Parity was "five green runs" | green only | green runs + argv diff + red drills (§5) |
| A persistent Mac, a Support ticket | "Enterprise or self-hosted" | all three options, with the risks (D5) |

Confirmed correct by the validators: the inventory counts (93 guards, 168
steps, 85 + 50 self-tests, 221 conditions, 44 files, 18 required release-gate
jobs); the Android build set (28 targets, 29 APKs, 30 builds today; every
integration target has a lane); the bg-mirror duplicate; job medians and the
failure table; `flutter drive` with a prebuilt APK needing no JDK; matrix
values in job timeouts (already used in this repository); the GitHub
concurrency limits and merge-queue availability.

The document itself was run against the repository's source guards: 74 of 77
pass; the three that do not fail identically without it, on a tool difference
in the planning container (`mawk`), not on the tree.

---

# Appendix A — Android lanes, the lane manifest, build once

Scope: the 16 Android debug-APK emulator jobs `ci.yml` starts from 13 workflow
files (ci.yml:157-422), plus where the Android launch gate touches shared
pieces. Abbreviations: WF = `.github/workflows/`, CI = `tooling/e2e/ci/`,
SC = `scripts/ci/`, IT = `haven/integration_test/`. "Measured" figures are from
the GitHub API over the last 70 completed CI runs (job medians) and from the
step timings of green main run 49990216024; everything marked **est.** is
arithmetic on those, not a measurement.

## A.1 The lane manifest

One file, `tooling/e2e/lanes.json`, read with `jq` (already installed by
`SC/ensure_ci_tools.sh`; `fromJSON` reads it natively in Actions). JSON has no
comments, so each row carries a `why` string. Schema (Android fields):

| Field | Meaning |
|---|---|
| `id` | stable lane id; names the job leg, the artifacts and the verdict file |
| `platform` | `android` \| `ios` |
| `why` | one sentence: the promise only this lane proves |
| `env` | the `HAVEN_*` variables. **One source for both halves**: the build stage bakes them as `--dart-define`s, the lane job exports them to the runner. Today the two are typed twice per workflow and "MUST match" by hand (CI/build-integration-apks.sh:33) |
| `apks[]` | `{target, defines_extra?}` — one debug APK per `IT` target |
| `device` | `{api, image, memory_mb?}`; arch is always x86_64, profile always pixel_6 (template constants) |
| `infra[]` | components `lane.sh` starts and tears down: `strfry`, `strfry-r2-nip77`, `strfry-gated`, `strfry-planes`, `fault-relays`, `profile-relays`, `local-blossom`, `blossom-fallback`, `wire-proxy`, `egress-guard`, `app-egress-gate` |
| `drive[]` | one or more invocations, run in order, each `{argv, drive_env?}`: the argv of the lane's existing `run-*.sh` with `{apk:<name>}` placeholders, and the per-invocation variables that are not dart-defines (`HAVEN_DRIVE_TIMEOUT` is 28m / 12m / 20m / 27m by lane against a default of 20m; relay-management is **two** invocations with a different log directory each, `e2e-relay-management.yml:394` (deleted)) |
| `deadline_min` | the inner `run-with-deadline.sh` bound (today's literal) |
| `uncapped_min` | today's measured `# job-uncapped-minutes:` value (C6) |
| `logscan_profile` | `host` \| `proxy` |
| `oracles[]` | host oracles, each a row of `lane.sh`'s dispatch table: `wire-journal`, `wire-correlation`, `wire-canaries`, `wire-planes`, `proxy-sidecar`, `app-egress-verdict`, and `egress-report` (the host guard's own verdict, which today reddens the lane when its capture is absent or empty, `:551-562` of the old `e2e-android.yml` (deleted, §8.11); required on every row with `egress-guard`) |
| `diag[]` | named diagnostic slices (clock, perms+appops, location, power …) |
| `caller` | the `ci.yml` job that runs the row: `e2e-android` for most; each release-gate row has its own |
| `release_gate`, `nightly` | booleans. `nightly` is true for exactly today's nightly set — `core-poll`, `integration`, `relay-management` (`e2e-nightly.yml`) — and false elsewhere |

Step and job caps are **derived**, never typed: `step_cap = deadline_min + 1
(kill grace) + 7 (boot timeout 420 s) + 2`, `job_cap = fixed template step caps
+ step_cap + uncapped_min` — the same arithmetic the lane headers do by hand
today (e2e-clock-skew.yml:263 (deleted, §8.4): "41m = 31 + 1 + 7 …").

Worked rows:

```json
{ "id": "clock-skew", "platform": "android",
  "why": "a ±6h device clock jump is classified, surfaced and does not kill sharing (B8)",
  "env": {"HAVEN_E2E_RELAY": "ws://10.0.2.2:7777", "HAVEN_LIVE_SYNC": "false"},
  "apks": [{"target": "integration_test/b8_clock_skew_test.dart"}],
  "device": {"api": 34, "image": "google_apis", "memory_mb": 6144},
  "infra": ["strfry"],
  "drive": [{"argv": ["tooling/e2e/ci/run-b8-clock-skew.sh", "{apk:b8_clock_skew_test}",
                      "integration_test/b8_clock_skew_test.dart"]}],
  "deadline_min": 31, "uncapped_min": 4, "logscan_profile": "host",
  "oracles": [], "diag": ["clock"], "caller": "e2e-android", "release_gate": false, "nightly": false }

{ "id": "integration", "platform": "android",
  "why": "FFI-level targets, forced Rule-14 contention, welcome redelivery, online onboarding per plane",
  "env": {"HAVEN_E2E_RELAY": "ws://10.0.2.2:7777", "HAVEN_LIVE_SYNC": "true"},
  "apks": [{"target": "integration_test/e2e/smoke_test.dart"}, "… 7 more …",
           {"target": "integration_test/onboarding_online_test.dart",
            "defines_extra": {"HAVEN_E2E_LOCATION_RELAY": "ws://10.0.2.2:7782"}}],
  "device": {"api": 34, "image": "google_apis"},
  "infra": ["strfry", "strfry-planes"],
  "drive": [{"argv": ["tooling/e2e/ci/run-integration-tests.sh", "{target=apk:*}"]}],
  "deadline_min": 25, "uncapped_min": 5, "logscan_profile": "host",
  "oracles": [], "diag": ["base"], "caller": "e2e-android", "release_gate": false, "nightly": true }

{ "id": "core-live", "platform": "android",
  "why": "three-user core flow on the live-sync engine + the only Android wire-privacy and app-egress oracles",
  "env": {"HAVEN_E2E_RELAY": "ws://10.0.2.2:7788", "HAVEN_E2E_LOCATION_RELAY": "ws://10.0.2.2:7789",
          "HAVEN_E2E_GATED_INBOX_RELAY": "ws://10.0.2.2:7790", "HAVEN_E2E_GATED_STORE_PROBE": "ws://10.0.2.2:7791",
          "HAVEN_E2E_DISCOVERY_RELAY": "ws://10.0.2.2:7792",
          "HAVEN_LIVE_SYNC": "true", "HAVEN_E2E_NO_BACKGROUND": "true"},
  "apks": [{"target": "integration_test/e2e/e2e_combined.dart", "wire_sentinel": true}],
  "device": {"api": 34, "image": "google_apis"},
  "infra": ["strfry", "strfry-gated", "wire-proxy", "egress-guard", "app-egress-gate"],
  "drive": [{"argv": ["tooling/e2e/ci/run-single-avd-scenario.sh", "integration_test/e2e/e2e_combined.dart"],
             "drive_env": {"HAVEN_DRIVE_TIMEOUT": "28m"}}],
  "deadline_min": 54, "uncapped_min": 6, "logscan_profile": "proxy",
  "oracles": ["proxy-sidecar", "wire-journal", "wire-correlation", "wire-canaries", "wire-planes",
              "app-egress-verdict", "egress-report"],
  "diag": ["base", "strfry"], "caller": "e2e-android", "release_gate": false, "nightly": false }
```

(`uncapped_min` values above are placeholders — the real ones are copied from
each workflow's existing `# job-uncapped-minutes:` line at migration. So are
each oracle's arguments — `--min-distinct-publishers`, `--sentinel`, sink
classes, floors, exempt endpoints — which move verbatim into the dispatch
table and are ledger rows, §5.)

### All current Android lanes → rows (nothing dropped)

| Row id | Today (WF / job) | Targets (APKs) | Distinguishing env | Image / mem | Infra | Runner | Deadline |
|---|---|---|---|---|---|---|---|
| core-poll | e2e-android / e2e_android | e2e_combined | proxy ports 7788-7792, LIVE_SYNC=false, NO_BACKGROUND, sentinel | 34 google_apis | strfry, gated, proxy, egress guard, app gate | run-single-avd-scenario | 38 |
| core-live | same, `live_sync: true` | e2e_combined | as above, LIVE_SYNC=true | same | same | same | 54 |
| integration | e2e-integration | 9 | LIVE_SYNC=true; onboarding adds LOCATION_RELAY :7782 | same | strfry + 5 plane strfry | run-integration-tests | 25 |
| relay-management | e2e-relay-management | 5 | RELAY_2, FAULT_RELAYS, LIVE_SYNC=true | same | R1, R2 (NIP-77), fault relays | run-relay-management | 34 |
| background-catchup | e2e-background-catchup | 3 (m7_*) | LIVE_SYNC=true, `M7_REQUIRE_DECRYPT=1` | 6144 | strfry | run-m7-background-catchup | 30 |
| resume | e2e-android-resume / e2e_android_resume | android_resume_setup_test | LIVE_SYNC=true | default mem | strfry | run-android-resume | 136 |
| resume-stop | … / e2e_android_resume_stop | **same APK, reused not rebuilt** | same | default mem | strfry | run-android-resume-stop | 147 |
| fgs-publish | e2e-fgs-publish | b1_fgs_live_foreground_test | LIVE_SYNC=true | 6144 | strfry | run-b1-fgs-publish | 30 |
| real-gps | e2e-real-gps | b3_real_gps_test | LIVE_SYNC=false, B3 geo defines | 6144 | strfry | run-b3-real-gps | 22 |
| clock-skew | e2e-clock-skew | b8_clock_skew_test | LIVE_SYNC=false | 6144 | strfry | run-b8-clock-skew | 31 |
| kp-rotation | e2e-kp-rotation | kp_rotation_wire_test | LIVE_SYNC=false, RELAY_2 | 6144 | R1, R2 | run-kp-rotation | 32 |
| location-provider-toggle | e2e-location-provider-toggle | b6_… | LIVE_SYNC=false | 6144 | strfry, egress guard | run-b6-… | 30 |
| permission-revocation | e2e-permission-revocation | b5_… | LIVE_SYNC=false | 6144 | strfry | run-b5-… | 44 |
| network-reconnect | e2e-network-reconnect | b9_… | LIVE_SYNC=true | 6144 | strfry (+ "restore connectivity" belt in `finish`) | run-b9-… | 28 |
| profile-android | e2e-profile / e2e_profile_android | e2e_profile_sharing | PROFILE_RELAY(S), BLOSSOM_URLS, LIVE_SYNC=true, NO_BACKGROUND | default | strfry, profile-relays, local-blossom, fallback, egress guard | run-single-avd-scenario | 35 |
| profile-android-ui | e2e-profile / e2e_profile_android_ui | e2e_profile_ui_photo | same **without** NO_BACKGROUND | default | same | run-photo-ui-scenario | 50 |

16 rows, 29 distinct APKs (30 builds today because the resume APK is built
twice). `prod-main-x64` (build-check's x64 debug build + SQLCipher probe) is an
extra build-stage output with no lane. The launch gate is **not** a row (A.6).

## A.2 Workflow shape

`ci.yml` gets a `plan` job, an `android-build` job and one static caller of the
lane workflow per release-gate lane, plus one caller for all the others.

```yaml
# ci.yml (excerpt)
  plan:
    runs-on: ubuntu-latest
    timeout-minutes: 5
    outputs:
      android: ${{ steps.m.outputs.android }}                    # rows with caller = e2e-android
      profile_android: ${{ steps.m.outputs.profile_android }}    # one row each
      profile_android_ui: ${{ steps.m.outputs.profile_android_ui }}
      build_shards: ${{ steps.m.outputs.build_shards }}
    steps:
      - uses: actions/checkout@<sha>
      - id: m
        run: bash tooling/e2e/ci/lane.sh plan --platform android >> "$GITHUB_OUTPUT"
  android-build:
    name: Android build
    needs: [plan, gradle-deps]
    uses: ./.github/workflows/android-build.yml
    with: { shards: "${{ needs.plan.outputs.build_shards }}" }
  e2e-android:
    name: E2E Android
    needs: [plan, android-build, rust]     # `rust` = the core group: its tooling jobs test the scanner and host tools, then publish them
    uses: ./.github/workflows/e2e-android.yml
    with: { lanes: "${{ needs.plan.outputs.android }}" }
  e2e-profile-android:                     # release gate: its own caller, so its job-name prefix is its own
    name: E2E Public Profile (Android)
    needs: [plan, android-build, rust]
    uses: ./.github/workflows/e2e-android.yml
    with: { lanes: "${{ needs.plan.outputs.profile_android }}" }
  # e2e-profile-android-ui: the same shape

# e2e-android.yml (the manifest-driven lane workflow)
on:
  workflow_call:
    inputs: { lanes: { type: string, required: true } }
jobs:
  lane:
    name: lane (${{ matrix.id }})
    runs-on: ubuntu-latest
    timeout-minutes: ${{ matrix.job_cap }}
    strategy:
      fail-fast: false
      matrix: { include: "${{ fromJSON(inputs.lanes) }}" }   # flat keys: id, api, image, emulator_options, step_cap, job_cap
    env: { HAVEN_LANE: "${{ matrix.id }}", FLUTTER_SUPPRESS_ANALYTICS: "true" }
    steps:
      - uses: actions/checkout@<sha>
        id: checkout
      - name: Fetch this lane's APKs and the host tools
        timeout-minutes: 5
        uses: actions/download-artifact@<sha>
        with: { pattern: "{e2e-host-tools,android-apks-${{ matrix.id }}}", path: "${{ runner.temp }}/in" }
      - uses: actions/setup-java@<sha>               # sdkmanager and avdmanager need a JDK; keep the pinned 21
        with: { distribution: temurin, java-version: "21" }
      - uses: subosito/flutter-action@<sha>
        with: { flutter-version: "${{ env.HAVEN_FLUTTER_VERSION }}", cache: true }
      - name: Prepare (verify inputs, pub get, relay image, needle rotation, relays and proxy)
        timeout-minutes: 15
        run: bash tooling/e2e/ci/lane.sh prepare "$HAVEN_LANE" "$RUNNER_TEMP/in"
      - name: Provision the Android SDK
        timeout-minutes: 11
        env: { API: "${{ matrix.api }}", IMAGE: "${{ matrix.image }}" }
        run: bash tooling/e2e/ci/provision-android-sdk.sh "$API" "$IMAGE" x86_64
      - name: Drive                                    # fails on the runner's own exit code
        timeout-minutes: ${{ matrix.step_cap }}
        uses: reactivecircus/android-emulator-runner@<sha>
        with:
          api-level: ${{ matrix.api }}
          target: ${{ matrix.image }}
          arch: x86_64
          profile: pixel_6
          force-avd-creation: false
          emulator-options: ${{ matrix.emulator_options }}
          disable-animations: true
          emulator-boot-timeout: 420
          pre-emulator-launch-script: bash tooling/e2e/ci/require-adb.sh
          script: bash tooling/e2e/ci/lane.sh drive "$HAVEN_LANE"
      - name: Host oracles and log-privacy scan        # fails on any oracle or scan failure
        if: ${{ !cancelled() && steps.checkout.outcome == 'success' }}
        run: bash tooling/e2e/ci/lane.sh finish "$HAVEN_LANE"
      - name: Upload the lane verdict                  # closed-enum fields only
        if: always()
        uses: actions/upload-artifact@<sha>
        with: { name: "lane-verdict-${{ matrix.id }}-${{ github.run_attempt }}", path: "${{ runner.temp }}/lane/verdict.json" }
      - name: Upload scanned logs
        if: failure()
        uses: actions/upload-artifact@<sha>
        with: { name: "lane-${{ matrix.id }}-${{ github.run_attempt }}", path: "${{ runner.temp }}/lane/out/" }
      - name: Verdict (backstop)
        if: always()
        run: bash tooling/e2e/ci/lane.sh judge "$HAVEN_LANE"
      - name: Discard needles
        if: always()
        run: bash tooling/e2e/ci/lane.sh discard-needles
      - name: Remove the egress guard
        if: always()
        run: bash tooling/e2e/ci/lane.sh remove-guard
```

The lane goes red the way it does today: the drive step fails on the runner's
exit code, and the oracle/scan step fails on its own. Neither is
`continue-on-error`. `judge` is a backstop, not the mechanism: it fails unless
the drive passed and **every oracle the row lists has a pass record**, so a
skipped step or a missing record is red.

### Mechanics relied on, and how sure I am

| Mechanism | Status |
|---|---|
| Matrix values in `runs-on`, `name`, `env`, job and step `timeout-minutes`, step `if:` and `with:` | Documented (the context-availability table of the Actions docs) and **already used here**: `e2e-ios-background-publish.yml:372` (deleted, §8.17) computes its job cap from `matrix.live_sync`. Job-level `if:` has no `matrix` context; the design does not use one |
| `strategy.matrix.include: ${{ fromJSON(inputs.x) }}` inside a reusable workflow | Documented; `inputs` is available to `strategy` |
| Matrix job display names | `E2E Android / lane (clock-skew)` — the form the bg-publish legs already have in the run history (`… / e2e_ios_bg_publish (when-in-use-live-sync)`) |
| Step `continue-on-error` | Not used on any verdict-bearing step |
| **Empty matrix** | Not documented either way. `lane.sh plan` refuses to emit an empty group, so the question does not arise on the PR path |
| Artifacts across jobs | What `gradle-deps` does today |
| **Artifacts of attempt 1 read by a re-run of failed jobs** | Not confirmed from documentation (job *outputs* of jobs not re-run are documented as kept). The "cheap re-run" claim rests on it — **canary before phase 4**. Fallback: the lane builds in-job through the same `lane.sh` |
| Re-uploading an artifact name in a re-run | v4+ artifacts are immutable per name. Lane outputs carry `run_attempt`; build-shard and tool artifacts are uploaded with `overwrite: true` |
| Release-gate names (superseded by §8.10: no caller of its own, the leg's name in `ci.yml`'s one lane job) | `check_ci_verdict.sh` keeps its literal `REQUIRED_JOBS` list and its refusal of computed names. The one exception it learns: for a caller of `e2e-android.yml`, the required name is `<caller name> / lane (<id>)`, where `<id>` is the single manifest row whose `caller` is that `ci.yml` job. Each gate lane has its own caller, so the gate's "nothing failed under this prefix" rule (`check_ci_verdict.sh:179-187`) covers that lane and no other |

## A.3 Build once

**How runners consume the APK today (verified).** Every lane builds
`flutter build apk --debug --target-platform android-x64 --target=<one IT
file>` through `SC/build_apk_with_retry.sh`, copies the APK to
`/tmp/integration-apks/<name>.apk` (CI/build-integration-apks.sh:85,188) and
passes the path to the runner as an argument; the drive is `flutter drive
--no-pub --device-id … --use-application-binary <apk> --driver
test_driver/integration_test.dart` (CI/run-single-avd-scenario.sh:1697-1701).
The runner already says "Using pre-built APK … (skipping build)" (:1310-1316).
So the APK is already a hand-off between two steps; moving the hand-off across
a job boundary changes no runner.

**What a lane job still needs.** The Flutter SDK (for `flutter drive`, which
compiles the host-side driver) and a resolved `haven/.dart_tool` — i.e. one
`flutter pub get`, wrapped in `SC/retry_on_network_failure.sh` (it is unwrapped
in lanes today). `--no-pub` at drive time stays (:1787-1795: the egress guard
would otherwise break the implicit pub get, run 28069207592). It no longer
needs: the Rust toolchain + Android target, rust-cache, the logscan cargo
build, the 2 GB `gradle-deps` download (artifact size 1,957 MB as recorded at
planning time) and unpack, the NDK, `free-disk-space.sh`,
`release-apk-build-outputs.sh`. It keeps `setup-java`: `flutter drive` with a
prebuilt APK reads the package with `aapt` and needs no JDK (Flutter tool
source, `drive.dart` / `application_package.dart`), but `sdkmanager` and
`avdmanager` do, and the pinned Java 21 should stay the one they run on.
`HAVEN_FLUTTER_VERSION`, which lanes read today from the gradle-deps unpack
(SC/gradle_deps.sh:210), is carried in the build stage's `build-info.json`, so
the SDK that drives is the SDK that compiled.

**The wire sentinel can be minted in the build job.** It is a random token
compiled into the APK and handed to the host oracles; the two must be the same
string (:220-231 of the old e2e-android.yml (deleted, §8.11)). Its only uniqueness requirement is per
journal — "a journal only ever covers one run, so a fixed default cannot
collide" (IT/e2e/_lib/test_relay.dart:108-135) — and each lane job has its own
journal. The build stage mints one per sentinel-carrying APK, writes it to that
APK's `build-info.json`, and `lane.sh finish` passes it to the oracles. The
"mint once, name the same string twice" rule becomes one write and one read.

**Shard layout.** Measured: the 16 lanes spend **160.1 min** in their build
steps (sum of the build-step times in run 49990216024) for 30 builds. Marginal
cost of an extra target in a warm job: integration 17.4 min for 9 APKs,
relay-management 11.2 for 5, catch-up 9.5 for 3 → 0.5-1.1 min each, matching
the documented 33-61 s (SC/build_apk_with_retry.sh:55-60). First build 8-11 min.

| Shards | Per-shard wall (est.) | Compute (est.) |
|---|---|---|
| 1 | 4 setup + 10 + 28×0.9 ≈ 39 min | 39 |
| **2** | 4 + 10 + 14×0.9 ≈ **27 min** | **54** |
| 3 | 4 + 10 + 9×0.9 ≈ 22 min | 66 |

Recommend **2**: 12 min faster than one, and the third shard buys ~5 min for a
third cold compile. Shard assignment is computed by `lane.sh plan` (lanes
sorted by drive length, long lanes spread across shards), not typed. Each shard
uploads one artifact per lane (`android-apks-<id>`, `compression-level: 0`,
`overwrite: true`; APKs are already zip) with its `build-info.json`, which
records the defines read back from each APK: 29 builds in one tree with
differing define sets is a new sequence, and a define surviving from the
previous build must be seen, not assumed absent.
Sizes: the x64 debug APK artifact was **85 MB** in run 49990216024 (as
recorded at planning time) → ≈ 2.5 GB for 29 APKs per run (est.), 0.1 GB for
most lanes, ≈ 0.8 GB for integration. Retention 3 days.

**Host tools come from the jobs that test them.** `logscan-tooling` and
`e2e-tooling` (the `rust` core group) already build and test the scanner, the
wire proxy, the relays and the Blossom mimic. They additionally upload the
release binaries as `e2e-host-tools` and publish each binary's sha256 as a
**job output**; `lane.sh prepare` verifies the digest before installing. So a
lane never scans with a scanner whose own tests have not passed (every lane
`needs: [rust]` today for that reason, `ci.yml:159-421`), and the digest
travels outside the artifact it protects. The trust change is stated plainly:
today each job builds its own oracle; afterwards 16 jobs trust one build.
The launch gates are **not** part of this (A.6).

**The relay image, once per run.** Today 16 lanes each pull
`dockurr/strfry@sha256:…` from Docker Hub; one refused pull turned 16 lanes
red. The intent is one pull per run and a local load in each lane.
`start-strfry.sh:119-123` skips its pull only when `docker image inspect
<name>@sha256:…` succeeds, and **whether an image restored with `docker load`
answers to that digest reference on the hosted runner is not verified** (on
Docker's classic image store it likely does not). The digest check is never
relaxed to a tag. Two candidates, decided by a canary in phase 0: (a) `docker
save` / `docker load`, with `start-strfry.sh` accepting a local image whose
image id equals a pinned id; (b) a copy of the pinned image in the
repository's own GHCR namespace, pulled by digest. Either way one registry
answers once per run, not sixteen times.

**Disk.** The build job never boots an emulator, so the reason
`release-apk-build-outputs.sh` exists — the build tree leaving no room for the
system image (runs 41167769413, 41322563075; its header lines 1-17) — is gone
from lanes. In the build shard the build tree stays for the whole job by
design; 15 copied APKs ≈ 1.5 GB. `free-disk-space.sh` stays in the build shard.

**The triple Rust compile.** cargokit's Gradle plugin appends `android-x86`
and `android-x64` to the platform list for every debug variant
(haven/rust_builder/cargokit/gradle/plugin.gradle:142-148), so a
`--target-platform android-x64` debug build compiles x86_64, then i686 (plus
its toolchain install), then x86_64 again — the 93 s + 85 s + ~60 s the backlog
decomposed (docs/CI_HARDENING_BACKLOG.md:5043-5063). It is removable only by
patching the vendored cargokit; with two cold builds per run instead of 16 the
prize falls from ~3 min × 16 to ~3 min × 2, so it is **not part of this plan**.
Likewise caching cargokit's target dir: optional, measure after.

**Minutes, before → after (est., idle runners).**

| | Before (measured medians) | After (est.) |
|---|---|---|
| 16 debug-lane jobs | 333 min | ≈ 97 min of drive (92 in the green run, scaled to medians) + 16 × ~4 min overhead ≈ 161 |
| build stage | inside the lanes | 54–60 (two shards; ~1.3 GB of uploads each) |
| build-check x64 debug | 12.7 | ~1 (one more target in a shard) |
| **Total** | **≈ 346** | **≈ 215–225 (−35 to −38 %)** |
| Critical path | `rust` 20.7 → slowest lane 27–30 ≈ 48–51 min | `gradle-deps` 5.3 → build 27–30 → slowest lane ~17 ≈ 50–52 min |

Wall-clock on an idle pool is **unchanged**, not better — the gain is about
125 runner-minutes, 14 fewer cold builds (each an independent chance to fail),
and a re-run of one red lane costing ~6-17 min instead of 16-30 (if attempt-1
artifacts are readable by a re-run, A.2). `android-build` needs only `plan` +
`gradle-deps`: the build stage is itself the Android compile check. The lanes
also need the `rust` core group for the host tools; it finishes before the
build does.

The 4-minute per-lane overhead replaces today's ≈ 4 (free-disk, scanner
build, Gradle-set fetch — all gone) with artifact download, `pub get` and the
image load. The design adds about 30 artifact uploads and 16 downloads per
run; one of the 80 measured failures was an artifact-service network error,
so this exposure is real and is counted in §6.

## A.4 `lane.sh` — the one entry point

Subcommands, in order; every one is runnable locally (`lane.sh all <id>`
against an already-booted emulator replaces the stale `scripts/run_e2e_local.sh`):

1. `plan` — validates the manifest (schema, unique ids, every drive argv and
   target exists, every `infra`/`oracle`/`diag` name known), derives caps and
   shards, flattens each row's `device` into matrix keys, emits one matrix per
   `caller`. Refuses an empty group, and refuses a manifest whose id set
   differs from the literal list pinned in `check_all_jobs_passed.sh`.
2. `prepare <id> <inputs>` — verifies `build-info.json` (commit SHA = checkout
   SHA; `env` hash = the manifest's; an APK for every target of the row — a
   missing APK is a harness failure, never the runners' local-build fallback,
   which compiles a reduced define set, `run-single-avd-scenario.sh:1350`);
   verifies each host tool against the sha256 its producing job published as a
   job output; runs the one `flutter pub get`; loads the relay image (A.3);
   exports `env`; rotates the needle directory **before** any capture; starts
   `infra[]` through the existing `start-*.sh`. It does **not** install the
   egress guard: that rule drops TCP 80/443 for every UID, and SDK
   provisioning and the emulator action still need the network.
3. `drive <id>` — runs inside the emulator action. For each entry of the row's
   `drive[]`, in order: host guard install → in-guest egress gate `arm` →
   `run-with-deadline.sh <deadline> -- <argv>` with that entry's `drive_env` →
   gate `collect` — the order the old `e2e-android.yml` (deleted, §8.11) has
   today (`:549`), each part only where the row lists it. Writes the verdict record and **exits with the
   runner's exit code**.
4. `finish <id>` — runs the row's oracles through **one dispatch table**
   (name → script and arguments) and one loop: the wire oracles only when the
   drive passed, as today (`:635-641` of that file); the host egress report
   on every outcome, before the guard is removed, as today (`:551-562`).
   Captures `diag[]` slices. Scans every sink with `scan-logs.sh`. Stages the
   upload directory (below). **Exits non-zero on any oracle or scan failure.**
5. `judge <id>` — backstop: non-zero unless the drive passed, the scan passed
   and every oracle the row lists has a pass record.
6. `discard-needles`, `remove-guard` — separate `if: always()` steps, as today.
7. `--list-oracles <id>` — prints the dispatch table rows for a lane; read by
   the privacy-manifest guard (A.5 row 12).

**The upload directory is closed-world.** One function creates and writes it,
after the scan returned 0 for the files it moves. It may hold only files that
were `--sink` members of that scan, the egress observation pair already
allow-listed today, and leak/unscannable marker files. `finish` ends by
asserting nothing else is in it and that no `.ndjson`, needle or canary file,
group-id sidecar or log archive is; otherwise it deletes the directory and
fails. On a scan result of 2, 3 or 4 it stages what today's workflow would
upload and nothing more. `verdict.json` lives outside that directory and holds
closed-enum fields only (`lane`, `class`, `rc`, a marker token): never captured
text. Today the bans on uploading the raw journal and on unscanned logs are
keyed on the `path:` text of upload steps
(`check_wire_proxy_test_only.sh:45-62`, `check_logscan_wired_everywhere.sh:37-54`);
they are re-pointed at this function, with one mutation fixture per banned
shape.

It wraps, without editing, `run-single-avd-scenario.sh` and the other
`run-*.sh`, and through them `drive-log-lib`, `app-install-lib`,
`logscan-gate`, `location-ready-lib`, `system-server-lib`, `guest-net-lib`;
and directly `run-with-deadline.sh`, `scan-logs.sh`, `stop-*`,
`setup-network-guard.sh`, `app-egress-gate.sh`. **No oracle, marker predicate
or wait inside any runner changes.** Three start scripts do change:
`start-wire-proxy.sh`, `start-local-relay.sh` and `start-local-blossom.sh`
build their binary with `cargo build` today (`:455`, `:58`, `:51`); each gains
a path that takes the verified prebuilt binary instead, with the proxy's
`--self-test` preflight kept. Fallback if that is unwanted: lanes keep the
host Rust toolchain and build the tools in-job as today (about 1–2 min per
lane, estimate).

**Verdict classes are a label, never a decision.** The class is written for
the annotation and for the metrics; every non-pass is red and nothing acts on
the class.

| Class | Meaning |
|---|---|
| `pass` | the runner exited 0 |
| `product` | a finding or a leak; also a hang (deadline 124/137) |
| `infra` | the runner itself wrote its infrastructure marker (`B1-LANE-INFRA` and its siblings, exit 75 in six runners today) |
| `harness` | usage or harness misuse (exit 2) |
| `unproven` | an instrument could not see (scanner, wire oracles, egress gate 3/4) — and **any code no row maps** |

Classification is by (runner, exit code, the marker that runner wrote), never
by the number alone: exit 3 means infrastructure in `ios-sim-lib.sh`, the
launch gates and the photo-ui runner, and "unusable instrument" in
`scan-logs.sh`, the wire oracles and the egress gate. One closed class set
serves both platforms; `lane.sh --self-test` has a row per runner.

**No new retry.** The first draft proposed one automatic in-job retry on an
`infra` verdict. Validation rejected it, on the repository's own rule:

- The two mechanisms the repo accepts both act only when **no test ran**: the
  iOS pre-test stall ("the ONE signature admitted", `ios-flake-lib.sh:76-78`),
  and the build retry.
- Exit 75 in the FGS, real-GPS and provider-toggle runners is set **after**
  the drive, on proof that `system_server` restarted
  (`run-b1-fgs-publish.sh:2479-2496`). A Haven regression that exhausts the
  emulator can produce that restart; a retry would turn it green.

So a device fault stays red and is re-run by a person, as today. What changes
is that the red is labelled, and the re-run costs one short lane job. A
narrower retry (only when the emulator action failed before any lane code ran)
is left as owner decision D3; nothing in the design depends on it.

## A.5 Meta-guards — every invariant kept

(i) = true by construction; (ii) = kept, re-pointed; (iii) = unchanged. Rows
1–14 are guards under `scripts/ci/`; rows 15–20 are workflow-text parsers that
live in harness self-tests and in the release-wiring guard, which the first
draft missed.

| # | Guard | Invariant | New home |
|---|---|---|---|
| 1 | check_e2e_step_timeout_ordering (C1-C6) | inner deadline < step cap < job cap; boot timeout set; job cap ≥ Σ step caps + measured uncapped | **(i)** caps are computed by `lane.sh plan` from `deadline_min`/`uncapped_min`; proof = `lane.sh --self-test` asserting the inequalities for every row + the guard run once over the single template. **(ii)** still parses the launch gate, soak and iOS files as today. Not dropped |
| 2 | check_e2e_lane_budget + manifest | Σ of every wait a runner can take ≤ its deadline | **(ii)** wait-site analysis of `run-*.sh` unchanged; the deadline is read from `lanes.json` instead of workflow text; `reaper <wf>::<job>` rows (e2e_lane_budget.manifest:436-438) are re-keyed by lane id. Not dropped |
| 3 | check_logscan_wired_everywhere | every capture scanned before echo/upload; no `set -x`; needle rotate/discard; proxy profile declared | **(ii)** rule (b) "uploaded ⇒ scanned" is re-pointed at `lane.sh`'s one staging function (A.4) with a fixture per sink class that plants a needle and asserts the file is deleted and the lane red; rules (c)(d) and `RUNNER_PINS` (:215-240) stay for the runners themselves; `MIN_CAPTURING_JOBS` (:206) **stays a literal**, re-counted by hand in the commit that moves lanes. Not dropped |
| 4 | check_wire_oracle_lane_reachable | proxy lanes run the whole oracle chain after the drive, one sentinel end to end; the set of un-proxied lanes is pinned | **(ii)** a row with `wire-proxy` must list all four wire oracles and `logscan_profile: proxy` (schema rule); `KNOWN_UNWIRED_LANES` set-equality is kept, keyed by lane id; the sentinel chain is followed build-info → finish. Not dropped |
| 5 | check_android_sdk_provisioned (P1-P9) | provision before the emulator with matching args; `-no-window`; `require-adb.sh`; build tree released before provisioning | **(i)** one template, one `matrix.api/image` feeding both steps (P1-P6), constants (P7, P9); P8 is moot in lanes (no build) and kept for the launch gate. **(ii)** guard runs over the template + launch gate. Not dropped |
| 6 | check_gradle_build_hardened (G1-G6, C3-C8) | every Gradle build offline from the run's verified set, through the one wrapper | **(ii)** applies to `android-build.yml`, build-check, launch gate; lanes no longer build, which the guard asserts (no builder in the lane template). Not dropped |
| 7 | check_live_sync_define_declared | every app build declares `HAVEN_LIVE_SYNC` | **(ii)** schema rule: every row's `env` has it; build scripts' refusal of an unset value unchanged. Not dropped |
| 8 | check_location_lanes_ready | a runner that seeds a GPS fix calls `location_ready_after_gms_restart`, or `location_ready` with a stated exemption | **(iii)** parses scripts, not YAML |
| 9 | check_m7_background_delivery_assertion | the catch-up lane asserts delivery (`M7_REQUIRE_DECRYPT=1`) | **(ii)** reads the `background-catchup` row's `env` |
| 10 | check_all_jobs_passed | a skipped/cancelled job is never green; verdict needs every job | **(iii)** for static jobs (`verdict.needs` still names every `ci.yml` job, the lane callers included). **Plus** a literal list of lane ids pinned in the script, compared by equality with `lanes.json`: removing a lane takes two edits, as removing a job does today. `lane.sh plan` refuses to emit a set that differs |
| 11 | rerun_runner_losses | a runner-loss re-run only for named egress-blocked steps within their caps | Removed: no job is re-run automatically (D7) |
| 12 | check_privacy_invariants rule 6 (`#workflow=e2e-android.yml`) | a cited oracle's failure reddens a job on the PR path | (as built, §8.11: rule 6 reads the rendering, whose `finish` step shows each row's oracles, and there is no `--list-oracles`) **(ii)** the citation text stays (the file keeps its name). New definition, same strength: (a) the workflow's `lane.sh finish` step is enabled, carries the standard `if:`, is not `continue-on-error` and has no `\|\|`; (b) the cited script is in the dispatch table as printed by `lane.sh --list-oracles`, for at least one row the unfiltered `ci.yml` plan emits; (c) `lane.sh --self-test` proves, for **every** table entry and for the scan, that a stub returning 1, 2, 3, 4 or an unknown code, and a missing result record, each make `finish` and `judge` exit non-zero, and that an entry the loop never invokes fails the self-test. Fixtures: listed but not dispatched; listed only on a nightly row; `continue-on-error` or `\|\| true` on the step |
| 13 | check_wire_proxy_test_only (`e2e-*.yml`) | no raw journal upload; no lane chooses the scanner binary (rule 7) | **(ii)** the upload ban is checked on the staging function (A.4); rule 7 is extended to `lane.sh`, `ios-batch.sh` and the runners outside self-test code: the scanner path has one writer, `prepare`, after the sha256 check |
| 14 | check_diag_scan_exit_codes (E1-E3) | rc 1 means leak only; unscannable keeps its own rc | **(ii)** re-pointed at `lane.sh finish`'s one implementation, proved by its self-test; still runs over the remaining workflows. `MIN_STEPS` stays a literal re-counted by hand, never re-derived to whatever passes |
| 15 | check_sqlcipher_logger_omitted (`STIMULUS_LANES`, :68) | the two core lanes scan with the logger rule on and drive `e2e_combined` | **(ii)** reads the `core-*` rows (`HAVEN_LOGSCAN`, targets) instead of workflow text |
| 16 | app-egress-gate.sh self-test (:938-960) | arm after the host guard and before the drive; collect in the drive step; the verdict a step of its own | **(ii)** asserts the same order inside `lane.sh drive` and the `app-egress-verdict` table entry |
| 17 | run-relay-management.sh self-test (:455-490) | `FAULT_RELAYS`, the drive command, built = driven targets | **(ii)** reads the `relay-management` row |
| 18 | drive-log-lib.sh `--check-manifest` (:1028-1079) | no end markers for a target nothing drives | **(ii)** driven targets come from `lanes.json` |
| 19 | app-install-lib.sh `--check-installs` (:422) | every install goes through the barrier helper | **(ii)** globs the runners and `lane.sh` |
| 20 | check_release_launch_gated G9, G10, G13 and its fixtures (:232-235, :402, :474-476) | SDK floor on the iOS build; iOS jobs on the TestFlight runner and Xcode; mixed-version exchange in the suite job | **(ii)** re-pointed at the merged `ios-build` job and the batch workflow (Appendix B.6); G13 unchanged |

Also touched: the resume and catch-up self-tests compare their
`*_EMULATOR_OPTIONS` constants with the workflow's `emulator-options` verbatim;
they compare with the row's derived options instead.

## A.6 Launch gate (Android)

`launch-gate-android.yml` is unchanged: release bytes, AOSP api34 + api35,
digests, release wiring G1-G14, and **its own in-job scanner build**. It is
also called from `release-build.yml:289` and from the dispatch workflow, where
no tooling artifact exists; the release run must take the path CI ran.

## A.7 Failure signatures → structural answer

| Signature (log analysis) | Count | Answer | Left over |
|---|---|---|---|
| Docker Hub pull of strfry failed in every lane | 16 jobs, 1 incident | image obtained **once** per run (A.3; mechanism decided by a canary) | one pull per run can still fail — it then fails one job, before any lane starts |
| `gradle-deps` 2 GB download hit its 7-min cap | 2 | lanes no longer download it; 2 build shards + build-check + launch gate do (≈ 21 → 6 downloads) | the cap can still bite those 6 |
| `subosito/flutter-action@v2` unresolvable | 7 (Android share: 4) | pin actions by SHA (plan-wide) | GitHub outage of the action host |
| Plugin Portal during gradle-deps resolve | 1 | unchanged (one job; reuses main's set for 90 days) | remains |
| NDK linker crash in a lane build | 1 | 16 cold builds → 2 | 2 exposures instead of 16 |
| system_server death / DeadSystemException | 3 | labelled `infra`; **no retry** (A.4) — the re-run is one short lane job | still red, re-run by a person |
| Play-services reap → FGS cadence fail | 2 | **none** — possibly a product recovery gap; stays red | remains, by design |
| Harness reads a marker/job state once (resume K/W, photo-ui, B6 probe, B9 hold) | 6 | **none in phase 1** (runners untouched). Phase 2: one polled wait helper | remains |
| Resume "did not publish within 300 s" (unknown) | 3 | none | remains |

Honest summary: this section removes the fan-out of network faults and 14
build exposures, and labels device faults uniformly. It does **not** fix
harness races or unexplained product-timing reds.

## A.8 Adding an Android lane

**Before** — 12-18 files: a ~400-line workflow; `ci.yml` job + `verdict.needs`;
the runner; often a build script; `e2e_lane_budget.manifest`; `RUNNER_PINS`;
`KNOWN_UNWIRED_LANES`; a `repo-guards.yml` self-test step; `HOST_BLOCKED_STEPS`
if guarded; `host-needles.sh` + its Rust tie test; marker/skip lists; a
measured `job-uncapped-minutes` line; CLAUDE.md and troubleshooting docs.

**After** — always: (1) one row in `tooling/e2e/lanes.json`; (2)
`tooling/e2e/ci/run-<lane>.sh` with its `--self-test`; (3) the `IT` target;
(4) its id in the one pinned lane-id list (A.5 row 10) and the hand-counted
capturing-jobs floor. When they apply: (5) wait-site claims in
`e2e_lane_budget.manifest`; (6) `host-needles.sh` values + tie test; (7)
marker/skip rows; (8) one line in the lanes doc. No workflow YAML and no
`ci.yml` edit. Two pinned literals remain, deliberately: they are what makes
removing a lane a two-edit change.

## A.9 Risks

| Risk | Mitigation |
|---|---|
| A lane drives an APK built from other inputs | `build-info.json` carries commit SHA + hash of the row's `env`; `prepare` refuses a mismatch (harness, red) |
| The oracle loop moves from YAML steps into bash, where a dropped call is invisible to a YAML parser | no verdict-bearing step is `continue-on-error`; one dispatch table read by execution; a self-test row per oracle and exit code (A.5 row 12); the `judge` backstop requires a pass record per listed oracle; a **red drill** per lane class before its old workflow is deleted (§5) |
| A lane is removed, or its `release_gate` flag flipped, by one manifest edit | the lane ids and `REQUIRED_JOBS` stay literal lists outside the manifest, compared by equality (A.5 row 10, A.2) |
| The template becomes a single point of failure for 16 lanes | it is ~70 lines with no logic; migrate one lane first (clock-skew), run old and new side by side for N green runs, then move lanes in batches; old workflows are deleted only after parity |
| Artifact reuse on re-run does not behave as assumed | canary before migrating; fallback is in-job build with the same `lane.sh` |
| Per-run artifact volume (~2.5 GB APKs + tools) | 3-day retention; public-repo storage is not billed; download per lane is ~0.1 GB vs 2 GB today |
| Guards re-pointed incorrectly lose teeth | each re-pointed guard keeps its self-test and gains a fixture for the new shape **in the same commit** that moves its first lane; no guard is deleted in phase 1 |

**Not verified:** artifact availability to re-run attempts; whether a
`docker load`ed image answers to its digest reference; whether a sibling job
can replace a same-run artifact (hence the digest as a job output); define
carry-over across consecutive `flutter build apk` runs in one tree; exact
`uncapped_min` per lane (copied at migration); emulator-runner default
cores/RAM; debug APK sizes beyond the one recorded artifact.

## A.10 Objections to the given decisions

1. **Decision 3 says lanes "need no Java/Gradle-deps/Rust/NDK" — true, but
   they still need the Flutter SDK and one `pub get`.** `flutter drive` is the
   driver. Shipping `.dart_tool` + a pub cache in the tools artifact would
   remove pub.dev from lanes too; I left it out as not worth the fragility.
2. **"Workflow YAML holds no logic" cannot be one `lane.sh` call**: the
   emulator lives only inside the action's step, so the entry point needs
   `prepare` / `drive` / `finish` / `judge` phases. The YAML still holds no
   *lane* logic.
3. **Idle-pool wall-clock for Android does not improve** (≈ 48–51 → ≈ 50–52
   min est.). The honest claim for this section is compute, failure exposure and
   re-run cost — not speed. Android speed comes only from dropping `needs:
   rust` on the build (included above) or a third shard (−5 min).

---

# Appendix B — iOS and macOS lanes

Scope: the 11 macOS jobs of one `ci.yml` run (8 simulator E2E jobs, the iOS launch gate, build-check iOS, cross-check Apple). No oracle is rewritten; every proof listed in the iOS inventory survives. All minute figures are **estimates derived from the measured medians / one measured green main run (49990216024)** unless a file:line is cited.

## B.0 Objections to the starting brief (read first)

1. **"≤5 macOS jobs" is not reachable with exact release-gate semantics and today's retry budgets.** GitHub's 360-min job cap is checked arithmetically (job cap ≥ Σ step caps, `check_e2e_step_timeout_ordering.sh` C6), and each lane's step cap is `2 × attempt + slack`: bg-publish 145/139 (`e2e-ios-background-publish.yml:601-605` (deleted, §8.17)), core 65/95 + mirror 45 (`e2e-ios.yml:377,510` (deleted, §8.17)), B7 95 (`e2e-ios-auth-tier.yml:186` (deleted, §8.17)), B4 75 (`e2e-ios-real-gps.yml:214` (deleted, §8.17)). Fixed per-job caps are ~95–115 min (logscan 10, prebuild 35, relay 15, proxy 20, boot 15, uncapped ~6, post steps). So at most ~245 min of lane step caps fit in a job: two bg-publish legs (290) do **not** fit without restating their attempt budget. The honest floor is **8 jobs with no budget change, 7 with one restated budget, 6 only with a stricter release gate**.
2. **Batching alone saves roughly 7–15 % of macOS minutes, not ~30 %.** A merged lane saves only the fixed part of its old job (~22–25 min: setup + cold build + boot) minus an incremental rebuild of 3–9 min (measured since over 64 lane jobs: a median of 334 s for a lane's first one, 152–568, and 181 s for a second, 110–292; 68 macOS-minutes a run. The first is slow whether its settings equal the prebuild's, 332 s, or not, 391 s). Lane drive time (~175 min) + diagnostics (~35 min) + launch gate (~50 min) is 53 % of the 486 and is untouched by this section.
3. **Idle-pool wall-clock barely moves** (≈95–111 min vs ≈100–125 today): one run never needed more than 5 slots for long. The gain is throughput under contention and two fewer boots/builds of failure exposure.
4. Use **static `ci.yml` callers per iOS batch**, not a dynamic matrix: batches are few, and `check_ci_verdict.sh:144` refuses computed job names for release gating.

## B.1 Verified facts the batching rests on

**(i) The second bg-mirror run is a duplicate.** The mirror step pins `HAVEN_LIVE_SYNC: "false"` and `HAVEN_WIRE_SENTINEL: ""` in both callers of `e2e-ios.yml` (deleted, §8.17) ("poll-path in BOTH lane variants", `e2e-ios.yml:509-532` (deleted, §8.17)). The target (`haven/integration_test/ios_bg_mirror_test.dart`, 124 lines) imports only `backgroundCatchupEnabled` and `writeCatchupEnabledMirror` (lines 36-39) and asserts the NSUserDefaults read-back and two teardown channels. Same compiled defines, same assertions, same simulator image → the live-sync job's run (6.8 min measured) proves nothing the poll job's does not. **Run it once**, in the batch that holds core-poll. (Not a product promise lost: "mirror passes after a live-sync drive on the same simulator" is not a stated guarantee.)

**(ii) E2E builds were two-arch, the launch gate's was not** (since 2026-12-28 only the profile lane's is, B.7). `launch-gate-ios.yml:253-261` states it: Flutter's podhelper turns `ONLY_ACTIVE_ARCH` off for pods in Debug, so cargokit (`build_pod.sh:19-20`, `CARGOKIT_DARWIN_ARCHS=$ARCHS`) compiles Rust for x86_64 as well; the gate passes `ARCHS=arm64 ONLY_ACTIVE_ARCH=YES` (`:270-273`) and its Rust phase is 536–703 s vs "the E2E lanes' cold two-arch debug build" worst 1649 s. `prebuild-ios-app.sh:44-48` passes no arch setting (generic simulator destination). Answered since from Flutter's source: the later `flutter test -d <udid>` build inside the attempt is two-arch too. Flutter passes `ONLY_ACTIVE_ARCH=YES ARCHS=…` for a physical device only (`ios/devices.dart:549`, `mac.dart:445`); for a simulator it passes neither (`simulators.dart:566`), and only the Runner target narrows itself. The runners are Apple silicon (`runs-on: xcode-27 # Apple Silicon; arm64 simulator`, `e2e-ios.yml:86` (deleted, §8.17)), so an x86_64 slice is never executed. → experiment E1, adopted.

**(iii) State left on the simulator, and the between-lane reset.**

| Lane | Leaves behind | Evidence |
|---|---|---|
| core (poll/live), mirror | nothing device-wide; app removed by `flutter test`; uninstall-before (`run-ios-sim-scenario.sh:1658-1662`) | fake location service |
| B4 | When-In-Use grant; **device location set** to the B4 coordinate | `run-b4-ios-real-gps.sh:601-627` |
| B7 | two grant cycles; uninstalls at end | `run-b7-ios-auth-tier.sh:725-736,865` |
| bg-publish | grant per tier; location set + drip; Preferences launched over Haven; uninstalls at end | `run-ios-bg-publish.sh:2759-2866,3330` |

Reset at every lane boundary, each step **verified, not assumed**: `simctl terminate` Haven and `com.apple.Preferences`; `simctl uninstall`; `simctl privacy <udid> reset all <bundle>`; `simctl location <udid> clear`; `simctl keychain <udid> reset` (the launch gate does one per leg, `run-launch-gate-ios.sh:424`); assert state `Booted`. The terminate and uninstall happen in the finishing lane's `finish`, **before** its log export, so no line of that lane can be written after its needles are gone. `ios-core` holds only lanes that grant nothing (fake location service), so a reset that silently did nothing cannot change them. `ios-location` holds two lanes that both grant: there the reset is load-bearing, and the batch self-test asserts that the second lane starts from "not determined" location authorization. What a batch gives up is stated in B.9: on a fresh simulator a red is attributable to its lane alone; in a batch that rests on the reset. Whether any auth-tier, real-GPS or background-publish assertion depends on Keychain or TCC freshness beyond this was **not verified**; it is a phase-5 entry check per lane.

Shared host paths that collide when two lanes share a job, and the fix:
- `/tmp/flutter-ios-test.log` is one fixed path truncated per invocation (`run-ios-sim-scenario.sh:1478`; `e2e-ios.yml:466-470` (deleted, §8.17)), and preserved copies are named by scenario — two bg-publish legs share a name. → after each lane's scan, move its files to `$RUNNER_TEMP/lanes/<lane-id>/`.
- Retry verdict files are `/tmp/haven-ios-retry-verdict-<scenario slug>` (`ios-flake-lib.sh:509-518`). → set `HAVEN_IOS_RETRY_STATE_DIR` per lane (the override exists).
- Needle manifest is `<needle_dir>/<run_id>-<attempt>.needles.json`, written `create_new` (`logscan-gate.sh:215-216,232-233`; `e2e-ios.yml:153-155` (deleted, §8.17)) in the constant `/tmp/haven-soak/needles`. → per lane: `rotate-needle-dir.sh` before the first capture (it removes `*.needles.json`), and the lane's **upload scan runs before the next lane's rotation**. Host needles are identical for every lane (`host-needles.sh:208-233`), so no lane loses a needle by sharing a job.
- `log collect` is device-wide from boot (`e2e-ios.yml:842` (deleted, §8.17)). → record a lane start instant and export with `log show --archive … --start <instant>` (works at export time whatever `log collect` supports); `finish` asserts the export's earliest timestamp is at or after that instant, else it deletes the export and fails as an unusable instrument — a sink must never span two lanes while only one lane's needles exist (`scan-logs.sh:273-279` refuses two manifests). The 64 MiB `tail -c` cap then applies per lane, which is strictly more coverage of the lane than today's "last 64 MiB of the job".

**(iv) Checkpoint rule.** `ios_sim_checkpoint` re-boots only at the job's first checkpoint; once the marker reads `handed`, a non-Booted simulator is `IOS-SIM-LOST` rc 1, "an app has run on it … so its loss is not attributed to infrastructure" (`ios-sim-lib.sh:198-262`). In a batch that would turn a simulator death during lane 2's incremental build into a product red. Change (small, in `ios-sim-lib.sh`): add `ios_sim_lane_boundary <udid>` — at lane END, read the state; not Booted → the loss is attributed to **the lane that just ran** (its result is red, exactly today's rule); then boot again with `boot-ios-sim.sh` for the next lane (a fresh boot before the next lane's app has run is not a retry of anything). Booted → delete the `first-checkpoint` marker, so the next lane has its own one re-boot "before any app ran". Per-lane price is the existing `SIM_CKPT_PRICE_SECS=300` (`:85`), already inside each lane's attempt overhead (check 15). Self-test fixtures 17 → +4.

**(v) Ports.** core uses 7777/7778(gated) + proxy 7788–7792; profile uses 7777 + 7778–7780 + 3000–3002. Lanes run sequentially and each attempt already starts its own servers in its command chain (`e2e-ios.yml:428-435` (deleted, §8.17)); the boundary must **stop** the previous lane's servers and assert the ports closed (today only job-end teardown does). No clash once that is done.

**(vi) Cap arithmetic** (existing step caps, no restating): core-poll 65 + mirror 45 + core-live 95 = 205, fixed ≈ 120 (incl. proxy and two oracle/diag passes) → **325 ✓**. B7 95 + B4 75 = 170 + ≈100 → **270 ✓**. bg-publish pair 145+145 = 290 + ≈105 → **395 ✗**. Restating is needed only for the pair: attempt 2 is admitted solely on the proven pre-test stall (`ios-flake-lib.sh:600-621`), whose watchdog fires 300 s after "Xcode build done"; if attempt 2 is granted only when attempt 1 ended within a **stall cap of 30 min** (incremental rebuild worst 651.8 s + checkpoint 300 s + watchdog 300 s + teardown), the lane cap becomes 30 + 70 = 100, pair 200 + 105 = **305 ✓**. That is fail-closed and slightly stricter than today (a stall after a >30-min build is no longer retried). Deferred to phase 2.

## B.2 Recommended layout

| Job (static caller) | Lanes, in order | Est. min | Job cap |
|---|---|---|---|
| `ios-build` (built, §8.15) | device debug build + native pins + SDK floor + SQLCipher probe + `cargo check` darwin & ios | ~16 | 60 |
| `launch-gate-ios` | unchanged | 49.5 (median) | 360 |
| `ios-profile` | profile | 43 (median) | 135 |
| `ios-core` | core-poll → mirror → core-live | ~72–84 | 325 |
| `ios-location` | B7 → B4 | ~74–83 | 270 |
| `ios-bgp-*` ×3 (phase 1) | one leg each | 59 / 60 / 62 | 230/230/224 |
| *(phase 2)* `ios-bgp-live` + `ios-bgp-poll` | two live legs → one job | ~97–106 + 62 | 305 / 224 |

Phase 1 = **8 jobs, ≈ 436–450 macOS-min (−7 to −10 %)**; phase 2 = **7 jobs, ≈ 412–431 (−11 to −15 %)**. Derivation: merged lane = old job median − its fixed part (22–25 min in the green run) + an incremental rebuild + its own diagnostics; mirror duplicate −6.8. The incremental rebuild is the soft number. `prebuild-ios-app.sh:10-17` records 107–158 s from one earlier run; two failure logs in the measured window show 495 s and 549 s for an in-attempt rebuild after a warm prebuild; the green run's mirror step (rebuild **and** run, different target and defines) took 3.2 and 6.8 min. The ranges above use 3–9 min.

A batch input may also name a single lane (a one-lane batch): that is how `e2e-nightly.yml`'s `filter` runs one iOS lane alone (built, §8.16).

Alternatives considered: folding profile into `ios-core` (−22 min, **release gate becomes stricter**: both core flows would gate a release) — not proposed; three lanes + in one job everywhere (re-run blast radius ~100+ min per red lane) — rejected; all three bg-publish legs in one job — exceeds 360 even restated.

## B.3 Batch workflow and runner contract

Keep `nick-fields/retry` and step-level caps (the guards and the runners' own "refuse attempt 2 unless the verdict says retryable" gate are built on them). The reusable workflow has **three fixed lane slots**; a `plan` step reads `tooling/e2e/lanes.json` and outputs each slot's lane id and minutes.

```yaml
# .github/workflows/e2e-ios.yml (sketch)
on:
  workflow_call:
    inputs:
      batch:   { type: string, required: true }
      job_cap: { type: number, required: true }   # held == manifest arithmetic by lanes --lint
jobs:
  batch:
    name: batch
    runs-on: xcode-27
    # job-uncapped-minutes: <measured>
    timeout-minutes: ${{ inputs.job_cap }}
    env: { HAVEN_LOGSCAN: "true", FLUTTER_SUPPRESS_ANALYTICS: "true" }
    steps:
      - { name: Checkout, id: checkout, uses: actions/checkout@<sha> }
      - { name: Select Xcode, uses: maxim-lobanov/setup-xcode@<sha>, with: { xcode-version: latest-stable } }
      - name: Plan the batch
        id: plan
        run: bash tooling/e2e/ci/ios-batch.sh plan "${{ inputs.batch }}" >> "$GITHUB_OUTPUT"
      - name: Toolchains, scanner and host tools   # built in-job, as today: the Linux tool artifacts do not run on macOS
        timeout-minutes: 30
        run: bash tooling/e2e/ci/ios-batch.sh setup "${{ inputs.batch }}"
      - name: Pre-build the iOS app (cold, before the simulator boots)
        timeout-minutes: 35
        run: bash tooling/e2e/ci/ios-batch.sh prebuild "${{ inputs.batch }}"
      - name: Boot iOS simulator
        id: sim
        timeout-minutes: 15
        run: bash tooling/e2e/ci/boot-ios-sim.sh
      # ---- slot 1 (slots 2 and 3 are the same three steps, guarded by steps.plan.outputs.laneN != '') ----
      - name: Lane 1 — ${{ steps.plan.outputs.lane1 }}
        id: lane1
        if: ${{ !cancelled() && steps.sim.outcome == 'success' }}
        timeout-minutes: ${{ fromJSON(steps.plan.outputs.lane1_step_cap) }}
        uses: nick-fields/retry@<sha>
        with:
          timeout_minutes: ${{ fromJSON(steps.plan.outputs.lane1_attempt) }}
          max_attempts: 2
          command: bash tooling/e2e/ci/ios-batch.sh attempt "${{ steps.plan.outputs.lane1 }}" "${{ steps.sim.outputs.udid }}"
      - name: Lane 1 — oracles, diagnostics, scan, stage
        if: ${{ !cancelled() && steps.checkout.outcome == 'success' }}   # the standard guard condition, nothing added
        timeout-minutes: 20
        run: bash tooling/e2e/ci/ios-batch.sh finish "${{ steps.plan.outputs.lane1 }}" "${{ steps.lane1.outcome }}"
      # ---- end slot ----
      - name: Upload scanned lane artifacts
        if: ${{ failure() }}                        # as today
        uses: actions/upload-artifact@<sha>
        with: { name: "e2e-ios-${{ inputs.batch }}-${{ github.run_id }}-${{ github.run_attempt }}", path: "${{ runner.temp }}/lanes/" }
      - name: Batch verdict
        if: ${{ always() }}
        run: bash tooling/e2e/ci/ios-batch.sh verdict "${{ inputs.batch }}"
```

`ios-batch.sh` contract (one new script, ~300 lines + self-test; it only sequences existing scripts):
- `attempt <lane>` = lane-boundary reset (first attempt only) → export the lane's env/defines from the manifest → start the lane's servers → `rotate-needle-dir.sh` → proxy if declared → the lane's **existing** runner (`run-ios-sim-scenario.sh` / `run-b4…` / `run-b7…` / `run-ios-bg-publish.sh`). Byte-for-byte the command chains in today's YAML.
- `finish <lane> <outcome>` = the lane's oracles through the same dispatch table and loop as Android (A.4; the 112-line "Assert wire privacy invariants" block and its evidence capture are **moved verbatim** from `e2e-ios.yml:472-821` (deleted, §8.17)) → stop servers → terminate and uninstall the app → windowed `log show` exports → `scan-logs.sh` with the lane's typed sinks (leak rc 1 deletes the files and reds the lane on a green drive too, as `e2e-ios.yml:862-905` (deleted, §8.17)) → stage through the closed-world function of A.4 into `$RUNNER_TEMP/lanes/<lane>/` → discard needles → `ios_sim_lane_boundary` → write `<lane>.result`. **Exits non-zero on any oracle or scan failure**; a skipped lane is recorded `not-run`, which is red. A leak is judged before retry classification, as today ("a leak is never infrastructure, and must never be re-rolled", `run-ios-sim-scenario.sh:1690`).
- `plan` emits a numeric cap for an unused slot, so no `fromJSON('')` is ever evaluated.
- A red lane **never** stops later slots (`!cancelled()`, not `success()`); only a simulator that cannot be booted again marks the remaining lanes `not-run (infrastructure)`, which is red.
- Results use the one closed class set of A.4 (`pass` / `product` / `infra` / `harness` / `unproven`), classified by the runner's exit code **and** the marker it wrote: iOS infrastructure is exit 3 with `IOS-SIM-INFRA` (`ios-sim-lib.sh:207-250`), while exit 3 from `scan-logs.sh` is an unusable instrument. `verdict` prints one table to `$GITHUB_STEP_SUMMARY` and one `::error title=<lane>::` per red lane. Every non-pass is a red job; the class only names it.

## B.4 Release-gate wiring (identical semantics)

Today's iOS gate jobs (`check_ci_verdict.sh:59-81`): `Cross-Platform Compile / Apple (macOS + iOS)`, `E2E Public Profile (iOS) / e2e_profile_ios`, `Launch Gate (iOS) / Simulator launch, relaunch and upgrade`.

- Launch gate: workflow, job name and steps **unchanged** → G4–G8, G11, G14 of `check_release_launch_gated.sh` unchanged.
- Profile: `ci.yml` caller `ios-profile` (`name: E2E iOS (profile)`) → `REQUIRED_JOBS` entry becomes `'E2E iOS (profile) / batch'`. The proof set gating a release is the same lane, alone in its job, with the same single-signature retry it has today and no other.
- `check_ci_verdict.sh` change: gating is keyed by workflow **file** (`GATE_WORKFLOWS`), and one reusable workflow now serves gate and non-gate callers. Add `GATE_CALLERS` (ci.yml job keys) and derive names for those callers only; keep the computed-name refusal (`:144`). Fixtures 21 → +3 (a non-gate caller of the same file is not required; a gate caller missing is red; a renamed caller is drift).
- `ios-build` (B.5) carries the Apple cross-check, so the required name changes to its new display name. **This makes the gate stricter by the device debug build + SDK floor + SQLCipher probe** — all three are repeated on the TestFlight archive by `release-build.yml` itself. Exact-semantics alternative: do not merge (costs ~3 macOS-min and one slot). Owner decision D4.
- `DEADLINE_SECS` comment (`:86-90`) is sized to the 135-min profile job: unchanged. ***Not so:*** *the batch's cap is 237 (§8.14), so the deadline is set anew (§8.17).*

## B.5 The merged build-only job

**Built 2026-12-29 (§8.15 has what differs); the two old jobs are gone (§8.17).**

build-check `ios` proves: shipped-default device build compiles (`flutter build ios --debug --no-codesign`, intent token `HAVEN_LIVE_SYNC-INTENT: production-default`), SDK floor from the bundle (G9), SQLCipher logger absent from the device artifact. cross-check `apple` proves `cargo check` of `rust_builder` for `aarch64-apple-darwin` (the only darwin compile anywhere) and `aarch64-apple-ios`. The merged job runs **all of those commands unchanged**, in one job, sharing checkout/Xcode/Rust/cache setup (the two target dirs differ, so no compile is shared; saving ≈ setup only, ~3 min estimated, under one measured, §8.15, plus a slot). Also fixes the inventory's gap: wrap the config pass in `retry_on_network_failure.sh` as `prebuild-ios-app.sh:44` does. G9 must be re-pointed at the new file/job; G10 (same runner label and Xcode as TestFlight) holds by construction but its job-detection predicate must be re-read against the new files (done, §8.15). The job no longer `needs: gradle-deps` (today a Gradle-deps failure skips an iOS build that never used it).

## B.6 Guard migration (no invariant dropped)

| Guard | Invariant | After |
|---|---|---|
| `check_ios_background_publish.sh` 15 | per attempt: 27-min overhead + drive `Timeout(40/37)` ≤ attempt 70/67, polarity keyed on live-sync | **Re-pointed**: reads the three legs' `attempt_minutes` from `lanes.json` instead of the first `timeout_minutes:` expression (`:1658-1760`) |
| …check 18 | three legs; a `live_sync:false` leg exists and is when-in-use (`:1910-1942`) | **Re-pointed** to manifest rows |
| `check_e2e_step_timeout_ordering.sh` | inner < step < job; C6 job ≥ Σ steps + uncapped | **Re-pointed**: simulator-step marker becomes `ios-batch.sh attempt`; Σ is computed from the manifest and compared with `job_cap` in `ci.yml` (≤ 360) |
| `e2e_lane_budget.manifest:517-521` `unbudgeted` rows | macOS attempts are bounded only by `nick-fields/retry` | **Re-pointed**: one row per batch; the acceptance rule (retry step on an `xcode-NN` runner) is unchanged because the retry step is kept |
| `check_logscan_wired_everywhere.sh` | every capture scanned before echo/upload; uploaded `.log` was a `--sink`; `RUNNER_PINS` (`:215-240`) | Runner pins **unchanged** (runners untouched). Upload rule **re-pointed** at the closed-world staging function (A.4), one mutation fixture per banned shape. `MIN_CAPTURING_JOBS` stays a literal, re-counted by hand in the commit that merges jobs — the count falls because jobs merge, not because scans stop |
| `check_wire_oracle_lane_reachable.sh` | proxy start, port 7788, oracle after proxy and drive, one sentinel binding, stop under always | **Re-pointed** to follow `ios-batch.sh` + the manifest's `oracles` field; `KNOWN_UNWIRED_LANES` keys become lane ids |
| `privacy_invariants.json` `#workflow=e2e-ios.yml` (6 citations: scan-logs ×4, wire-journal, wire-planes) | cited oracle really runs on the PR path | **Citation unchanged** (the batch workflow keeps the name `e2e-ios.yml`); rule 6 takes the definition of A.5 row 12, applied to each slot's `finish` step and `ios-batch.sh --list-oracles` |
| `check_live_sync_define_declared.sh` | every app build declares `HAVEN_LIVE_SYNC` | **By construction**: the manifest schema requires `live_sync` per lane; `prebuild-ios-app.sh` already refuses an unset value (`:34-37`) |
| G9 / G10 | SDK floor on the device build; runner/Xcode parity | G9 reads the new job, alone since §8.17; G10 finds it as it stands (§8.15) |

## B.7 Experiments (not assumed by the arithmetic above)

| # | Change | Est. saving | Risk | Measure |
|---|---|---|---|---|
| E1 (**adopted 2026-12-28**, below) | `ARCHS=arm64` in every simulator build of a lane (`FLUTTER_XCODE_ARCHS=arm64` in the job's environment) | 4–8 min per cold build × 6–7 | changes build settings the later `flutter test` build compares → may force a full rebuild (the reason `prebuild-ios-app.sh:23` avoids `--no-codesign`) | one dispatch run: cold build seconds and the attempt's "Xcode build done" seconds, before/after |
| E2 | (before it: main run 51817294543 saved 18.5 GiB of caches into the 10 GB store, and 53 of 64 iOS lane jobs restored nothing; a hit saves 90 s of tool builds) cache cargokit's Rust target dir (deps only), one shared key for all simulator jobs, saved on main | 5–8 min per cold build | 10 GB cache budget; fingerprint misses make it a no-op; must keep the cargokit flags so the SQLCipher probes still describe what ran | cache size + hit rate over 10 runs; probe still green |
| E3 | build host tools (logscan, local-relay, wire proxy, local-blossom) once in `ios-build`, share as artifact | 2–4 min per sim job | artifact download adds a network touch | step seconds |
| E4 | pin Flutter on iOS lanes to the Android pin | none (removes a float) | none | — (done 2026-12-20: every job installs `flutter_pin.env`'s SDK, §8.5) |
| E5 | `log show --start` windows also shrink the 5–6 min bg-publish diagnostics | 2–3 min per leg | export must still cover the app's whole life in the lane | export sizes; scanner floors still met |

E1 and E2 both remove cold Rust compile time, so their savings overlap and must not be added.

**E1: result and decision (2026-12-28).** Run 52260784974 built and drove the background-mirror scenario in two jobs that differed in the variable alone (jobs 161613824825 and 161613825185, both green):

| | both architectures | arm64 alone |
|---|---|---|
| Cold build, Xcode's own time | 925.5 s | 469.0 s |
| of it cargo, arm64 / x86_64 | 444 s / 344 s | 360 s / — |
| The same build again | 54.2 s | 44.4 s |
| `flutter test -d <udid>`'s build | 178.1 s | 323.2 s, recompiling no Rust crate, pod or package |

The rule was fixed before the run: adopt if cargo's x86_64 pass takes at least 150 s (it took 344) and the cold build falls by at least 180 s once the two runners' speeds are evened out by their arm64 passes (it fell by 347). The feared full rebuild (the Risk column) did not happen. The last row is one pair, and says nothing either way: a lane's first rebuild varied from 152 to 568 s before E1, over 64 lane jobs.

- *What changed.* `FLUTTER_XCODE_ARCHS: arm64` in the environment of `e2e-ios.yml` (deleted, §8.17), `e2e-ios-auth-tier.yml` (deleted, §8.17), `e2e-ios-real-gps.yml` (deleted, §8.17), `e2e-ios-background-publish.yml` (deleted, §8.17) and the batch workflow (there from `plan`, §8.14). Flutter hands it to each xcodebuild it runs, so all builds of a job see the same setting. Tests, defines, scans and step caps are as they were. Estimate: about 34 macOS-minutes a run (range 21–45), 293 s for each of the seven old lane jobs, the mean gap inside one run between a lane's cold build and build-check's one-architecture one; less once batches share a cold build.
- *What keeps x86_64.* `e2e_profile_ios` still builds both, and a step after its pre-build fails unless the Rust static library, the framework linked from it and the app's `Runner` and `Runner.debug.dylib` each hold both (`lipo -archs`). It is the only place left that compiles or links `x86_64-apple-ios`: `cross-check.yml` checks `aarch64-apple-darwin` and `aarch64-apple-ios`, and build-check, the launch gate and TestFlight are arm64. The manual `e2e-live-sync.yml` (deleted, §8.16) ran `e2e-ios.yml` (deleted, §8.17) without the profile lane, so it no longer compiled x86_64, while every `ci.yml` run does. It is the profile lane because a release requires that one and no other simulator E2E lane (B.4). The slice is compiled, never run, as before.
- *What holds it.* `check_ios_simulator_arch.sh`: exactly one simulator lane builds both, it is the profile one, it runs that step, and the variable is `arm64` and nothing else everywhere else, a batch judged as it runs. Since §8.17 that one is the `ios-profile` batch (§8.14).

**E2 has not been tried.** In the arm64-only job the crates that are not Haven's were done after 216 s and compress to 468 MB, within the bounds set for trying it (at least 180 s, at most 700 MB). But one main run's saves do not fit the 10 GB store even without it: two saved 17.6 and 17.8 GB, and about 10.8 GB would be left once the old lanes' entries go. So it waits for that (§8.15).

## B.8 Reliability: each observed signature

| Signature (log analysis) | Containment | In-job "once on a re-booted simulator" sound? |
|---|---|---|
| `simctl` `devicePair` crash in `boot-ios-sim.sh` (×1) | 9 → 7/6 boots | **Consistent with the repo's rule** (no app has run; the evidence is simctl's own exception) — but it is a new admitted signature: owner decision D3 |
| XCUITest "does not have a process ID" / "Timed out attempting to launch app" (×4, launch gate) | none structural | **No.** A launch that fails is the launch gate's subject; without a crash report the two cannot be told apart. Remains a human re-run |
| Simulator refused to install the v0.1.19 baseline (×1) | none | **Not proposed.** The gate declines by design today, and the launch gate is a release gate |
| Runner lost under the pf egress block (×1 + cancelled ×3) | stays red until a person re-runs it (D7); DROP did not remove it | n/a (runner, not simulator). A narrower block would change what "offline" proves, so it is not proposed; the block opens between legs instead, while no Haven build is installed (docs/LAUNCH_GATE.md "Offline") |
| SDK header unreadable, "Invalid argument" (×1, twice on re-run) | none; a different runner is what clears it | **No** — same runner, same image |
| "No Xcode build settings have been found" (×3) | fewer in-attempt cold builds (prebuild is warm for every lane of a batch); since 2026-12-29 Flutter asks nothing between the boot and the end of the batch's cold build, which `xcodebuild` makes alone (§8.12), so no retry is needed for it | **Yes with positive evidence** (that exact tool line, no test started, simulator Booted) — but it widens `ios-flake-lib.sh`'s single admitted signature: owner decision D3 |
| `subosito/flutter-action@v2` unresolvable (×7 incl. Android) | pin every action by SHA; 11 → 7–8 jobs resolving it | n/a; fails before any step can retry |

The plan itself adds no retry. The two D3 candidates above both require evidence written before any test started; the two latent product bugs the analysis found (profile kind-0, FGS) would not have matched either.

## B.9 Before / after

| | Today | Phase 1 | Phase 2 | + E1/E2 if they hold |
|---|---|---|---|---|
| macOS jobs per run | 11 | 8 | 7 | 7 |
| Cold native builds | 11 | 9 | 8 | 8 (cheaper) |
| Simulator boots | 9 | 7 | 6 | 6 |
| macOS-min per run (est.; 486 is 2026-12-16, on 2026-12-24/25 it was 447) | 486 | ≈ 436–450 | ≈ 412–431 | E1: about 24 lower than phase 1, 20 than phase 2 (293 s for each lane job but the profile one, B.7); E2 not measured |
| Runs/day at 7200 min | 14.8 | 16.0–16.5 | 16.7–17.5 | — |
| Idle-pool wall-clock (est.) | 100–125 | 95–111 | 95–105 | 85–95 |

**Honest limits.** With several PRs open the pool is still saturated: batching is worth about 1.1–1.2× throughput. The larger levers lie outside this section — not starting the iOS batches for a change that provably cannot reach them, and fewer re-runs (each avoided re-run of a 50–60-min job is worth more than a merged lane). Batching also raises the cost of re-running one red lane to its whole batch (~70–95 min), and a red in a later lane is attributable to that lane only as far as the boundary reset holds; the lanes paired here failed 0–1 times in ~85 runs each, and the flakiest job (launch gate, 8/81) stays alone.

## B.10 Risks and unverified points

- `xcrun simctl privacy … reset all` on Xcode 27: it does not do what its help says. Without an app's id it leaves every location answer (§8.13), so the reset names the app, and its verification step, which found this, stays. `location clear` can be seen only to exit 0.
- Whether a leftover grant survives an uninstall: a location answer does not (§8.13); no other permission was measured.
- cargokit cache-ability (E2).
- The fixed part and the incremental rebuild come from one green run, two failure logs and `prebuild-ios-app.sh:10-17`; the totals are ranges for that reason.
- `simctl keychain reset` on Xcode 27, and whether `always()` steps run after a job-level timeout.
- `steps.plan.outputs.*` in a step's `timeout-minutes` / `with:` is standard expression evaluation at step start, but must be confirmed for `nick-fields/retry`'s numeric inputs (`fromJSON` used for that reason).
- Moving the 112-line oracle block from YAML to a script must be a verbatim move with its own self-test, or `check_wire_oracle_lane_reachable.sh` loses its chain.

---

# Appendix C — Guards, the unit tier, dependency checks, workflow files, migration

Scope: everything except the device lanes. Appendix A owns the Android lanes, the lane manifest
(`lanes.json`), build-once and `lane.sh`; Appendix B owns the iOS batches and release-gate naming.
Paths are relative to the repo root. "Measured" = from the Actions API sample taken 2026-12-17
(70 completed `ci.yml` runs, 91 attempts, 6,276 job rows). "Est." = estimate, not measured.

## C.0 Objections to the pre-set decisions (read first)

1. **Do not share `logscan` by artifact inside the unit tier (decision 2).** The whole
   `logscan tooling` job — fmt, clippy, tests, release build, self-test, mutation check — has a
   measured median of 1.6 min, so the release build alone is well under a minute. A shared
   artifact would force every consumer to `needs:` the producer (≈ +4 min start latency on nine
   jobs) and would rewrite two Rule-15 wiring guards (`check_logscan_wired_everywhere.sh` (i):
   a `HAVEN_LOGSCAN: "true"` job builds `tooling/logscan`; `check_wire_proxy_test_only.sh`:
   one job sets `HAVEN_LOGSCAN_BIN`). Net loss. Share host tools **only in the device tier**,
   where lanes already wait for a build job (Appendices A and B) and the artifact rides along free.
2. **Do not move guard scripts into a new directory (decision 1).** 44 citations in
   `docs/privacy/privacy_invariants.json`, the guards' own cross-references and the docs name
   today's paths. Register in place; the "known location" is a discovery rule, not a move.
3. **Merging `e2e-tooling` + `logscan-tooling` is low value.** It saves one job start and one
   cache key, and costs edits to `check_ci_verdict.sh` REQUIRED_JOBS (two pinned names,
   :75,:78), `check_wire_proxy_test_only.sh` and the skip-gate surfaces. Do it last or not at all.
4. **Do not fold `e2e-nightly.yml` into `ci.yml` as a `schedule:` trigger, and do not merge the
   two soak schedulers.** Both need job-level `if:`; a skipped job is red by design
   (`check_all_jobs_passed.sh:15-19`), and the soak schedulers are pinned by name in four places
   (C.4). The saving is ~150 lines.

## C.1 Guard registry + one runner

### Today (verified)
`repo-guards.yml` is 3,199 lines: jobs `guards` ("Static checks", :1094-1102) and `harness`
("E2E harness self-tests", :2564-2571), 168 + 50 guard steps, and 221 copies of
`if: ${{ !cancelled() && steps.checkout.outcome == 'success' }}`. "Every step runs" is that
copied line, policed by `check_repo_guards_step_conditions.sh`. The local hook
(`.githooks/pre-commit`) runs `run_source_guards.sh`, which regex-derives its list from the
workflow (`grep -oE 'bash scripts/ci/check_[a-zA-Z0-9_]+\.sh$'`, :60-63) and so silently omits
every self-test and every non-bare invocation.

### Convention (zero-line add)
Discovery, in place:
- every `scripts/ci/check_*.sh` → one **enforcing** row (`bash <path>`), group `static`;
- every script under `scripts/ci/` or `tooling/e2e/ci/` (`.sh`, `.py`, `.dart`) whose source
  handles `--self-test` → one **self-test** row; group `static` for `scripts/ci/`, `harness`
  for `tooling/e2e/ci/`.

### Exceptions: `scripts/ci/guards.manifest`
Line-oriented like the existing `e2e_lane_budget.manifest` (no parser dependency). Every
non-standard invocation that exists today, exhaustively:

| Directive | Rows needed today |
|---|---|
| `enforce-args <path> <args>` (bare run is not the static run) | `check_no_google_services.sh --static` (:1714), `check_vendored_current.sh --static` (:1726), `check_coverage_floors.sh --lint` (:1979), `tooling/e2e/ci/app-install-lib.sh --check-installs` (:2187), `tooling/e2e/ci/drive-log-lib.sh --check-manifest` (:2209) |
| `enforce-cmd <path> <wrapper>` | `check_privacy_invariants.sh`: the inline shell at :2485 (`--baseline-ref <PR base \| event.before>` after a `git fetch`, else `--no-ratchet`) moves into `scripts/ci/privacy_invariants_ratchet.sh`; flagged `network`. **The baseline must still reach it**: today the step takes `PR_BASE_SHA` and `PUSH_BEFORE` from step `env:` (:2482-2501) and, when neither is set, runs `--no-ratchet` and exits 0. The runner step forwards both variables, and the wrapper **fails closed (rc 2) when `GITHUB_EVENT_NAME` is `pull_request` or `push` and no baseline is present** — `--no-ratchet` remains only for dispatch, schedule and local runs. Without this the ratchet would turn itself off on every PR and stay green; a per-row parity check cannot see it (both sides green). Fixture for the fail-closed branch, and a phase-1 acceptance item: a draft PR that deletes a manifest entry is red on the new path |
| `enforce-elsewhere <path> <workflow>` (enforcing run needs a toolchain or artifact) | `check_audit_ignores_live.sh`, `check_pub_advisories.py` → audit.yml; `check_upgrade_fixture_present.sh` → release-build.yml; `mixed_version_exchange.sh`, `check_no_undeclared_skips.sh` → rust-check.yml/coverage.yml; `check_coverage.sh` → local mirror of coverage.yml; `check_l10n_parity.sh` → flutter-check.yml; `check_ios_app_loadable.sh`, `check_ios_app_sdk.sh`, `check_apk_loadable.sh`, `check_apk_resume_wiring.sh` → launch gates/build-check; `check_ai_finding_anchors.sh`, `check_manifest_author_diff.sh`, `report_manifest_author_failure.sh` → the two AI workflows |
| `interp <python3\|dart> <path>` | `check_pub_advisories.py`, `tooling/e2e/ci/ui-dump.py`, `make-avatar-fixture.py`, `check-wire-canaries.dart`, `bgp-wire-probe.dart` (the harness job keeps `dart-lang/setup-dart`) |
| `timeout <path> <secs>` (default 300) | `run-launch-gate-android.sh --self-test` 720 (today's 12-min step cap, :3020), `run-photo-ui-scenario.sh --self-test` 480 (:3049) |
| `no-self-test <path> <reason>` | the 12 enforcing-only guards (committed_secrets, release_version_stamp, tile_provider, no_tile_cache_secrets, internet_permission, locale_privacy, no_exporter_label_override, no_event_timestamp_cursor_advance, clock_skew_policy_parity, session_busy_marker, liveness_port_single_owner, profile_override_single_site) — absence becomes a recorded decision, not an accident |
| `serial <path>` | rows that cannot run beside others; filled during the parity window (29 scripts name fixed `/tmp` paths — unverified which collide) |
| `self-test-elsewhere <path> <workflow>` | `sync_cargo_lockfiles.sh --self-test` (rust-check.yml:714) |
| `not-a-self-test <path> <reason>` | scripts that only mention the flag (`check_coverage.sh`, `run_source_guards.sh`, `guest-net-lib.sh`) |
| `retired <path> <reason>` | required for any row present at the base ref and absent at HEAD (below) |

Also under `enforce-elsewhere`: `check_lcov_aggregate.sh` (needs arguments; enforced at coverage.yml:216 and :541).

The four combined "static + self-test" steps (:1172, :1185, :1193, :2215) become two ordinary
discovered rows each.

### Runner: `scripts/ci/run_guards.sh`
`run_guards.sh [--group static|harness|all] [--fast] [--list] [--self-test]`
- Row set = discovery ∪ manifest. **Completeness is the runner's own precondition (rc 2):** a
  manifest row naming a missing path; an `enforce-elsewhere` row whose workflow has no enabled
  non-self-test invocation (reuse `workflow_invocations`, `check_privacy_invariants.sh:859`);
  a script that handles `--self-test` with no self-test row; an empty row set. This closes the
  three self-tests CI never runs today (`check_e2e_publish_before_apply.sh --self-test`,
  `start-wire-proxy.sh --self-test`, `invalidate_stale_test_assets.sh --self-test`) by
  construction.
- **A guard cannot disappear silently.** Today deleting or renaming a guard script makes its
  step fail. With discovery, `git rm` would simply drop the row. So the runner compares its row
  set with the base ref's (as the privacy ratchet compares manifests) and fails on any row that
  vanished without a `retired` line.
- Execution: the `static` group under `xargs -P "$(nproc)"`; the `harness` group **serially**
  at first — its self-tests drive watchdogs and wait through fixtures
  (`run_source_guards.sh:8-10`), and running timing-based tests side by side would manufacture
  flakes. A harness row moves to the parallel pool only once shown safe. Per-row timeouts equal
  today's step caps. Each row under `timeout --kill-after=10`, stdout+stderr to
  `<out>/<id>.log`, rc to `<out>/<id>.rc` (the pattern `run_source_guards.sh:82-90` already uses).
- Reporting: PASS/FAIL table with durations, to the log and `$GITHUB_STEP_SUMMARY`; each failed
  row's full log in a `::group::` plus one `::error title=<id>::`. Exit 1 if any row failed.
- `--fast` = enforcing rows without `network` (the pre-commit hook). A superset of today's hook:
  it gains the `--static`/`--lint`/`--check-installs`/`--check-manifest` rows.
- Prerequisites stay one explicit step before it: `ensure_ci_tools.sh xmllint=… jq=… zstd=…`
  (7-min cap, :1116-1119).

### Workflow after
`repo-guards.yml` keeps its **file name** (so `GATE_WORKFLOWS`, `check_ci_verdict.sh:59`, and the
privacy-manifest-author prompt are untouched) and both **job display names** (so
`'Repo Guards / Static checks'` and `'Repo Guards / E2E harness self-tests'`, :72-73, are
untouched). Each job: checkout → tools (→ Dart) → `bash scripts/ci/run_guards.sh --group <g>`.
About 60 lines. Per-guard rationale lives in each script header only; before deleting the
1,088-line index and the 1,171 lines of per-step comments, diff each against its script header
and move anything not already there (migration task; not yet verified that headers are supersets).

### What replaces `check_repo_guards_step_conditions.sh`
Its invariant (a failing guard never stops a later one) becomes a property of one loop. The
script is retired; `run_guards.sh --self-test` carries the proof with fixture registries:
1. row k fails → row k+1 still ran (its log exists, PASS) **and** the runner exits 1;
2. row k exceeds its timeout → FAIL, the others complete;
3. row k is killed by a signal → FAIL;
4. empty registry → rc 2; 5. undiscoverable or unregistered `--self-test` → rc 2;
6. `enforce-elsewhere` naming a workflow that does not run the script → rc 2;
7. unwritable output dir → non-zero (never a silent pass);
8. `--fast` never drops an enforcing non-network row.
The one YAML rule left is checked for **both** runner steps whatever the privacy manifest cites
(no citation names a harness row, so rule 6 alone would leave that step unwatched): the exact
command, the standard `if:` or none, no `continue-on-error`, no `--fast`, no `||`.

### `check_privacy_invariants.sh` rule 6 — exact edits
Today (`check_guards`, :994-1080): a cited path needs an enabled, non-`continue-on-error`,
non-self-test `run:` in `repo-guards.yml` (:1005, :1064-1078), and the workflow must be reachable
from push/pull_request (:1012). New definition, same strength — a cited guard is wired iff:
(i) `run_guards.sh --list` yields an **enforcing** row for the path (not `enforce-elsewhere`,
not self-test-only); (ii) `repo-guards.yml` has an enabled step, standard `if:` or none, no
`continue-on-error`, that runs `scripts/ci/run_guards.sh --group <g>` covering that row with no
`--fast`; (iii) reachability unchanged. Rule 6b unchanged in meaning: an `enforce-elsewhere`
script must be cited as `path#workflow=<file>.yml`. Citations of the form
`#workflow=e2e-android.yml` / `e2e-ios.yml` / `launch-gate-android.yml` stay as written: the
files keep their names (§4.6), and rule 6 follows one more hop through `lane.sh` / `ios-batch.sh`
into the lane manifest's oracle list (Appendix A.5 row 12, Appendix B.6).
Self-test: keep every fixture at :2517-2553, re-expressed against a fixture registry
(unwired guard = on disk but excluded; "echoed tip" = named only in a manifest comment;
`if: false` / `continue-on-error` on the runner step; self-test-only; `#workflow=` naming a
non-running or dispatch-only file) and add two: runner step invoked with `--fast`; cited path
marked `enforce-elsewhere`. The fixture workflow at :2031 shrinks to the one-step shape.

### Wall-clock estimate
Measured sequential medians: static 13.6 min, harness 16.0 min. One green main run's step data:
static's six slowest steps sum to 9.7 min (longest 2.6 min); harness's five slowest sum to
12.7 min (longest 5.4 min, the Android launch-gate self-test). Assuming 4 vCPUs on
`ubuntu-latest` (public-repo standard runner; not re-verified in this session), CPU-bound
independent rows and ~1 min of setup: **static ≈ 5–6 min** (an ideal four-worker schedule of
the green run's step times is 4.6 min before setup, and `serial` rows add to it). **Harness
stays ≈ 16 min while it runs serially**; ≈ 6–7 min (bounded below by its longest row) if its
rows prove parallel-safe.

## C.2 Non-E2E tier

| Job (display name) | Runner | Median min (measured) | Change | Preserved |
|---|---|---|---|---|
| Rust Checks / haven-core | ubuntu | 20.7 | drop `cargo test --no-run` (8.7 min; rust-check.yml:113) — the suite job compiles and links the same test targets on the same toolchain, profile and features, and clippy `--all-targets` type-checks them here. `--no-run` also links the three `haven-core/examples/` (among them `upgrade_fixture`, the release-fixture writer), which `cargo test --tests` does not, so **the suite step gains `--examples`** (built instead as `cargo build --profile test --examples`, §8.3). One timing change: a test tree that does not compile reddens the suite job, which no device lane waits for, instead of the job they do wait for — the run is red either way; add timeout | fmt, clippy, doctests + scan + skip gate, release `--lib` build |
| Rust Checks / haven-core suite (stable) | ubuntu | 41.9 | none | whole suite, mixed-version exchange (G13) |
| Rust Checks / rust_builder | ubuntu | 11.1 | timeout only | all |
| Rust Checks / e2e tooling, logscan tooling | ubuntu | 2.5, 1.6 | timeouts; merge optional (C.0-3) | all incl. mutation check |
| Rust Checks / soak tooling | ubuntu | 41.0 | none (its `check_lockfile_universe.sh`, :706, duplicates the guards row at repo-guards.yml:1557; leave it — one grep, and the header at :88 ties it to this job) | all |
| Coverage / Rust, rust_builder, Flutter | ubuntu | 36.1, 8.9, 10.2 | Flutter: HTML rendering can no longer fail the job (C.6 P0); timeout | every gate, both suites, flag-off run |
| Flutter Checks / analyze + Localization | ubuntu | 0.8 + 0.6 | one job in `flutter-check.yml`, two steps with the `!cancelled()` condition; delete `l10n-check.yml` (deleted 2026-12-19) | both checks, both reported |
| Cross-Platform Compile / Windows, Android | win, ubuntu | 8.3, 2.0 | timeouts | both (Android duplicates Debug Builds arm64 but is a pinned release-gate job; 2 min; leave) |
| Cross-Platform Compile / Apple; Debug Builds / iOS | macOS | 6.7, 11.9 | Appendix B | — |
| Dependency Audit ×3 | ubuntu | 2.9, 0.1, 0.1 | C.3; cargo-audit prebuilt | all three checks |
| Android Gradle Dependencies | ubuntu | 5.3 | none | — |
| Debug Builds / Android ×3 | ubuntu | 16.3, 15.3, 12.7 | Appendix A (x64 leg) | JVM unit tests, SQLCipher probe |
| Repo Guards ×2 | ubuntu | 13.6, 16.0 | C.1 | every row |
| Soak Core (pr) | ubuntu | 5.0 | none | — |

Totals (sum of medians, this tier incl. the two macOS jobs): **≈ 292 → ≈ 262 runner-min (est.)**.
The E2E tier is ≈ 843 of the run's ≈ 1,135 min, so this tier's gains are mainly reliability,
1/50th the YAML, and time-to-first-signal (guards 16 → ≈ 6 min), not minutes.

**Fast gate.** Device lanes today wait on the `rust` core group (20.7 min median for its longest
job). They keep that need — the group's tooling jobs test the scanner and the wire proxy before
any lane scans with them — and the group's longest job falls to ≈ 12 min once the duplicate test
compile is gone. The iOS tier additionally waits for guards static and analyze. iOS work starts
≈ 9 min earlier than today, and a statically-broken PR still never spends device time.
`gradle-deps` is **not** an iOS need: its failure must not skip iOS work.

**Timeouts to add** (none exists at job level today; basis = 2 × measured p90, floor 5):

| Job | p90 | Proposed |
|---|---|---|
| rust-check `haven-core` (:61) | 24.4 | 50 |
| rust-check `rust-builder` (:275) | 13.2 | 30 |
| rust-check `e2e-tooling` (:367), `logscan-tooling` (:478) | 3.0, 2.0 | 15 each |
| rust-check `group` (:49) | — | 5 |
| flutter-check `analyze` (:19), l10n | 1.0, 0.8 | 10 |
| cross-check `windows` (:49), `android` (:74), `apple` (:11) | 11.2, 2.6, 7.9 | 25, 15, 20 |
| coverage `flutter-coverage` (:380) | 11.9 | 25 |
| audit `audit` (:33), `pub` (:106), `vendored` (:120) | 3.4, 0.1, 0.2 | 15, 5, 5 |
| build-check `ios` (:180) | 14.4 | 30 |

**Cache keys.** 37 distinct `Swatinem/rust-cache` keys exist today (16 Android-lane, 6 iOS-lane,
3 launch-gate, 2 release, 10 others) against a 10 GB repository limit; the repo's own comments
record systemic eviction. After Appendices A and B remove per-lane builds the set is ≈ 18:
`haven-core`, `haven-core-suite`, `rust-builder`, `tooling` (local-relay, blossom, logscan),
`soak-crate`, coverage ×2 (pinned), `cross-windows`, `cross-android`, Android build (per A),
`android-arm64`, `android-arm`, `launch-gate-android`, iOS (per B, ≤ 5). Drop the caches that
buy nothing: `coverage-logscan` (coverage.yml:427), `launch-gate-android-scanner` (×2), and the
two `release-*` keys if confirmed never saved (tag runs are not `main`; unverified). Budget:
**unknown** — the cache API is not readable from this session (HTTP 403 through the proxy).
First task of phase 3 is `gh api repos/<o>/<r>/actions/caches` and a table of real sizes; if
18 keys still exceed ≈ 8 GB, remove caches smallest-benefit first rather than add keys.

**Not changing, deliberately:** both haven-core suite runs; rust_builder coverage as its own
job; sharding the 41-min suite (the macOS path, not this tier, bounds wall-clock; revisit only
if that changes); the soak-tooling job; `soak-core-pr`'s `needs: [rust-tooling]` (pinned by
`check_soak_lane_reachable.sh` L1; off the critical path).

## C.3 External-state checks (OWNER DECISION D1)

**Fact base.** `audit.yml` runs as a `ci.yml` job on every PR and push, plus Mondays 06:00
(:26-30). In the sample, 16 failed job rows (12 incidents, 3 root causes: geolocator_android
5.3.0, 5.3.1, three serde_json advisories) were these checks; five runs were held red by them
alone; a re-run never helps.

**Proposal.** Keep the three jobs in `ci.yml` and in `verdict.needs` (no path-filtered separate
workflow — a required check that does not run leaves a PR pending). Each job's first step,
`scripts/ci/audit_scope.sh`, decides: on `push` to main, `schedule`, `workflow_dispatch` → run;
on `pull_request` → run iff the diff touches a dependency input (`**/Cargo.lock`,
`**/Cargo.toml`, `haven/pubspec.{lock,yaml}`, `third_party/**`, `haven-core/.cargo/audit.toml`,
the three scripts, `audit.yml`); unreadable diff → run (fail-open to running). Otherwise the job
succeeds with a notice naming where the check does run. Schedule becomes **daily** (a minute off
every other cron — `check_soak_lane_reachable.sh` L8 reds a collision), and a red scheduled run
files or updates one issue per key (advisory id, or `vendored:<package>`), a ~30-line
find-or-create rather than the 1,072-line soak filer. `cargo-audit` comes prebuilt
(`taiki-e/install-action`, already used in coverage.yml) instead of `cargo install` (:45).
Release gate: unchanged (audit.yml is not in `GATE_WORKFLOWS` today).

**The case for keeping them blocking on every PR.** (1) A known-vulnerable dependency can never
be ignored: red everywhere forces a same-day fix, and for a cryptographic app that pressure is
the point. (2) No dependence on anyone triaging an issue; in a one-maintainer project issues
rot, red CI does not. (3) No scope logic that could be wrong. (4) The owner-directed rule that
vendored packages are "held to their latest upstream release" is strongest as a gate.

**The case for the proposal.** (1) A PR's verdict should be a function of the PR: these
failures say nothing about the change under test. (2) Red-for-unrelated teaches re-running and
ignoring red — itself a security cost, and 87% of red attempts in the sample were already not
the PR's fault. (3) Detection gets *faster*: daily instead of weekly-or-whenever-a-PR-runs.
(4) A PR that changes a dependency input is still blocked; main is still checked on every push.

**Middle option.** Stay blocking on every PR but compare head against base and fail only on an
advisory the PR introduces (`cargo audit --json` on both lockfile sets). No path list to get
wrong, ~40 more lines, and vendored-currency (a freshness policy, not a vulnerability) still
moves to the schedule.

**What validation added.**
- The path-scoped proposal has a job "succeed with a notice" without running its check. That
  sits against the owner decision of 2026-11-26, "nothing skipped passes"
  (`check_all_jobs_passed.sh:12-19`); it would need an explicit ruling. The middle option does
  not have this problem: the check always runs.
- Filing an issue needs `issues: write`. `audit.yml` is called from `ci.yml`, which grants
  `contents: read` (`ci.yml:39`); the filer therefore lives in a **separate scheduled
  workflow**, never in a job a pull request can reach.
- A release can ship with a known advisory **today**: `audit.yml` is not in `GATE_WORKFLOWS`
  and `release-build.yml` runs no audit. D1 does not open that path, but it lowers visibility,
  so any form of D1 should come with **an audit of the tagged commit's lockfiles as a step of
  the release gate**. ("The latest scheduled audit is green" would judge main's tip, not the
  tag.)

**Recommendation.** The middle option, plus the daily scheduled run with an issue, plus the
release-gate audit. It keeps every pull request audited, removes the reds that say nothing
about the pull request, and makes the release strictly better checked than it is today.

## C.4 Workflow files: 44 → 28

| Outcome | Files |
|---|---|
| Kept, edited | `ci.yml`, `rust-check.yml`, `coverage.yml`, `cross-check.yml`, `flutter-check.yml` (+ l10n), `audit.yml`, `build-check.yml`, `repo-guards.yml` (≈ 60 lines), `e2e-android.yml` (becomes the manifest-driven Android reusable, Appendix A), `e2e-ios.yml` (same, Appendix B), `e2e-nightly.yml` (calls the reusable with a `nightly` filter; gains a dispatch `filter` input, §8.16), `launch-gate-android.yml`, `launch-gate-ios.yml`, `release-build.yml` |
| Kept, untouched | `android-gradle-deps.yml`, `soak-core.yml`, `soak-nightly.yml`, `soak-weekly.yml`, `launch-gate-android-dispatch.yml`, `dependabot-lockfile-sync.yml`, `ios-certificates.yml`, `claude.yml`, `claude-code-review.yml`, `l10n-ai-review.yml`, `privacy-invariants-ai-review.yml`, `privacy-manifest-author.yml` |
| Merged into `e2e-android.yml` (12) | `e2e-integration`, `e2e-relay-management`, `e2e-background-catchup`, `e2e-android-resume`, `e2e-fgs-publish`, `e2e-real-gps`, `e2e-clock-skew`, `e2e-kp-rotation`, `e2e-location-provider-toggle`, `e2e-permission-revocation`, `e2e-network-reconnect`, `e2e-profile` (Android jobs; iOS job → `e2e-ios.yml`) |
| Merged into `e2e-ios.yml` (3) | `e2e-ios-real-gps`, `e2e-ios-auth-tier`, `e2e-ios-background-publish` |
| Merged into `flutter-check.yml` (1) | `l10n-check.yml` (deleted) |
| Deleted (2) | `e2e-live-sync.yml` (deleted) — its two jobs are `ci.yml`'s `*-live-sync` jobs run by hand; replaced by `e2e-nightly.yml`'s dispatch `filter` (Android: a lane id; iOS: a one-lane batch, B.2); `rerun-runner-losses.yml` (deleted) (D7) |
| New (2) | `android-build.yml` (Appendix A.3); the scheduled dependency-audit workflow with its issue filer (C.3) |

26 of today's 44 files remain; with the two new ones the tree holds 28.

*As built (2026-12-29):* 30 files, phase 5's old iOS ones gone (§8.17): these 28,
`relay-image.yml` (phase 0, §8.1) and `ios-build.yml` (§8.15).

Couplings to update in the same PR as each change:
- **`check_ci_verdict.sh`** (its Android half superseded by §8.10): `GATE_WORKFLOWS` loses `e2e-profile.yml` (deleted, §8.17); the three profile jobs
  become three static `ci.yml` callers, each with its own display-name prefix, and
  `REQUIRED_JOBS` stays a literal list with their new names (A.2, B.4). This matters because
  `judge()` (:179-187) fails a release on **any** failed job under a required job's caller
  prefix: were the profile lanes legs of the shared `E2E Android` caller, all 16 Android lanes
  would silently start gating releases. The refusal of computed names (:144) stays, with the one
  stated exception for a lane-workflow caller. Its no-argument derivation fails on any drift,
  which is the safety net.
- **`check_all_jobs_passed.sh`**: targets are `ci.yml` and every caller of
  `android-gradle-deps.yml` (:23-25); `e2e-live-sync.yml` (deleted) left the set. `ci.yml`'s
  `verdict.needs` still names every `ci.yml` job; there are fewer of them because the lane jobs
  are now legs of caller jobs. The lane-id list pinned in this script closes the gap a matrix
  would otherwise open (A.5 row 10).
- **`gradle_deps.sh` `TRUSTED_WORKFLOWS`** (:69): unchanged — `ci.yml` and `e2e-nightly.yml`
  keep their paths and triggers.
- **Soak**: untouched, so `file_soak_issue.sh` job names, `check_soak_lane_reachable.sh` L1–L8
  and `SOAK_WORKFLOWS=3` (:143) hold. L8's cron-collision check constrains the new daily audit
  cron.
- **`privacy-manifest-author.yml`** names `repo-guards.yml`: file name kept; reword its prompt
  from "a step in" to "a registered guard".
- **`privacy-invariants-ai-review.yml`**: its `paths:` filter (:148-175) must still mirror its
  in-job pathspecs after lane files are deleted; add `scripts/ci/guards.manifest`.
- **`check_privacy_invariants.sh`** `#workflow=` citations: C.1.
- **Docs** (accuracy is a pillar): CLAUDE.md "CI Pipeline" and "Commands", `haven/lib/l10n/README.md`
  (names `l10n-check.yml` (deleted)), `docs/E2E_TROUBLESHOOTING.md` lanes table, `scripts/README.md` — and
  many more: validation counted 228 references in 45 files outside `.github/` to workflow files
  this plan deletes (`tooling/e2e`, `scripts/ci`, `haven-core/SECURITY.md`,
  `docs/LAUNCH_GATE.md`, prose inside `privacy_invariants.json`). A list will miss some, so a
  registered guard fails while any tracked file names a workflow file that does not exist
  (built, `check_workflow_names_exist.sh`, §8.11).

## C.5 Optional: change-scoped execution on PRs (OWNER DECISION D2) — not adopted (owner, 2026-12-19)

**Design, if adopted.** A `plan` job (< 1 min) classifies the PR diff. Push to main, schedule
and dispatch always run everything; the release gate reads main. On PRs: any changed path
outside an allow-listed class → everything (fail-open). Classes: **DOC** (`docs/**`, root
`*.md`) → static tier only; **PLATFORM** (`haven/android/**`, `third_party/geolocator_android/**`
→ no iOS device lanes; `haven/ios/**` → no Android device lanes); **LANE(l)**.
*Soundness rule for LANE:* a file is lane-local to l iff it is in closure(l) and in no other
lane's closure, where closure = the manifest's runner/build/target fields followed through
literal `source`, `.`, `bash <path>` and Dart relative `import` edges, **and** the file's name
appears nowhere else in the repo. A script containing any non-literal source path makes its lane
unscopable. The static tier and the harness self-tests always run in full. Unselected lanes are
left out of the matrix; an emptied tier needs the judge to accept "skipped because planned",
which weakens today's simple "skipped is red".

**For.** By changed files, 22 of the last 70 pull requests changed only CI workflows, CI
scripts, the E2E harness or tests, 8 only dependency manifests and 3 only Android native files.
Each cost ≈ 18.7 runner-hours and ≈ 8.1 macOS-hours while the 5-job macOS pool ran at up to
93 % of capacity. **None of the 70 was documentation-only**, so the DOC class would have saved
nothing; PLATFORM would have applied to 3. Nearly all of the benefit therefore rests on the
LANE class.

**Against.** (1) Per-PR coverage is reduced, contrary to the literal requirement. (2) The
classifier is new critical code whose failure mode is silent — a test that should have run did
not. (3) With no merge queue (organisation-only), a wrong classification is found on main hours
later and poisons every open PR's base. (4) Shared-library edits are exactly where "lane-local"
harness fixes have bitten. (5) It adds a planner and a weaker verdict to a simplification.

**Recommendation.** Do not adopt now. The class that is safe (DOC) saves nothing on the measured
history, and the class that would save the most (LANE) is the one whose failure is silent.
Ship A/B/C first and re-measure; revisit PLATFORM and LANE with data.

**Cheaper variant (recommended, no coverage change):** the fast gate in C.2.

## C.6 Migration phases

Each phase is one PR series, shippable and revertible alone. Acceptance for every phase: the
coverage ledger (C.7) has no row without a resolving new home, and parity is shown before
anything old is deleted. Parity has three parts, because green runs alone cannot show that a
path can still go red: (1) N = 5 consecutive green main runs with old and new side by side;
(2) for every oracle and scan call, the recorded argv (sinks, profile, floors) of the old and
the new path diffed on the same commit; (3) a **red drill** per lane class on a draft pull
request — a broken drive marker, a planted needle, a forbidden kind on the wire, a removed
capture, a missing oracle binary — showing old and new both red with the same class. Nothing is
skipped or quarantined; no assertion changes.

While old and new lane workflows coexist, the new templates carry **temporary file names**; one
rename-only pull request at the end of each of phases 4 and 5 gives them the names
`e2e-android.yml` / `e2e-ios.yml` and carries the rule-6 change with its fixtures. A guard
freezes the old lane files for the duration, so a sink or oracle added to one mid-migration
cannot be lost at deletion.

| Phase | Scope | Ledger rows moved | Parity proof | Guards changed in the same PR | Rollback | Size |
|---|---|---|---|---|---|---|
| **0 Hygiene** | (a) pin all 18 tag-referenced actions by commit SHA (only `create-github-app-token` is pinned today); (b) obtain the strfry image once per run instead of once per lane — mechanism decided by a canary (A.3), because whether a `docker load`ed image answers to its digest reference is unverified; the digest check is never relaxed to a tag; (c) job timeouts (C.2); (d) cargo-audit prebuilt; (e) Flutter coverage HTML rendering cannot fail the job (`coverage.yml:561-562` runs after every gate); (f) a second attempt for the 2.3 GB Gradle-set download, through the existing network-retry wrapper — never `continue-on-error` on the fetch | none | no test touched; 5 green main runs | `check_gradle_build_hardened.sh` (step names, one-upload rule), `check_coverage.sh` step mirror, `check_dalek…` unaffected | revert | S |
| **1 Guard registry** | add `run_guards.sh` + manifest; run it **beside** the 218 steps | all guard and self-test rows | a one-off script proves row set ⊇ {(script, mode)} parsed from the old YAML; per-row verdict equals the old step's on the same commits; a draft PR breaking three guards shows both paths red and listing all three | rule 6 + fixtures; retire `check_repo_guards_step_conditions.sh`; `run_source_guards.sh` → `exec run_guards.sh --fast`; then delete the steps and comments | revert; old YAML is one commit away | M |
| **2 External-state** | C.3 after decision D1 | 3 audit rows | self-test of the chosen form (head-vs-base: an advisory present on both sides passes, one only on head fails, an unreadable base fails); one scheduled run files an issue from a planted old lockfile on a branch; the release-gate audit step red on a planted advisory | `check_audit_ignores_live.sh` (derives lockfiles from audit.yml step shapes), L8 cron check | revert | S |
| **3 Non-E2E tidy** | drop `test --no-run` and add `--examples` to the suite step; flutter+l10n job; fast gate; cache measurement and key set | 4–6 rows | suite job compiles the same tests and the examples (ledger row cites it); both Flutter checks still fail independently in a draft PR | `check_ci_verdict.sh` derivation; l10n docs | revert | S–M |
| **4 Android lanes** | Appendix A | — | Appendix A | — | — | L |
| **5 iOS lanes** | Appendix B | — | Appendix B | — | — | L |
| **6 Scheduled/manual** (built, §8.16) | C.4 file moves; delete `e2e-live-sync.yml` (deleted) | 2 rows | nightly run green through the reusable | `check_all_jobs_passed.sh` targets | revert | S |
| **7 Change-scoped** | dropped: D2 not adopted (owner, 2026-12-19) | none (frequency, not coverage) | classifier fixtures; shadow mode logging "would skip" for 2 weeks with zero misses | judge semantics | flag off | M |

**Measured incidents phase 0 would have addressed** (from the 80 failed executions):
(a) `subosito/flutter-action@v2` "unable to find version v2" — 7 jobs across 4 runs; a SHA
reference needs no tag resolution (likely, not certain: the action must still be downloaded).
(b) Docker Hub "authentication required" on `dockurr/strfry` — 16 jobs, one incident; exposure
drops from 16 pulls per run to one, if the canary finds a working mechanism. (c) none in the sample (a safety net; run 42134143952 hung
6 h before the suite got its cap). (d) none. (e) 1 job (Ubuntu archive did not serve `lcov`).
(f) 2 jobs in 2 runs (7-minute cap hit). That is 26 of the 80, and 23 of the 26 are two
incidents whose fixes are likely but unproven. Phase 2 addresses a further 13 executions /
12 incidents.

## C.7 Coverage ledger

`scripts/ci/migration/ledger.tsv`, deleted when the last phase lands. Columns:
`id | layer | old home | what goes red when the promise breaks | new home | phase | parity runs | status`.

| id | layer | old home | proof | new home |
|---|---|---|---|---|
| G-044 | guard | repo-guards.yml "Relay pool options" → `check_engine_client_options.sh` | a `Client` built outside `verified.rs` | registry row (discovered) |
| G-045 | self-test | same script `--self-test` | a mutated fixture passes | registry row (discovered) |
| G-081 | guard, non-bare | `check_no_google_services.sh --static` | a GMS dependency | `enforce-args` row |
| G-163 | guard, network | inline shell :2485 | manifest ratchet vs base | `enforce-cmd` row |
| G-NEW1 | self-test, unrun today | `check_e2e_publish_before_apply.sh --self-test` | — | discovered row (coverage gain) |
| H-039 | harness self-test | "Android launch gate" step, 12-min cap | ~150 fixtures | harness row, `timeout 720` |
| U-001 | unit suite | rust-check `haven-core-suite` `cargo test --tests` | any haven-core test | unchanged |
| U-002 | compile proof | rust-check `haven-core` `cargo test --no-run` | tests or examples fail to compile or link | U-001's test targets, and the suite job's `cargo build --profile test --examples` (same toolchain, profile settings and features; §8.3) |
| U-010 | mixed-version | suite job, `mixed_version_exchange.sh run` | previous release cannot read current | unchanged (G13) |
| C-001 | coverage gate | coverage.yml `check_lcov_aggregate.sh … 80` | haven-core < 80% | unchanged |
| C-014 | rollback path | coverage.yml flag-off `flutter test … HAVEN_LIVE_SYNC=false` | poll path unit break | unchanged |
| L-001 | log gate | rust-check doctest transcript `scan-logs.sh --rules-only` | identifier in test output | unchanged |
| W-003 | wire oracle | e2e-android.yml (deleted, §8.11) "Wire privacy oracles" C5 | real group id on the wire | lanes `core-poll`, `core-live`, oracle `wire-journal` (Appendix A) |
| W-004 | wire oracle | e2e-ios.yml (deleted, §8.17) "Assert wire privacy invariants" C2–C6, C8, and the recorder's own account | a planted canary, a real group id or a kind on a foreign plane on the wire | lanes `ios-core-poll`, `ios-core-live`, every oracle of `wire-oracles-lib.sh` (§8.12) |
| DV-BGM | device proof | e2e-ios.yml (deleted, §8.17) "Run iOS background-mirror scenario", twice a run | the native mirror does not read back what Dart wrote; a teardown channel does not answer | lane `ios-bg-mirror`, once a run (§8.12) |
| DV-B3 | device proof | e2e-real-gps.yml (deleted, §8.11) / `run-b3-real-gps.sh` | peer decrypts ≠ injected fix | lane `real-gps` (Appendix A) |
| MR-A | re-run by hand | e2e-live-sync.yml (deleted, §8.16) "E2E Core Flow (Android, live-sync)" | the core flow on the live path, on any branch | `e2e-nightly.yml` with `filter` = `core-live` |
| MR-I | re-run by hand | the same file, "E2E Core Flow (iOS, live-sync)" | the same on iOS; its mirror step is the lane `ios-bg-mirror` | `e2e-nightly.yml` with `filter` = `ios-core-live` (§8.16) |
| LG-A3 | launch-gate leg | launch-gate-android.yml api-34 AOSP upgrade leg | release APK dies over previous release | unchanged |
| R-001 | release gate | `check_ci_verdict.sh` REQUIRED_JOBS (18 names) | tag on a commit whose gate job is not green | same script, the literal list kept and edited |
| X-001 | external-state | audit.yml `cargo audit` ×6 lockfiles | advisory on a locked crate | same job; per D1 |

**Completeness is mechanical:** `scripts/ci/migration/check_ledger_complete.sh` enumerates, from
the tree at the pre-migration commit **and again at each pull request's merge-base** (so
coverage added to main during the migration gets a row too): every named step of every
workflow; every `check_*.sh` × {enforce, self-test}; every `tooling/e2e/ci` self-test; every
integration target named by a build script or workflow; every row of
`expected_drive_markers.txt`; every oracle invocation per job (`scan-logs.sh`, `check-wire-*`,
`app-egress-gate.sh`, …) **with its arguments**; every dart-define set per build; every
lane-specific assertion switch (e.g. `M7_REQUIRE_DECRYPT=1`); every REQUIRED_JOBS entry. It
fails if an item has no ledger row (pure plumbing gets a row too, marked `plumbing`), or a row's
new home does not resolve at HEAD. It runs as a registered guard for the duration of the
migration.

**What a ledger of names cannot see, and how each is covered.** "The new home resolves" proves
existence, not strength. Validation listed what a step-and-script enumeration misses; all of it
is greppable from the workflow YAML, so the enumerator takes it in as well:

| Not visible in a list of steps | Example | Covered by |
|---|---|---|
| step and drive environment that is not a dart-define | `HAVEN_DRIVE_TIMEOUT`, `HAVEN_LOGSCAN_DRIVE_FLOOR`, `STRFRY_CONFIG`, `PR_BASE_SHA` | enumerated per step; a row each |
| oracle arguments | `--min-distinct-publishers`, `--sentinel`, sink classes, floors | enumerated; argv diff (C.6) |
| step `if:`, `continue-on-error`, and **order** | guard after relays, arm before install, report before teardown, scan before upload | enumerated as (step, condition, predecessor) rows; order asserted by `lane.sh --self-test` |
| device shape | API level, image, `-memory 6144`, runner image, Xcode | enumerated per job |
| timeouts, deadlines, retry policy, `needs:` edges | what a failure skips | enumerated per job |
| toolchain, profile, features, working directory, fetch depth | floating vs pinned | enumerated per step |
| how many jobs a check runs in; triggers and cron | a check in N jobs becoming one | enumerated; a reduction needs a row saying why |
| a script body moved "verbatim" | the oracle block into `lane.sh` | argv diff + red drill (C.6) |
| by-products of building in the same job | examples linked by `--no-run`; in-lane tool builds | named rows (U-002; A.4) |

## C.8 Adding things, before and after

| To add | Today | After |
|---|---|---|
| A guard | script + index entry + 1–2 steps in `repo-guards.yml` (each with the copied `if:`); self-test easy to forget (two are unrun) | drop `scripts/ci/check_<x>.sh`; nothing else. A manifest row only for non-bare modes |
| A guard self-test | a second YAML step | handle `--self-test` in the script; discovered |
| A Rust / Flutter unit test | the test file (+ `expected_test_skips.txt` if skipped) | same |
| A scenario in an existing lane | Dart test + `expected_drive_markers.txt` row | same (Appendix A) |
| A new lane | 12–18 files, 6–9 equality-pinned lists | one manifest row + scenario script (+ Dart target) — Appendix A |
| A scheduled check | new workflow + cron + L8 + a verdict job | a job in an existing scheduler reusing the issue helper; L8 still checks the cron |

## C.9 Success metrics (same Actions-API queries; baseline measured 2026-12-17)

| Metric | Baseline |
|---|---|
| Run attempts with ≥ 1 failed job | 47 / 91 = 52% |
| Red attempts not caused by the PR's change | 41 / 47 = 87% |
| Runs needing ≥ 2 attempts | 26 / 70 = 37% |
| Time to verdict, attempt 1 (first job queued → last done) | median 9.7 h, p90 19.0 h |
| Runner time per run | median 18.7 h; ≈ 1,135 min sum of medians over 55 jobs |
| macOS minutes per run | ≈ 486 (11 jobs, sum of medians); 447 measured per completed run; queue wait median 43–319 min by job |
| Guards wall-clock | 13.6 + 16.0 min |
| Workflow YAML | 44 files, 19,510 lines (`repo-guards.yml` 3,199) |
| Files to add a lane / a guard | 12–18 / 1 script + 2–3 YAML edits |

## C.10 Risks and what was not verified

Risks: (1) self-tests that collide when run in parallel (fixed `/tmp` paths) — found in the
parity window, handled with `serial`; (2) the runner becomes a single point of failure — hence
its mutation self-test and the side-by-side phase; (3) a rule-6 re-pointing bug would weaken the
privacy ratchet silently — every existing fixture is kept; (4) rationale lost when 2,257 comment
lines are deleted — diff against headers first; (5) per-guard step UI is replaced by a summary
table and annotations; (6) a name change the release gate pins — its derived mode reds on drift;
(7) the parity window doubles guard time for about a week.

Not verified: cache sizes and whether `release-*` caches are ever saved (cache API returned 403
here); the logscan release-build time on its own (bounded by the 1.6-min job median); which
self-tests are parallel-safe; whether script headers are supersets of the YAML rationale; the
runner's vCPU count; whether SHA pinning would have
prevented the `flutter-action@v2` resolution failures (plausible, unproven).
