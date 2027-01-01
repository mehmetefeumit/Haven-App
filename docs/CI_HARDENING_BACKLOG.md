# CI Hardening Backlog

> **Pin note (2026-12-30).** This is a dated record. Haven now pins MDK v0.24.0 and drives MDK's own
> session runtime: what is true today is in `CLAUDE.md`, `haven-core/SECURITY.md` and
> `docs/MDK_UPSTREAM_TRACKER.md`; names and line numbers below are those of the day each entry was
> written.

Tracking document for the CI/privacy-verification audit of 2026-08-01.
**Last updated 2026-10-26.** Items are open unless marked DONE, FIXED,
IMPLEMENTED or RESOLVED. Each carries evidence so it can be picked up cold.

> **Historical note (2026-08-29).** The Settings → Privacy page and every
> `privacy*` ARB string were removed by owner directive. Where this document
> cites one of those keys or the page itself, it is a record of what an audit
> found while they existed — not a surface to check, update or re-verify.
> `docs/privacy/README.md` describes what the manifest covers now.

> **Historical note (2026-11-16).** The `e2e-relay-customization` lane and its
> `run-relay-customization.sh` runner were renamed `e2e-relay-management` /
> `run-relay-management.sh`. Entries below keep the old names as records.

> **Historical note (2026-12-29).** The per-lane Android workflows are deleted
> (`docs/CI_RESTRUCTURE_PLAN.md` §8.11). Where an entry below names one, a line
> number in it included, it is a record of that file. `e2e-android.yml` is now
> the name of the manifest-driven lane workflow, another file.

**Context.** The audit asked three questions: is location sharing reliable in
foreground and background on both platforms; can we prove from the relay's side
that only the expected data leaves the device; and can CI self-confirm that the
docs, the code, and the tests still agree. The audit found four live product
defects (a fifth, P0-5, surfaced later while building Workstream B) and a
systematic blind spot — **CI verified structure, logic and liveness, but almost
never delivery** (that the user-visible promise actually held end to end on a
real platform).

The session that produced this document then pivoted to implementing the
profile-plane relay separation (see `haven-core/SECURITY.md`, "Profile-plane
relay separation — accepted deviations").

**Status roll-up as of 2026-08-18.** Done: the relay separation; Workstream A
(A1–A10); Workstream B (B1–B9, which closed most of the delivery blind spot —
B3/B4/B9 now assert a *peer's decrypted* coordinates); P0-1 through P0-5,
P0-4's backward paging included (with it, the page limit dropped 512 → 500,
without which every relay running strfry clamped the REQ and the truncation
signal could never fire); and **Workstream C, now closed** — run 31507917222 was
green across all 34 jobs and its journal is the first real traffic the oracles
have ever read, with all nine C5 invariants reporting a non-empty sample; and
**Workstream D**, whose ten unenforced rules now each carry a gate (its table
records what every one of them actually proves); and **Workstream F, now
closed** — every contradicted and stale user-facing claim is fixed, every
undisclosed behaviour is disclosed or changed, and the constants the copy quotes
are pinned in both directions, with the 12 locales retranslated and
independently reviewed. Two of F's worst items were not ARB strings at all: the
iOS permission prompt and the Play consent dialog, i.e. the two screens where
the user is actively deciding whether to trust the app. Still open: two latent C
findings recorded below, **Workstream E's advisory AI tier only** (E1–E4 are
built and enforcing — see that section's status line), and the residuals Rules
12/13/14 each keep in their own row.
**Rule 9 is now held rather than ratcheted** (2026-08-17): the allowlist is
empty, every site is scrubbed, and the two `base64Encode` sites are recorded as
an irreducible residual instead of an open violation, because
`flutter_secure_storage` accepts only a `String` and a Dart `String` cannot be
overwritten. Closing it also exposed that the lint had been crediting a scrub of
a *copy* while the source stayed live — see Workstream D's findings. F's
loudest owner decision — that no admin could remove a member from a circle in
the shipped UI — **is closed: the UI shipped** (commit `dd2aa61`), on top of a
service that was already complete and integration-tested including a
forward-secrecy proof. And auditing copy turned up a **security defect that was
not copy**: the one-time legacy-MLS cutover called its destroy FFI without
installing the keyring backend, so a missing store returned `Ok`, the done-marker
latched, and the SQLCipher key that decrypts the pre-Dark-Matter database
survived permanently while both layers reported success. Fixed, and the unsafe
default is now a required parameter so the shape cannot recur silently. The
pipeline-gating Rust red is FIXED, and it turned
out to be a **receive-path defect**, not a flaky test: the engine silently
dropped the first stored events of every fresh REQ while the EOSE anchored the
cursor past them (run-31555665220 section).

### The follow-up sweep, 2026-08-17/18 — and what it says about this document

Seven "genuine engineering follow-ups" were taken off this backlog and given a
dedicated implementation agent each, then a six-agent adversarial review, then
a repair wave. **Five of the seven were already done** — closed by `4daed97`,
`61c90de`, `84833b9` and `867f96e` — and were re-reported as open because the
list was built from this document's prose rather than from the tree. That is
the single most expensive defect this document has produced, and the lesson is
recorded rather than quietly fixed: **an entry here is a claim about the tree,
not a memory of it, and it must be re-verified before it is acted on.** The
individual corrections are in each section below.

The two genuinely open items were closed, and the review found more than the
implementation did.

**Two ways a circle could stop converging FOREVER**, both shipped by the
implementation wave believing them fixed, both found by running the code:
a relay that delivers events and withholds its `EOSE` freezes the cursor
permanently (no adversary needed — the intake cap does it too), and the
backfill converged into a limit cycle rather than a descent. Detail under P0-4.

**A location message that read as a membership change on the wire.** In a
circle created by another client, this device's own application 445s carried no
expiration at all. That falsified the four-minute claim *and* misclassified
every position report, because an unstamped 445 is precisely how a receiver
tells a control message from a location update. Bounded at the wrap boundary
(`nostr/mls/retention.rs`), the one point no send path can route around.

**Four proofs a new mechanism had silently satisfied.** This is the pattern
worth carrying: a fix supplies the very condition an older test was checking,
so the test keeps passing while proving nothing. Two in the Dart session tests
(test seams donated enough incidental text to satisfy two source scans — the
guard re-check they policed could be deleted with everything green), two around
the retention bound (including the E2E wire oracle whose own comment calls it
"the sharpest check in this file", which can now see the bound removed but not
the component dropped). **Mutation testing is what found all four; nothing else
could have.**

**Guards that passed without proving.** A wiring check satisfied by prose in a
heredoc whose delimiter was not a bare identifier — a shape bash accepts and the
guard's own error message recommends writing. A teardown rule with no fixture,
deletable with all fixtures green. Four static-skip spellings the scanner
missed, three surviving the formatter. An unreadable file reading as a clean
pass. A self-test whose fixtures all called their rule directly, so a whole half
of the dispatcher could be dropped without reddening. Fixtures 42 → 77.

**Three claimed-honest survivor lists were partly wrong.** Every "this mutation
survives but is not a hole" argument that was independently re-checked turned
out to contain at least one error. Treat a survivor list as a hypothesis.

**Workstream C's two journal-gated items are closed.** Kinds 10002/10050 are
`required: true` (all four consuming lanes were verified to publish both), and
`_assertWirePrivacyInvariants` was trimmed — partially, and the part that stayed
matters more than the part that went. Detail in the C section below.

---

## P0 — live product defects

### P0-1 · Android background location publishing is dead — FIXED 2026-08-03, UNVERIFIED ON A DEVICE

**As found on 2026-08-02** — line citations refreshed 2026-08-07; the tree no
longer behaves this way (see the fix below).

`MapShell._onPaused()` (`haven/lib/src/pages/map_shell.dart:1049`, handing off
via `_handOffMlsSession` at `:763`) stops the main-isolate publish scheduler and
hands off to the foreground service. The FGS isolate then called
`CircleManagerFfi.newInstance`
(`haven/lib/src/services/background_location_task.dart:513`, inside
`_openCircleManager`) while the foreground `NostrCircleService` still held the
Rule-14 `LiveSessionGuard` (`circleServiceProvider` is a plain `Provider`,
released only at logout). Both isolates share one OS process
(`haven/android/app/src/main/AndroidManifest.xml`, no `android:process`),
therefore one `LIVE_SESSIONS` registry, so `acquire` failed closed. The error
was swallowed at `:365-367`, `_circleManager` stayed null, and `_publishCycle`
returned forever at the `_circleManager == null` gate (now `:859`). `onStart`
ran once; no retry. *(The current code re-attempts the open every cycle via
`_ensureSession()` at `:859` and `_attemptSessionReclaim` at `:764`/`:795`.)*

So backgrounding shuts down the only working publisher and hands off to one that
cannot open the database. Permanent per session, not a rare race.

* **DONE:** `onDestroy` now calls `dispose()` before nulling the handle.
* ~~**OPEN:** the architectural fix.~~ **CLOSED — Route 1 shipped in `61c90de`;
  this bullet was stale and was re-reported as open on 2026-08-17.** The
  foreground now stops live-sync, disposes its `CircleManagerFfi` and **latches
  itself closed** on pause (`releaseForHandoff` / `endSessionHandoff` /
  `_handoffHolds` in `nostr_circle_service.dart`), so a straggler `initialize()`
  fails closed instead of silently re-taking the guard — the latch is what makes
  the release *durable* rather than merely instantaneous, and it is the part a
  naive "dispose on pause" would miss.
  The hard case this bullet worried about — foreground genuinely gone — is
  handled by `_attemptSessionReclaim`, and it is not a blind retry: it requires
  guard-held evidence, an unconsumed backoff, and **two independently-timed
  liveness probes with a real gap between them**, re-checks the guard *after*
  probing (so a guard that frees itself mid-probe gets a plain open, never a
  destructive release), and fails closed on every uncertain signal. Exclusion
  itself does not rest on any of that Dart logic: `LiveSessionGuard::acquire` is
  an atomic `HashSet::insert` under one mutex, so no Dart bug can produce two
  live sessions. The protocol also runs in a direction this entry never
  mentioned — `requestSessionHandover` lets the foreground reclaim the guard
  from the service when the service wins a cold-start race, with
  `_healLiveSyncIfStopped` recovering the engine if the reclaim was issued
  against a foreground that turns out to be alive.
  **Route 2 was evaluated and rejected**, recorded in
  `docs/P0_1_FGS_SESSION_PLAN.md`: it needs a real `SendPort` two-phase-ack
  transport, unresolved GPS-ownership decisions, and it reverses the pause-time
  relay shutdown — a metadata-minimisation regression. Route 1 does not need any
  of that.
* **DONE 2026-08-17 — the proof was a source-text scan, now behavioural.**
  `_ensureSession` / `_attemptSessionReclaim` were private and reachable only
  through the FFI-bound `onStart`, so `session_reclaim_gate_test.dart` could
  only assert that certain *strings* appeared in the file — it said so in its
  own doc comment. A `@visibleForTesting` seam set now drives the real method
  bodies, proving in strict order that a dead foreground releases only after
  both probes and the post-probe re-check, that a foreground answering the FIRST
  probe is never torn down, and that a guard freed between probe and re-check
  cancels the reclaim. **Residual:** the FFI handles are opaque with no host
  fake, so no host test can observe an actual publish after a successful
  reclaim; the `e2e-fgs-publish` lane covers the ordinary pause handoff but not
  a genuinely-killed main isolate through this path. That lane does not exist.
* **NO LONGER BLOCKED — REPRODUCED AT RUNTIME 2026-08-02** by the
  `e2e-fgs-publish` lane on its first run (CI 30753193231). The device check is
  moot; the emulator answered it. Observed sequence, from one logcat:

  ```
  15:14:35.583 [b1] checkpoint A2: foreground CircleManagerFfi open (Rule-14 guard held).
  15:14:37.300 [BackgroundTask] onStart (starter=TaskStarter.developer)
  15:14:37.738 [BackgroundTask] onStart FAILED: String
  ```

  The FGS isolate died 438 ms after starting, while the foreground held the
  guard, and never published. `_circleManager` stayed null exactly as the static
  analysis predicted. The lane's oracle attributed it correctly and unprompted.
* **SECOND REPRODUCTION, DIFFERENT STAGE — 2026-08-03** (CI 30792258968). With
  the pause-time handoff in place the FGS no longer fails at `onStart`; it fails
  one stage later, and silently:

  ```
  [MapShell] handoff: released=true
  [LiveSyncResubscriber] engine not running — full restart instead of delta
  [BackgroundTask] reclaim: declined, main isolate alive
  ```

  Releasing frees the guard for an INSTANT. A paused main isolate is not a dead
  one: a publish chain suspended mid-`await`, the live-sync re-subscriber
  reacting to a circle-set change, and the maintenance ticks that outlive every
  `MapShell` timer all call `getCircleManagerFfi()` and, on a free guard, simply
  re-open. The service's next 72-second tick then found the guard held by a
  provably-alive owner, its reclaim correctly declined (a reclaim is for a dead
  owner), and background publishing stayed dead through the very handoff meant
  to enable it.

* **FIXED 2026-08-03 — the handoff is now durable.** `releaseForHandoff` latches
  the circle service closed for the backgrounded window; every `initialize()`
  fails closed until the app is foregrounded again, so the single chokepoint
  every UI-isolate consumer already funnels through is what holds the handoff.
  The latch is paired with "and we are still backgrounded" so a missed clear
  lapses on its own rather than bricking the database for the process, and
  `_onResumed` ends it explicitly before anything needs the manager. Guarded by
  `scripts/ci/check_mls_session_single_owner.sh` (three sanctioned openers, one
  per isolate) so a fourth call site cannot bypass it.

  The `markForegroundActive`-handshake and `sendDataToMain`-routing options in
  the bullet above are consequently NOT needed for P0-1 itself. Routing remains
  interesting for other reasons (`docs/P0_1_FGS_SESSION_PLAN.md` §4-§7), and its
  own costs are recorded there.

**The lane that caught this twice is now green — 2026-08-07** (CI run
31216078806). `e2e_fgs_publish` passes with the durable handoff in place, so the
fix has runtime proof on the same oracle that produced both reproductions above.
Still an emulator: what remains unverified is a physical device and the
multi-process case, not the mechanism.

### P0-2 · location-settings copy shipped a false claim in 13 locales — FIXED 2026-08-10

`app_en.arb` promised "if the system closes Haven, updates resume when you move
or when the system next wakes the app." Re-verified before the fix rather than
taken on trust: `catchup_service.dart` and `ios_background_catchup.dart` contain
zero publish call sites, `HavenSLCHandler.swift:9-12` describes its own sweep as
"receive-only", and no SLC, geofence or activity-recognition exists anywhere in
`haven/android` or `haven/lib` — so "when you move" had no Android mechanism at
all, and the iOS one that does exist never sends.

**THREE strings carried it, not two.** `locationSettingsIntro` and
`locationSettingsIosLimitedNote` were known. The third —
`locationSettingsToggleSubtitle`, "Keep sharing when the app is closed" — was
found by a TRANSLATOR, not by the code audit, and it was the worst placed: it
renders directly beneath the toggle, immediately above the paragraph stating the
limit, so it contradicted the correction on the same screen. Same lesson as the
`clockSkewAnnouncement` find: an l10n reviewer traces where each string is
CONSUMED, which a code-first pass does not.

All three now say sharing stops until the user reopens the app, and that
background wake-ups only fetch other members' locations. Each `@description`
carries the reasoning and the file references, so the next editor inherits the
argument rather than the conclusion.

Translated into all 12 locales by four agents on disjoint file sets, then
reviewed by independent agents that translated none of the languages they
checked. Every language ACCEPT; nothing above MINOR; every MINOR either cosmetic
or pre-existing in an untouched neighbour.

**What the round taught, worth keeping:**

* **"Closed" is ambiguous in seven of the twelve languages.** `kapalı`, `بسته`,
  `بند`, `बंद`, `बन्द`, `geschlossen` and `إغلاق` all span "not on screen" and
  "shut down" — so the subtitle was not merely imprecise abroad, it was read as
  the false claim. Each fix pairs the platform term for background with an
  explicit RUNNING verb, which is what carries "still alive".
* **Grammar can carry a claim English can only state lexically.** Russian
  perfective future (`возобновится … только когда вы снова откроете`) binds
  resumption to a single user act; the old imperfective-habitual framing is what
  made the false promise readable. Japanese needed a cleft
  (`行われるのは…受信だけで`) because `だけ` after a noun phrase scopes over the
  NOUN — a literal rendering would have excluded fetching other data while
  saying nothing about sending.
* **Translators improved on the source.** Hindi and Nepali each added an
  exclusivity marker the English lacks ("resumes ONLY when you reopen"), and
  French added a contrastive `lui`, on exactly the privacy-critical point.
* **Reviewers caught what translators structurally could not:** cross-string
  inconsistency. German `sobald` / French `dès que` render "whenever" as a
  trigger moment, contradicting each file's own `Solange` / `Tant que` in the
  sibling `privacyWhatOthersSeeCannotPause`. Fixed.
* **One accessibility find worth the whole review:** German elided *Standort* in
  `dein eigener wird dabei nie gesendet`, leaving the nearest overt antecedent
  the PLURAL "circles' locations" — forcing a screen-reader user to reconstruct
  a singular in the one clause where being wrong means believing you are still
  visible. Two words fixed it.

**Left open, deliberately:** the iOS setting labels are wrong or untranslatable
in two locales — Japanese uses `「常に許可」` (Android's label; iOS ships `「常に」`)
and Nepali uses `'सधैँ'` though iOS has no Nepali UI, so that literal string is
never on screen. Both are pre-existing, both also appear in untouched neighbour
strings, and fixing one of a pair breaks the consistency that currently exists.
They belong to a separate pass over the OS-label strings.

### P0-3 · KeyPackage expires at 84 days → accounts silently uninvitable — FIXED 2026-08-04

**As found on 2026-08-04.** `decide_kp_maintenance` (then at
`haven-core/src/relay/maintenance/key_package.rs:236-278`; now `:307`) had four
branches, none time-aware; the module contained zero references to
`not_after`/`not_before`/`Lifetime`/`expire`. It now has five, and branch 2a is
the rotation gate — so the citation above points at the remedy, not the defect.
After the first successful
publish the `existing_d: Some(_)` branch always routes to
`build_kp_maintenance_events_reusing`, which republishes cached bytes, so the
KeyPackage is never re-minted. OpenMLS stamps a default 84-day `Lifetime`
(`openmls-0.8.1/src/key_packages/lifetime.rs`), and RFC 9420 requires an inviter
to validate it at Add time.

Amplifier: the heal path runs the same lifetime gate, so post-expiry a relay drop
cannot be repaired, and `MaintenanceService` swallowed the failure into a state
indistinguishable from "already healthy" (then
`haven/lib/src/services/maintenance_service.dart:44-53`; those lines now carry
the fix's own rationale — that the `.empty()` fallback is what let a dead
publish path read as a healthy one).

**FIXED 2026-08-04 — owner chose lifetime-keyed rotation.** Rotate at
`KP_ROTATE_AT_LIFETIME_FRACTION = 0.75` of the package's OWN lifetime, read off
the validated KeyPackage (`relay/maintenance/kp_lifetime.rs`), never off an
event timestamp.

*Why not the reference app's design.* White Noise rotates on a 30-day timer
keyed to the Nostr event's `created_at` and never parses `not_after` at all —
`grep` for `not_after|not_before|Lifetime` across its core returns nothing. That
is honest for it only because every publish there mints fresh material. **Haven's
heal path republishes cached bytes with a fresh `created_at`**, so an event-age
timer would silently reset on every relay heal while the real `not_after` kept
ticking: a green timer over an expired package. `heal_does_not_reset_the
_rotation_clock` is the test that exists for exactly this.

*Since the MDK v0.10.4 lifecycle (2026-10-04).* A heal no longer signs
anything: it republishes the signed event the account froze when it minted the
package (the `SignedPublicationArtifact` on MDK's durable
`KeyPackageLifecycleState`), byte for byte, so a healed relay holds the same
event id and the same `created_at` as every other. The clock still comes off
the package and not the event, because one path does still sign a second event
over an existing package — a slot repoint (`build_kp_slot_repoint_event`). The
test named above became two in `haven-core/tests/kp_rotation_e2e.rs`:
`a_heal_republishes_the_tracked_event_and_the_rotation_clock_does_not_move` and
`a_repoint_does_not_reset_the_rotation_clock`. The wire lane follows: its heal
phase requires the SAME event on the second relay, and a further phase requires
the package a Welcome consumed to be replaced in its slot.

*Reading the lifetime needed a dependency.* `not_before`/`not_after` are not
reachable through the pinned Dark Matter crates — the engine parses them but
surfaces the numbers only inside the error for a package that already FAILED
validation. `haven-core` now names `openmls` directly, which adds **zero
crates** (both already resolved transitively; `Cargo.lock` grew two lines) and
avoids putting a hand-rolled MLS wire parser in the crypto path. The reader
validates before reading, so a corrupt row cannot dictate rotation timing.
*(Since the MDK v0.10.4 migration the lifetime is read through MDK's own
`cgka_engine::key_package_metadata`, and `openmls` is a dev-dependency only, for
tests.)*

*Design points worth keeping:*

* **Rotation sits ABOVE the heal branch.** Healing first would republish aging
  cached bytes to the dropped relay and only then rotate — two publishes with a
  window where relays serve about-to-die material. `Rotate` targets every
  responder, not just the missing ones.
* **Unreadable lifetime rotates**, and reports a distinct action. "Assume
  fresh" is the defect being fixed; "assume stale" is bounded and
  self-correcting (the replacement is minted by our own engine, so the next
  tick reads `Known`), and a permanently-broken reader is visible rather than
  indistinguishable from health.
* **Migration is free by construction** — keying on `not_after` means an
  already-published account simply reads as past threshold on the next check.
  No special-case path, tested both directions.
* **Monotonic `created_at`.** NIP-01 breaks a `created_at` tie by keeping the
  LOWEST event id, so a same-second replacement can silently fail to replace.
  Copied from the reference app, which is the one piece of its design that
  transfers cleanly.

*A spec MUST we were violating is now closed.* Last-resort init material must be
deleted at the EARLIER of confirmed replacement publication or `not_after`.
Haven satisfied the first bound (the delete sits inside `if published`, and
`publish_event` returns `Ok` only on ≥1 relay ack) but **not** the second, so an
offline or relay-less device retained dead private keys indefinitely — the same
leak the reference app has. `purge_key_package_past_not_after` now runs before
any relay probe, since that bound is transport-independent. *(Since the MDK
v0.10.4 migration that step is `SessionManager::sweep_expired_key_packages`,
still first in the tick, over MDK's durable key-package lifecycle.)* The spec's stated
risk: compromising one lets an attacker decrypt every recorded Welcome to it.

*Failure surfacing, the amplifier that hid all of this.* The bigger conflation
was NOT the swallowed exception in `MaintenanceService` — it was that
`republish_key_package` picks its action BEFORE knowing whether the write
landed and signals the ack only through `relays_healed`, which is 0 on
`AllRelaysFailed`. A publish acked by **nobody** arrived in Dart labelled
`republishedFreshD` and scored as success. Classification moved into the FFI
mapping layer; `KeyPackageMaintenanceOutcome` is now a sealed
healthy/published/failed hierarchy whose `.empty()` constructor — the literal
collapse — is deleted, and the scheduler retries on a ladder instead of
sleeping a full interval while the account is uninvitable.

*`relays_targeted` separates two failures that looked identical:* nothing
configured (await user action) from nothing reachable (retry promptly).

*Testing.* 21 lifetime-reader unit tests; `tests/kp_rotation_e2e.rs` (11)
including a security oracle proving a deleted init key actually makes Welcomes
to that package undecryptable; 4 real-FFI tests; 21 Rust mutations and 4 Dart
mutations, 0 survivors. Plus the wire lane below.

*Wire proof — `e2e-kp-rotation`* (`tooling/e2e/ci/run-kp-rotation.sh`,
`haven/integration_test/kp_rotation_wire_test.dart`, 36 self-test fixtures).
Everything above observes rotation from the PUBLISHER's side; this proves the
part a user actually hits — a separate participant fetching from the relay gets
material that validates at Add time AND yields a working group. A Welcome that
is accepted but produces an unusable group is what a "did the Add succeed"
check would wave through, so the lane requires Alice to decrypt what Bob
publishes afterwards.

The threshold is reached by **backdating the device clock 70 days before the
first mint**, then restoring true time. A short-lifetime package was rejected
as unmintable (the 84-day span is not configurable anywhere Haven can reach,
and a hand-built package would not be what the production minter produced); a
forward jump is impossible because `strfry.conf`'s
`rejectEventsNewerThanSeconds = 900` refuses to accept anything from a device
ahead of it; a test-only threshold override was rejected on the precedent
`check_no_exporter_label_override.sh` sets. Backdating leaves the mint, the
stamped `Lifetime`, the reader, the arithmetic, the publish and the relay all
real — the only fiction is *when* the first package was minted, which is the
variable under test. It works because the relay's clock is the one that does
NOT move.

Non-vacuity: the lane requires TWO independent readings of the same claim — the
tick's own `rotatedExpiringMaterial` verdict AND a superseding relay event with
different `content` in the same `d` — so reporting rotation without publishing,
or publishing without re-minting, both fail. The elapsed fraction is computed
from WIRE timestamps and must fall strictly between 75% and 100%, which is also
what separates "threshold fired" from "already expired" (the action name alone
cannot: `rotatedExpiringMaterial` covers both).

**Known gaps, stated rather than implied:** Bob is a separate identity, DB and
MLS state but the SAME OS process — the repo has no multi-process E2E harness.
Android only; `adb root` + `date` has no `simctl` equivalent. 70 days is
simulated, not waited. And the converse heal case is unreachable on the wire by
construction (rotate precedes heal, so a past-threshold package can never be
healed), so the wire lane proves the reachable half and the host suite covers
the other with a fabricated lifetime.

**Lane status:** wired at `ci.yml:206-209` and green as of CI run 31216078806
(2026-08-07). Host-side, `relay::maintenance::kp_lifetime` is 21/21,
`kp_rotation_e2e` 11/11, and `run-kp-rotation.sh --self-test` 36/36.

**Adjacent spec deviation — FIXED 2026-08-16.** `mint_d()` generated 16 random
bytes → a 32-char hex `d`, where the Nostr binding requires exactly one
64-character lowercase hex value decoding to 32 bytes. It now mints 32.

The consequence was not cosmetic, which is why this was worth doing rather
than noting: `transports/nostr.md` prefaces its cardinality table with "if a
required singleton tag is missing, repeated, has no value, or has extra values
beyond the one defined here, the event is malformed", and
`foundation/key-packages.md` requires an inviter to "reject malformed …
candidates before selecting one". A strictly-conformant peer therefore drops
Haven's 30443 — **the same silent uninvitability the whole rotation feature
exists to prevent, arriving by a different route.**

*The "code is authoritative" check was run and found nothing to resolve*, which
is the part worth carrying: `MARMOT_PROTOCOL_KNOWLEDGE.md` records that the
published spec trails the code in places, so a spec-only argument is not
sufficient here. At the pinned rev the adapter checks only `is_empty()` (its own
test asserts a 6-char non-hex slot), the peeler never parses 30443 at all, and
both Haven's and White Noise's receive paths ignore `d` entirely. 64-hex
satisfies every consumer, strict and lenient alike — a strict improvement, not a
trade.

*The risk argument was verified rather than trusted.* `mint_d` is reachable from
exactly one branch — `Republish { existing_d: None }`, i.e. no stored slot AND
no adoptable on-relay `d`; `Rotate`, heal and `SeedD` all pass `Some`. Storage is
`d_tag TEXT` with no width constraint and the wire lane only ever compares `d`
for equality. So the entry's original claim holds: only genuine first publishes
change slot width.

**Residual, deliberately left:** existing installs keep their 32-char slot
forever and stay malformed to a strict inviter. Closing that needs slot
retirement — a fresh conformant `d`, a NIP-09 kind-5 retracting the orphaned
coordinate, and a migration sentinel — across the FFI, the DB and Dart. Doing it
WITHOUT the retraction would be a regression: lenient peers would keep selecting
an orphaned event whose init key has been deleted. The binding's "a replacement
MUST reuse the same `d`" also outranks the width rule for a coordinate peers
have already cached, which is why re-minting legacy slots is not the fix.
Related wording note: `pick_seed_d` / `RelayKpPerRelay::min_d` filter adopted
on-relay `d`s on `!is_empty()` alone, while two doc comments describe that branch
as adopting a "well-formed" one. The behaviour is deliberate (rejecting a legacy
seed would fork the slot); the prose is looser than it sounds.

**Also found:** `MockRelay` does not implement NIP-01's lower-event-id
tie-break — it takes the last write. Discovered by asserting the spec and
watching it fail. This makes the same-second hazard WORSE, not better, since
the same tie can resolve differently on different relays.

### P0-4 · Catch-up drops offline backlog — FIXED 2026-08-11

`haven-core/src/relay/catchup.rs` fetched one page and stopped. Per NIP-01,
`limit` returns the **newest** *n*, so a larger window came back truncated at the
bottom and its oldest events were never delivered.

* **DONE (earlier):** saturation detection. On a truncated window the cursor is
  held (`cursor_advance_ms`), so the tail is no longer silently skipped past.
* **DONE:** backward paging. `catchup::Pager` re-issues the request bounded above
  by the oldest event served, until every responding relay answers short. The
  termination rule is the security-critical part and is documented on
  `Pager::step`: the next `until` is a REMOTE number, so it is taken as the
  **maximum** across the relays that truncated (one poisoned relay cannot curtail
  the chase of the others) and obeyed only inside a locally chosen, strictly
  descending band `[since, window_open)`. Everything else — page budget (8), the
  per-circle event ceiling, the deadline, a chase that produced nothing, a
  boundary that does not descend — halts with the window still marked incomplete
  and the cursor held. `windows_truncated` now counts "could not complete", and
  the whole chain still rides the ONE local `opened_at_secs` anchor.
* **DONE (found by review, blocking):** an empty page from a relay we were still
  draining is a FAILED READ, not an empty range — `fetch_events_per_relay`
  reports a post-handshake fetch error as `responded == true` with no events, and
  reading that as "drained" advanced the cursor over a tail we had local proof
  existed. Sound because `until` is inclusive and the boundary is the max across
  truncating relays, so such a relay must return at least the event at its own
  bottom.
* **DONE (found by review):** every page is now bounded above by the window's
  open time, the first one included. Left unbounded, a page-full of future-dated
  `kind:445`s — mintable by any observer of the circle's public `#h` — put the
  boundary at the band's ceiling and froze the cursor for the price of one
  publish.
* **Also fixed, and the reason the earlier half was inert in production:** the
  page limit was 512 while NIP-11 lets a relay CLAMP a larger `limit` to its
  `limitation.max_limit`. strfry ships that cap at 500 — as do all three of
  Haven's default relays, and `tooling/e2e/strfry.conf` — so `len() >= 512` could
  never be true, saturation was never detected, and the cursor advanced straight
  over every tail. The limit is now 500 and
  `catchup_sweep_e2e::a_relay_that_clamps_our_limit_still_gets_fully_drained`
  drives a relay configured exactly like strfry. This supersedes the B8 note
  below about saturation being untestable in CI.

* **DONE 2026-08-17, two defects the chase itself carried.** *(a) An
  exclusive/inclusive off-by-one froze short windows.* `bound_secs` is
  exclusive while the first page's `until` is the anchor itself, so the two
  ranges differed by exactly one second: any window whose events all landed in
  the sweep's opening second produced a boundary equal to `bound_secs`, which
  `Pager::step` correctly refuses as non-descending — so the window never
  completed. The fix is one token (`bound_secs = opened_at_secs + 1`): the
  opening second is re-asked **once**, and the answer decides empirically rather
  than by inference — nothing new means drained, anything new means hold. It
  cannot loop, since from round two `bound_secs` is the previous `until`, and it
  is strictly better in the multi-relay case, because a relay pinned at the
  ceiling no longer curtails another relay's still-descending chase. *(b) A cold
  connect deadlocked the cursor.* `silent` was seeded on `events.is_empty()`
  regardless of `responded`, and `fetch_events_per_relay` reports a failed
  connect identically to "answered with nothing". Since the background worker
  builds a fresh relay pool per wake — and `nostr-relay-pool` schedules no
  automatic retry, giving exactly one attempt per page — a relay reliably slower
  than the connect timeout was silent on page 1 and spoke on page 2 on *every*
  wake, so the window never completed and the cursor never advanced. No attacker
  required. Only a relay with `responded == true` now joins `silent`.

**Residuals, each documented at its own definition site.** They were all
described as conservative — "a re-fetch or a delay, never a skip" — and that
was the claim adversarial review falsified on 2026-08-17: the one-second
clamp residual under item 1 is a genuine DROP, and items 1-3 as originally
written each hid a defect worse than the residual they named. Read the
sub-entries, not this heading.

1. ~~*A relay capping BELOW 500* still defeats the truncation signal.~~
   **CLOSED 2026-08-17 by asking instead of guessing.** Neither recorded option
   was taken: NIP-11 `limitation.max_limit` discovery only helps relays that
   publish a cap and buys an HTTP client, a cache, an invalidation policy and a
   new failure surface on the background-wake path; a smaller page size is the
   same partial fix at 5x throughput cost with a guessed constant. Instead, when
   a round brings nothing new AND somebody's non-empty page was a repeat, the
   chase issues one page ONE SECOND LOWER (`PageStep::Confirm`). Nothing back
   means nothing was below; events back means the relay was clamping. Bounded to
   one step per stall, and strictly stronger completeness, so it can add
   conservatism but never loss. Found while fixing it, and worse than the entry
   above: with a cap at or below the number of events sharing the boundary
   second, the sweep retrieved **2 of 8 events, reported the window complete and
   advanced the cursor** — a live Rule-12 silent drop that neither half of the
   contribution rule could see.
   *Residual:* events a clamping relay hides AT the confirming boundary second
   are addressable by no `until` at all. That is a DROP, not a delay — the cursor
   advances past them and the tally calls the window clean — and if a commit
   lands there the epoch chain strands. Documented at the definition site.
2. ~~*A PARTIAL read reads as a short page.*~~ **CLOSED 2026-08-17.** The
   recorded route was wrong and following it literally would have shipped a
   hole: `Relay::stream_events` recovers only `CLOSED` and auth failures, while
   a subscription timeout, an idle timeout, a mid-delivery disconnect and a pool
   shutdown all end that stream with `None` — byte-identical to a clean EOSE, so
   the two cases this residual is actually about would have stayed invisible.
   The information exists one level lower, in the raw
   `RelayMessage::EndOfStoredEvents` on `Relay::notifications()`, which is what
   `RelayFetchOutcome::drained` is now derived from. The old clock-based
   `CATCHUP_CUT_OFF_ROUND` heuristic is deleted as strictly subsumed (any relay
   whose delivery its own timeout cut off did not EOSE) and strictly worse in
   the other direction (it timed connection setup and every relay in the list,
   so it false-positived on a complete-but-slow round).
3. ~~*A window that stays above `8 x 500` never finishes.*~~ **CLOSED
   2026-08-17**, and the first fix was wrong in a way only measurement caught. A
   halted chase persists the `until` of its last issued page as a per-circle
   backfill floor; the next sweep runs its normal top-down pass FIRST and in
   full, and only then resumes the descent. The floor licenses no claim by
   itself: it is a request ceiling THIS DEVICE issued, never a timestamp a relay
   handed us, it is bounded by local quantities at write and re-checked at read,
   and a resumed pass still has to complete its own chase under the same two
   gates. Backfill is ADDITIVE rather than a replacement, because a replacement
   would let one relay minting a single event per page starve the honest relays'
   fresh traffic entirely.
   *The first version still cycled.* Adversarial review observed six sweeps in
   which sweeps 4-6 were byte-for-byte sweeps 1-3, the cursor pinned forever and
   the floor walking back UP every third sweep, each cycle burning both page
   budgets and re-ingesting 72 events — the same "quietly stops converging"
   stall one level up. The cause was not the floor being cleared (raising it
   instead just oscillates between two values); it is that an advance can only
   ever be the ceiling of a band ONE pass finished. Fixed by composing the two
   passes: a halted pass has retrieved everything strictly above where it
   stopped, a resumed pass starting exactly there continues without a gap, and
   if the pair reaches at or below the cursor the window is covered. Both inputs
   are local. **The shipped test could not see the cycle** — it stopped one
   sweep before it became observable.
4. *A relay that misses round 1 but answers a later one* contributes a page
   bounded by that round's `until`, so its events above the boundary were never
   requested — the same coverage assumption `cursor_advance_ms` already documents
   for partial relay coverage, now reachable inside one chain. Fix if wanted:
   record round 1's responder set and require the completing round's responders
   to be a subset. **Follow-up.** *Sharpened 2026-08-17:* this is the residual
   the cold-connect fix above consciously accepts. Treating an unreachable relay
   as silent would have been the alternative, and it deadlocks — so the choice
   is between losing a subset of one relay's above-boundary events and never
   advancing the cursor at all. What is given up is a strict subset of what
   `cursor_advance_ms` already accepts for a relay unreachable throughout, so it
   adds no exposure that was not already accepted; it is now reachable by a slow
   relay rather than only by a partial-coverage one.
5. *Wake-budget shape change.* Eight sequential rounds cannot fit a 20–25 s wake,
   so the deadline is the real bound; one badly backlogged circle can consume a
   whole wake where it previously cost one round, leaving later circles for the
   next wake. ~~And because the chase fetches every page before ingesting any, a
   deadline landing mid-chase applies nothing and defers the whole union.
   Per-page ingest is the obvious answer and is a **follow-up**.~~ **The
   per-page half is CLOSED and this text was stale** (re-reported as open
   2026-08-17, corrected the same day): `ingest_page` is called INSIDE the chase
   loop, once per round, so a deadline landing mid-chase keeps everything already
   applied. The deadline also bounds the chase itself, not merely the ingest
   within it — with the reason stated at the site: a circle whose relays keep
   answering in full must not eat the whole wake and starve the circles behind
   it. What remains true is only the first sentence: the wake budget, not the
   page budget, is the practical bound on a badly backlogged circle.

### P0-5 · Unauthenticated remote cursor poisoning — FIXED 2026-08-04 (all paths)

Discovered while building the Workstream B clock-skew lane; it is the severe
form of what B8's finding (3) records as a benign clock-skew shape.

**Anyone who has ever observed one of a circle's kind-445 events can
permanently kill that circle's offline catch-up for a chosen member, at will,
for the cost of one event.** No membership, no key material, no authentication
of any kind.

Two independent routes to the same primitive, both landing on the same root
cause — **the persisted sync cursor is derived from the inbound event's OUTER
`created_at`, which is never authenticated for any outcome.** The engine
authenticates the *inner* MLS message; the outer timestamp is a free field
chosen by whoever signs the wrapper, and nothing on the receive side binds
outer to inner (the peeler binds them at *wrap* time only,
`transport-nostr-peeler/src/peeler.rs:162-170`).

1. **Pre-authentication expiration screen.** `SessionManager::process_event`
   short-circuited any event whose NIP-40 `expiration` was past +
   `RECEIVER_EXPIRATION_GRACE_SECS` to `Stale` **before**
   `event_to_transport_message` and before any MLS work. Both cursor gates
   (`live_sync/processor.rs`, `catchup.rs`) treat `Stale` as "advance past
   this".
2. **Re-wrap of a genuine ciphertext.** Take a real kind-445 off the relay,
   re-sign the same content under a throwaway key with an attacker-chosen
   `created_at`, and omit the `expiration` tag. The outer ChaCha20-Poly1305
   layer still opens (same ciphertext, same exporter secret), the inner MLS
   message is genuine and authenticates, the engine returns `Processed` — and
   the cursor advances to the attacker's timestamp. **Works against a fully
   conformant relay and needs no expiration tag at all.**

Routing is by subscription id and the `h` tag, and the `h` tag IS the public
`nostr_group_id`, visible to every relay observer.

Consequence: `since_for_stream` re-derives every subsequent REQ floor from the
poisoned cursor, so every legitimate event below it is outside **every**
future request. The cursor is persisted, so it survives restart. A stranded
location ages out harmlessly; a stranded **commit** breaks the epoch chain
permanently — the exact consequence `catchup.rs`'s own doc gives as the reason
saturation must hold the cursor.

Two further findings from the same investigation:

* Garbage content with a valid `h` returns `IngestOutcome::Stale { PeelFailed }`
  (`cgka-engine/src/message_processor/ingest.rs:309,327,379,402`), which both
  gates also treat as advancing.
* **A future-epoch application message is `Stale { PeelFailed }`, not
  `Buffered`.** So the "the cursor stops at the first `Buffered`" protection
  that the `catchup.rs` and `processor.rs` module docs claim does NOT cover
  the out-of-order case they describe. The docs were asserting a safety
  property the code does not have.

* **DONE (phase 1) 2026-08-03 — a pre-auth drop can no longer move a cursor.**
  `IngestOutcome` / `StaleReason` are upstream `cgka-traits` types, so no
  variant could be added. Instead `process_event` returns a Haven-local
  `ScreenedIngest { Ingested(IngestEffects), RejectedBeforeAuth(_) }`
  (`nostr/mls/types.rs`) — two variants, no field to forget, and the only
  accessor is `fn ingested(self) -> Option<IngestEffects>`, so a caller who
  ignores the `None` arm loses the effects (fails safe) rather than inheriting
  a synthetic "engine said stale" (fails open). `RejectedBeforeAuth` carries no
  timestamp, so there is nothing in the value to advance a cursor *from*. Both
  gates return before routing, publish-work resolution and convergence drain.
  Structurally guarded: `#[deny(clippy::wildcard_enum_match_arm)]` on the two
  cursor-deciding functions makes a future variant silently inheriting
  "advance" a hard error under `-D warnings`. Every cursor advance is also
  clamped to `now` via a shared `cursor_ms_for_event`. 8 mutations, 0
  survivors.

  Catch-up treats the new outcome as SKIP, not STOP, deliberately: the screen
  fires on NIP-40 expiration, and a window opened after any offline gap longer
  than the ~228 s TTL legitimately *begins* with genuinely expired locations
  (a non-NIP-40 relay still serves them). Under a STOP rule the contiguous
  prefix would terminate at index 0 on every such sweep and an attacker would
  buy a permanent stall for one event.

* **DONE (phase 2) 2026-08-04 — the cursor no longer derives from any
  attacker-writable field.** The governing rule is an asymmetry: the ADVANCE
  comes from a trusted local fact; remote timestamps may only HOLD IT BACK.

  *Catch-up* anchors to the **fetch-window open time** — a local `now` read
  taken before the circle's REQ is issued, which doubles as the `since`
  derivation's `now`. A complete window means "these relays handed over
  everything they held as of the moment I asked", and that instant is exactly
  the claim being recorded.

  *Live-sync* anchors to **EOSE**, which turned out to be reachable:
  `RelayMessage::EndOfStoredEvents` arrives on the pool notification stream
  (`nostr-relay-pool-0.44.3/src/relay/inner.rs:1048,413`) and was previously
  folded into a blanket `Ignore`. It now rides the **same bounded mpsc channel
  as events**, deliberately, so the worker sees it only after draining every
  stored event that preceded it. A new `live_sync/anchor.rs` holds a per-circle
  generation `{opened_at_secs, eose_consumed, hold_back_secs}`, opened at each
  REQ issue and redeemed once. `process_group_event` now writes **no cursor on
  any path** — a categorical statement, not a filtered one.

  The advance is `min(local_window_open_time, oldest_unapplied_created_at)`
  clamped to `now`, and `advance_sync_cursor` is monotonic-max. The only
  remotely-written input sits on the `min`'s LOW side, so it can lower the
  result but never raise it, and a hostile low value is a no-op rather than a
  regression. An attacker injecting any number of kind-445s at any `created_at`
  therefore cannot push the persisted REQ floor past a legitimate event.

  **23 mutations, 0 survivors** — three survived first encoding and are
  recorded as such: the rewritten replay test (both rules landed in the same
  second, so it discriminated nothing until a deliberate settle was added), the
  buffered-hold test (fixed by backdating the event), and `Unprocessable` (no
  test existed at all). The mutation runner itself had a bug — its
  compile-error grep matched cargo's own `error: test failed` line — so the
  first three runs were re-done after fixing the detector; no "caught" result
  is a disguised compile failure.

* **`PeelFailed` resolved: do NOT hold.** The fetch-window design makes the
  correctness half moot — `PeelFailed` no longer feeds the advance *value* at
  all — and answers the availability half against holding. The engine already
  persists an undecryptable message as `PeelDeferred` and re-peels it when the
  missing commit lands, so recovery is the engine's, not the cursor's. A
  Haven-side hold would freeze the cursor of any client temporarily unable to
  decrypt, grow the window until `saturated` froze it permanently, and hand an
  attacker a permanent stall for one forged garbage event. Encoded as mutation
  M23, which breaks six tests.

* **Two design costs, accepted and stated.** (a) The catch-up gate requires
  ≥1 relay to respond, not unanimity — unanimity would freeze any circle
  carrying a permanently-dead relay URL, which is the self-inflicted DoS this
  work was told not to create. (b) The live cursor now moves only at re-anchor
  points (start / resume / delta subscribe / bucket re-issue) rather than
  continuously, so a long-lived desktop-style session replays more history on
  restart. On mobile `resume_after_background` fires every foreground and the
  catch-up sweep advances the same cursor independently, so freshness is
  unaffected.

* **The malformed-payload stall lever — CLOSED 2026-08-04, owner-directed.**
  A malformed 445 used to return `Unprocessable`, which HELD a generation's
  advance at an attacker-chosen low timestamp. Bounded to a stall (never a
  skip, never a regression, since the write is monotonic-max) and not new — the
  old contiguous-prefix rule stalled identically — but mintable at will.

  `PreAuthRejection::Malformed` now classifies it as SKIP. The justification:
  `event_to_transport_message` is a pure parse that runs BEFORE the engine, and
  a delivered event with a valid signature but unparseable content was *signed*
  that way, so it is substantively a pre-authentication rejection rather than an
  un-applied message.

  **The boundary is the load-bearing part.** Only failures from that pure
  pre-engine parse may take the arm. A failure originating in the engine, in
  decryption, or anywhere that has already touched key material must keep
  holding the cursor — reclassifying those would hand an attacker a SKIP
  primitive, which is the exact thing this whole item exists to prevent.

  Trade-off accepted explicitly: a genuine peer emitting an unparseable commit
  is now stepped over rather than stalling until someone notices.

* **The residual `Buffered` hold remains, and is correct.** An inbound event
  during this device's own publish-before-apply window still holds the
  generation's advance. That is not attacker-controlled in the same way and the
  hold is the right behaviour there.

* **The Dart poll path — DELETED 2026-08-04, not fixed.**
  `NostrCircleService.advanceGroupCursorToEventSecs` and its FFI
  `cursor_advance_group_to_event` advanced the bare `STREAM_GROUP_445` cursor
  straight from an event's `created_at`, with no clamp and no window. It was
  verified to have no reader — every REQ anchor uses the per-circle
  `group_cursor_stream(hex)` key — so it was write-only and could not interfere
  with the fix above.

  Deleting beat fixing. Dead code carrying a live defect is worse than either
  alone: the danger was never what it did, it was that someone would wire it up
  later without knowing it was unsafe. Zero references now remain in
  `haven-core/src`, `haven/rust_builder/src` or `haven/lib`.

* **The INBOX stream had the same hole, and it was the worst instance — FIXED
  2026-08-04.** `inbox_1059` was advanced straight from a gift wrap's outer
  `created_at`. Unlike the group poll path, **this stream is read**
  (`live_sync/session.rs` derives the inbox REQ floor from it).

  *The threat model is cheaper than the group case and open to the whole
  network.* A kind-1059 is routed by a `#p` tag carrying the recipient's public
  key — published in their kind-0 profile, their kind-10002/10050 relay lists
  and every kind-30443 KeyPackage — and their inbox relays are public too. The
  wrapper is authored by a throwaway ephemeral key **by construction** (NIP-59),
  so there is no author to check. The peel path consults **no MLS state** and
  nothing binds the outer `created_at` to the payload: it needs only a valid
  outer signature, a NIP-44 envelope to the victim's *public* key, rumor kind
  444, one 32-byte `e` tag and non-empty content. No KeyPackage fetch, no group,
  no real Welcome. Cost: one encryption and one publish.

  *And the consequence is total, not partial.* rust-nostr's
  `EventBuilder::gift_wrap` **backdates every wrap by 0–48 h**
  (`RANGE_RANDOM_TIMESTAMP_TWEAK = 0..172800`). Once a future-dated wrap parks
  the cursor ahead of the clock, `cap_timestamp_to_now` pins every later floor
  at `now` — below which even a wrap published *this second* falls. **Invitation
  delivery stops entirely**, permanently and across restarts, because the
  advance is monotonic-max and could never come back down.

  *Fix.* Dart's cursor write was deleted outright and the advance moved into
  Rust, mirroring the group plane: a new `InboxAnchor` opened at the inbox REQ's
  local clock reading and redeemed once on that REQ's EOSE. It deliberately has
  **no hold-back input at all** — `consume_eose(now_secs)` has no parameter a
  wrap timestamp could be threaded through in either direction, because an
  unpeelable wrap is the inbox's analogue of `RejectedBeforeAuth`, and letting
  it hold would sell anyone who knows the victim's npub a permanent stall for
  one free event. `wrap_created_at_secs` was removed from `LiveSyncEvent
  ::Welcome` and `FfiRelayEvent` entirely: it had no other consumer, and leaving
  a remote timestamp next to a cursor is the footgun.

  *A migration was required and is easy to miss.* Deleting the writer does
  nothing for an install that already took a poisoned value, and monotonic-max
  means it could never recover on its own. `CircleStorage::clamp_sync_cursor
  _down_to` (a conditional `UPDATE … WHERE last_synced_ms > ?`, never an upsert)
  is now called from `LiveSyncCore::repair_future_cursors` on every start, for
  the inbox and every subscribed group stream.

  *Two MORE instances found by the sweep*, both unused FFI writers, both
  deleted: the generic `cursor_advance` (let the foreground write any stream to
  any value) and `cursor_seed_if_unset` (could seed a fresh install's cursor to
  any value). **Nothing outside `haven-core` writes a cursor now**, and the
  guard bans `advance_sync_cursor`, `seed_sync_cursor_if_unset`,
  `STREAM_GROUP_445` and `STREAM_INBOX_1059` anywhere under
  `haven/rust_builder/src` — rename-proof, and it covers the whole class rather
  than the three instances.

  *Two things the original framing got wrong*, recorded so the next reader does
  not repeat them: `invitation_provider.dart` was NOT the exploitable writer —
  that poller runs only when `liveSyncEnabled == false`, and in that build
  nothing reads `inbox_1059` (its own `since` is a fixed `now − 2 d 1 h`). The
  live writer was `subscription_service.dart`'s `LiveEventRouter._handleWelcome`.
  And the 7-day lookback does not bound backward poisoning here — it is
  subtracted from a number already ahead of the clock.

  *One mutation survived and is reported as such:* an unconditional clamp to
  `now` is indistinguishable from the legitimate EOSE advance at the e2e level,
  since both land on the same value. It is caught at the storage layer, and the
  e2e test was renamed to what it actually proves.

* **The module docs were asserting a safety property that does not exist**, and
  are corrected. Both `catchup.rs` and `processor.rs` claimed the cursor "stops
  at the first `Buffered` (future-epoch) outcome". False twice over: a
  future-epoch application message is `Stale { PeelFailed }`, and `Buffered`
  actually signals *this device's* publish-before-apply transition.
  `cursor_ms_for_event` now carries a "NOT the cursor advance" warning so
  nobody reaches for it again.

* **`tests/live_sync_cursor_replay_e2e.rs` rewritten** around the corrected
  invariant (its header had pinned the vulnerable behaviour as intended), with
  restart-persistence coverage kept and extended. Three tests in
  `live_sync_engine_e2e_test.rs` and one delivery oracle in `session.rs` needed
  the same treatment: once the cursor moves on EOSE regardless of what was
  routed, a cursor assertion passes vacuously, so those oracles were re-anchored
  on decrypted `LiveSyncEvent::Location` instead.

* **Deliberately NOT done:** moving the expiration screen after MLS
  authentication. It is tractable, but it is not the stronger fix — the
  attacker still reaches the cursor gate via `Processed` and `PeelFailed`
  regardless — and it would run the crypto *before* the check on a screen
  whose stated purpose is defending against a malicious relay replaying stale
  ciphertext, while introducing a new correctness cliff (the receiver would
  re-derive the sender's expiration from its own view of a mutable, committed
  group component, silently discarding authenticated locations on a mismatch).

* **Not a risk:** infinite refetch of expired events. `nostr-database` refuses
  to save an expired event and filters expired events out of every query
  (`nostr-database-0.44.0/src/helper.rs:193,216`), so conformant relays
  genuinely evict; re-dropping is cheap and idempotent regardless.

---

## Workstream A — make "green" mean something

| # | Item | Status |
|---|---|---|
| A1 | `cargo test` + `--all-targets` clippy for `rust_builder` (31 tests at the time, 46 today, incl. 4 privacy oracles, never ran) | **DONE** |
| A2 | Wire orphaned `scripts/ci/check_no_tile_cache_secrets.sh` into repo-guards | **DONE** |
| A3 | Fail the run when tests *skip*; an all-skipped run is textually identical to an all-passed run | **DONE (host suites)** — see below |
| A3b | **Fail the run when tests FAIL but `flutter drive` exits 0** — CONFIRMED LIVE and **DONE 2026-08-02**. See below | **DONE** |
| A4 | `scan-logs-for-secrets.sh` exits 0 when its log files are absent — the crash case. 3 of 6 lane runners never invoke it. Extend `PATTERNS` to hex/base64/bech32 | **DONE 2026-08-03**. See below |
| A5 | Per-path coverage floors + a ratchet. The gate is a single global aggregate (80%/50%), so any critical file may sit at 0%. The Rust threshold also passes on a parse failure | **DONE 2026-08-03**. See below |
| A6 | iOS lanes retry on *any* failure with no flake classifier (`e2e-ios.yml:181,211` (deleted)), unlike Android's narrow `is_connect_flake` | **DONE 2026-08-03**. See below |
| A7 | Poll/live-sync define leakage: 5 lanes omit the define and silently inherit `liveSyncEnabled = true` | **DONE 2026-08-03**. See below |
| A8 | 4 emulator lanes lack a coreutils `timeout` wrapper; several step caps sit below worst-case runtime (integration 35m vs ~84m) | **DONE 2026-08-03** — first half held, second half was backwards. See below |
| A9 | `haven-core` cannot take `--all-targets` clippy: 71 pre-existing lint errors in never-linted `#[cfg(test)]` code | **DONE** — the count was 123, not 71. See below |
| A10 | The vacuity floors keeping the E2E guards honest were hardcoded minimums, not repo-derived counts (≥10 steps / ≥8 drives against an actual 35 / 18) | **DONE 2026-08-09**. See below |

**A3 — skips are now declared, and the original counts were wrong in both
directions.** The measured surfaces, from real runs on a clean tree:

| Surface | Skips | What they are |
|---|---|---|
| `haven-core` `cargo test` | **21** | 4 live-Blossom round trips, 3 real-OS-keyring SQLCipher openers, and **14 ```` ```ignore ```` doctests** — a surface the item never mentioned |
| `haven/rust_builder` `cargo test` | **5** | real-OS-keyring twins of FFI tests that run in-memory |
| `haven` `flutter test` | **22** | 19 pseudo-locale sweep (gated on the deliberately uncommitted `app_en_XA.arb`) + 3 `Platform.isAndroid` permission cases |

All 26 Rust and 22 Dart skips classify as **legitimate**: every one is gated on
an environment fact a hosted runner cannot supply, and all but the pseudo-locale
sweep have a sibling that DOES run and asserts the same invariant
(`storage_encrypted_opens_or_reports_keyring_unavailable`, the in-memory keyring
twins, T9–T11's `isAndroid` seam). None was an accidental disablement. The two
findings worth carrying: the 14 ignored doctests are unverified API prose that
no reporter had ever named (```` ```no_run ```` would at least compile them),
and *nothing in the repo asserted any of these counts* — the entire set could
have gone to zero silently.

Enforced by `scripts/ci/check_no_undeclared_skips.sh` against
`scripts/ci/expected_test_skips.txt`, wired into the jobs that already run the
tests: all three `rust-check.yml` cargo jobs — `haven-core`, `rust_builder`, and
the `e2e-tooling` job added since (`tooling/e2e/local-relay`, surface
`e2e_tooling`, currently zero declared skips) — (`cargo test | tee`, `set -o pipefail`
so `tee` cannot eat the exit code) and `coverage.yml`'s Flutter job (via
`--file-reporter=json:` — a second reporter alongside the console one, so it
costs no extra run). `repo-guards.yml` carries only the hermetic `--self-test`
(14 fixtures). Failure is symmetric: an undeclared skip fails, and so does a
manifest entry no longer matched, because a stale allowance means the proof it
guarded is gone. The reason string is matched verbatim, so a gate changing cause
(keyring → "flaky") is also a failure. The extractor cross-checks its own parse
against the `N ignored` summaries, so it cannot rot into "0 skips, all
declared".

**Corrections to the item as written.** "~15 keyring-gated proofs" is 11
(3 + 5 keyring, plus 4 Blossom) and misses the 14 doctests entirely. "8 of 10
`e2e_combined` tests" does not hold: `e2e_combined.dart` declares 2
`testWidgets` and contains **zero** `markTestSkipped`. The real integration
figure is **24 of 55** `testWidgets` under `haven/integration_test/` carrying a
`markTestSkipped` escape hatch, concentrated in `relay_customization_publish`
(5/6), `relay_resync_convergence` (3/4), `encryption_pipeline` (2/3) and
`circle_service_remove_member` (2/4) — plus every B-series lane target added
since, each of which is 1/1 or 2/2.

~~**Still open: the `flutter drive` half.**~~ **CLOSED.** A skip there is
*invisible to the driver by construction* — a `testWidgets` body that calls
`markTestSkipped()` still completes, so the binding records `_success` and
`integrationDriver()` cannot distinguish it from a pass. `Response.toJson`
serializes only failures, so no driver-side backstop is possible either.

**Two things this entry got wrong, corrected 2026-08-17 by reading the SDK
rather than reasoning about it.** First, `~N` is not the available signal on
these lanes — it is the BLIND one. `flutter_test`'s `test_compat.dart` files a
test by `isPassing`, and `Result.isPassing` is `success || skipped`, so a
runtime `markTestSkipped` lands in `reporter.passed` and **`~N` never moves**;
only a static `skip:` reaches `reporter.skipped`. `~N` does move on the iOS
`flutter test -d <udid>` lanes, which run package:test's reporter instead. Two
reporters, two behaviours — a gate built on the column would have watched the
one thing that cannot see this. The signal that does work is the skip MESSAGE,
which both reporters emit with a two-space indent. Second, `drive-log-lib.sh`
already asserted on `~N` (a non-zero column with no failure component is
already a lane failure, pinned by a fixture).

The measuring run was never needed either: `tooling/e2e/expected_drive_skips.txt`
derives, per call site, why each of the 23 `markTestSkipped()` calls cannot fire
in the lane that drives its target — so the expected set is ZERO by derivation,
with nothing to measure. It is enforced statically (`--check-manifest`
reconciles rows against the tree; undeclared, stale, changed-reason, duplicate
and field-count all fail) and at runtime (any declared reason appearing in a
drive log fails the lane).

**The hole that WAS open was the other premise.** The zero-skip claim rests on
two: that every `markTestSkipped` is unreachable (enforced), and that nothing is
skipped STATICALLY (argued in a comment, asserted nowhere) — and the second is
the one a one-word edit falsifies, since `skip:` is the ordinary way to disable
a Dart test and the manifest check greps only for `markTestSkipped(`. Now a
repo guard. Note it inverts the file's own convention deliberately: the other
rules strip generously because they assert a PRESENCE, so over-stripping fails
safe; this one asserts an ABSENCE, where over-matching would redden honest work,
so its pattern is anchored and was calibrated empirically (0 hits across
`integration_test/`, including two prose lines a bare `skip:` would have caught;
4/4 on real static skips used as a positive control).
Fixtures 42 → 52. Mutation also caught two silently-unpinned regex branches and
— the sharpest one — that every prior fixture invoked its half of the dispatcher
DIRECTLY, so dropping an entire half from `--check-manifest` left the suite
green.

*Re-verified 2026-08-07:* still open. `DRIVE_LOG_FAILURE_RE`
(`drive-log-lib.sh`, the failure-counter rule) tolerates the `~N` column but
asserts nothing on it, and
nothing in `tooling/e2e/ci/` or `.github/workflows/` asserts `~0` on a drive log.
The declared-skip counts the manifest pins do still reconcile exactly: `haven-core`
reports 21 ignored, `rust_builder` 5, `flutter test` `~22` — all three matching
`scripts/ci/expected_test_skips.txt` row for row.

**A3b — the worst instance of "green means nothing" found so far, and it was
live in `main`.** In CI run 30753193231 `e2e_profile_android` reported SUCCESS
while its `setUpAll` threw. The drive log contains, in order:

```
I/flutter ( 3849): 00:01 +0: (setUpAll) [E]
I/flutter ( 3849):   set_profile_relays_for_test already installed
All tests passed.                          <- the DRIVER
I/flutter ( 3849): 00:01 +1 -1: Some tests failed.   <- the APP
```

and the harness logged `flutter drive attempt 1/3 (rc=0)`.

Mechanism: `package:integration_test`'s binding records per-test results only
for `testWidgets` bodies, so a failure in `setUpAll` / `tearDownAll` never
enters the map `integrationDriver()` inspects — it reports pass and exits 0.
**Anything failing outside a `testWidgets` body was invisible to every
`flutter drive` lane in this repo.** The identical scenario failed correctly on
iOS, which runs under `flutter test -d <udid>`; that platform split is what
exposed it.

Fixed by `tooling/e2e/ci/drive-log-lib.sh`: a shared predicate that reads what
the APP said rather than trusting the exit code, sourced by
`run-single-avd-scenario.sh` (which `run-integration-tests.sh`,
`run-relay-customization.sh` and `run-flake-stress.sh` all delegate to),
`run-m7-background-catchup.sh`, `run-b1-fgs-publish.sh`, and every direct
`flutter drive` runner added since (`run-b3`, `run-b5`, `run-b6`, `run-b8`,
`run-b9`, `run-kp-rotation`). The iOS runner does not need it as an exit-code
backstop but consumes it anyway: `ios-flake-lib.sh` reuses the predicate as one
of the four conditions its retry gate requires.
Self-tested in `repo-guards` with the verbatim run-30753193231 log as the
critical fixture. Verified at adoption that no other Android lane in that run
carried a swallowed failure, so the guard reddened nothing that was honestly
green.

**`--check-wiring` — the meta-check that every runner still reaches that
predicate — was itself satisfiable by prose, fixed 2026-08-17.** It matched the
required call anywhere in the file, so a runner that only *mentioned*
`drive_log_reports_test_failure` inside an `echo` string, or inside a heredoc
body, counted as wired: the check that exists to stop a lane silently unwiring
itself could be passed by a comment about being wired. The heredoc case is the
sharper one — a fixture proves a body can supply a complete fake delegation,
inner-script path and all. Two separable stripping rules now apply, and only one
is safe for both rules: string-stripping cannot be applied to the delegation
rule, because a real delegation's path legitimately lives inside the quotes of
an assignment. Both over-strip in the safe direction, since every rule here is a
positive requirement — a swallowed line fails the check rather than passing it.
Fixtures 40 → 42, each mutation reddening exactly one.

**Lesson worth carrying forward: a green library self-test proved nothing about
the wiring.** Adversarial review found the predicate was being run over the
ACCUMULATED retry log rather than the final attempt's slice
(`run-single-avd-scenario.sh` truncates once before the retry loop and appends
per attempt). A pre-connect stall is retried WITHOUT consulting
`is_connect_flake`, and reporter output provably precedes `CONNECT_MARKER`, so
attempt 1 could legitimately contain `Some tests failed.`, be retried, and
poison a clean attempt 2 — turning honestly-green runs red, i.e. the exact
inverse of the bug being fixed. All 6 library fixtures passed throughout,
because the predicate was correct and only the bytes handed to it were wrong.
The runner's own `--self-test` now covers the wiring (fixtures 5a/5b/5c: the
accumulated log MUST look failing, the scoped slice MUST NOT, and offset 0 MUST
return everything). When adding a guard, test the call site, not just the
predicate.

The predicate itself also gained: ANSI-escape stripping (the reporter colourises
the counter and `[E]`, which would have silently collapsed four signals to one
if `_Reporter(color: false)` upstream ever changed), an end-of-line terminator
for counters truncated mid-line by a timeout kill, tolerance of the `~N` skipped
column, and `All tests skipped.` — because `integrationDriver` reports an EMPTY
results map as all-passed, so a target that declares no `testWidgets` at all was
green in every drive lane.

**A4 — "nothing to scan" was reported as "nothing leaked".** `scan_file` opened
with `[[ -f "${file}" ]] || return 0`, and `main` printed `skipping non-existent
path` before exiting 0 via a `nothing to do` branch. So the crash case — a lane
that died before writing its logs — read as a clean privacy verdict. An
unscannable log is now its own failure class with its own exit code (**3**),
distinct from clean (0) and leaking (1), so triage can tell "we found no
material" from "we found no evidence" without parsing prose.

*Empty counts as absent, deliberately.* `cmd > file &` creates the file at
redirection time, before the command writes a byte, so a lane that dies just
after starting its logcat leaves a zero-byte log while one that dies just before
leaves none — the same crash in two states, decided by scheduling. Failing one
and passing the other would make the verdict on an identical failure a coin
flip.

*Wiring.* The three runners that omitted the scanner
(`run-integration-tests.sh`, `run-relay-customization.sh`,
`run-flake-stress.sh`) are all orchestrators that delegate every drive to
`run-single-avd-scenario.sh`, which does scan. That is not sufficient: the inner
runner scans only if it *reaches* its scan, and it runs under `set -e` from the
moment it starts logcat (plus two earlier `exit 2` argument guards), so a build
/ install / config failure exits before scanning — and the orchestrators then
`cp` those never-scanned logs into a `LOG_DIR` the workflow uploads with 14-day
retention. All three now re-scan. `run-flake-stress.sh` is scoped to its
failing-iteration branch because it preserves logs *only* there; an
unconditional scan would hit an empty `LOG_DIR` and redden every green run.

*Two conflations fixed on the back of the new exit code.* `run-b1-fgs-publish.sh`
and the `e2e-fgs-publish.yml` (deleted) diag step both deleted logs on *any* non-zero
scan. Under rc 3 that would have destroyed the truncated crash artefacts triage
most needs, while labelling them "withheld: secret-leak guard tripped".
Containment now fires on rc 1 only.

`PATTERNS` already covered bech32 (pattern 3, long-standing) and hex / base64
(patterns 5 and 6, added for the FGS lane alongside pattern 7); no extension was
required.

**A5 — both halves of the premise held, and the Flutter half is worse than
"may sit at 0%": three services already do.** Measured from real reports on a
clean tree (`cargo llvm-cov --all-features --lcov`, `flutter test --coverage`):

| Stack | Aggregate | Gate | Slack |
|---|---|---|---|
| haven-core | 90.74% (19419/21400) at pinning; ~91.7% today | 80% | ~2290 → ~2700 lines |
| haven | 64.82% (6944/10712) at pinning; 66.40% (7477/11261) today | 50% | ~1588 → ~1850 lines |

2290 lines is more than any single file in haven-core, so `src/nostr/mls/
manager.rs` (853), `src/nostr/giftwrap.rs` (207) and all of
`src/nostr/encryption/` (126) could go to zero *together* with the gate still
green. Rust's weak points AT PINNING TIME were `src/relay/catchup.rs` **28.50%**
(the same file as the then-open P0-4 single-page defect),
`src/relay/auto_commit.rs` 50.85%, `src/location/nostr.rs` 52.54%,
`src/relay/manager.rs` 71.59%. **Three have since been closed and re-pinned** —
catchup.rs 97.14% (floor 95), auto_commit.rs 100.00% (floor 100), manager.rs
75.64% (floor 73) — which is the ratchet working. `src/location/nostr.rs` (~52%)
is the one still open. The page limit is now covered: P0-4's backward pager and
its bounds are driven end to end by `tests/catchup_sweep_e2e.rs`, including a
window larger than one page and a relay that clamps the `limit`.

Flutter was the literal case the item described (→ shows movement since pinning):

| Path | Coverage |
|---|---|
| `lib/src/services/nostr_relay_preferences_service.dart` | **0.00%** (0/88) — unchanged |
| `lib/src/services/nostr_relay_service.dart` | 0.63% (1/158) → 17.20% (32/186) |
| `lib/src/services/background_location_task.dart` | 1.69% (4/236) → 11.63% (30/258) — the file P0-1 lives in |
| `lib/src/services/nostr_circle_service.dart` | 11.76% (60/510) |
| `lib/src/services/nostr_profile_service.dart` | 23.33% (21/90) |
| `lib/src/services/background_catchup_worker.dart` | 27.71% (23/83) |
| `lib/src/services/nostr_identity_service.dart` | 31.07% (32/103) |
| **`lib/src/services/` (whole layer)** | **48.96%** (1317/2690) → **53.57%** (1584/2957) |

When these floors were pinned, the service layer — every relay connection, every
MLS call, the background publisher — measured 48.96%, *below the 50% threshold
the package passes*, because the widget and provider suites paid for it out of
the shared budget. It has since crossed 53%. At 2957 instrumented lines one point
is ~30 lines, so a single new uncovered file still moves it several points.

The second half held too, and is verified: with `COVERAGE` empty,
`echo " < 80" | bc -l` writes a syntax error to stderr and nothing to stdout,
`(( ))` on the empty string is false, and the job printed
"✅ Coverage % meets threshold 80%" and exited 0. Every way of losing the number
reported success.

*What was built.* `scripts/ci/check_coverage_floors.sh` + the checked-in
manifest `scripts/ci/coverage_floors.txt` — 30 Rust and 24 Flutter paths, each
pinned at `floor(measured) - 2` (or exactly 100 where fully covered), enforced
against the same lcov the aggregates read. The aggregate gates are untouched;
this is additive. The Rust threshold step now validates the parsed value's shape
and runs under `pipefail`.

Three properties make it more than a floor:

* **A ratchet.** Exceeding a floor by ≥5 points fails, naming the number to
  write down. A floor nobody raises silently becomes vacuous — it licenses a
  regression to a level the code left releases ago while still reading as
  protection.
* **100% is pinned exactly.** The margin rule is arithmetically unable to fire
  on a fully covered path (there is no 103%), so `src/nostr/tags.rs` (the
  kind-445 tag allowlist), `src/nostr/mls/welcome.rs` (Rule 3: kind 444 stays
  unsigned), `fresh_secret.dart` (Rule 9) and `live_sync_resubscriber.dart` are
  pinned at 100 and ratchet if pinned lower.
* **A stale entry is a hard failure.** An entry matching no file measures
  nothing, so it can never be below its floor — the skip manifest's lesson
  (`check_no_undeclared_skips.sh` rule 2) applied to coverage. This also covers
  the Dart-specific trap that a lib file no test *imports* is ABSENT from lcov,
  not 0%, and thus invisible to the aggregate in both directions.

One row is still pinned at 0 by arithmetic (`nostr_relay_preferences_service.dart`,
0/88); the other two near-zeros have since ratcheted up
(`background_location_task.dart` to 9, `nostr_relay_service.dart` to 15). That is the
point: the number is now written down in a reviewed file instead of hidden
inside a green aggregate, and the ratchet fires the moment anyone covers 5%.

*Verification.* 31 hermetic self-test fixtures (wired into repo-guards per that
workflow's convention); the guard green against both real reports; **15 mutation
tests** — 5 perturbations of the real lcov (hollowing `mls/manager.rs`, dropping
one line from `welcome.rs`, improving `catchup.rs` to 59%, deleting a pinned
file's record, hollowing `location_sharing_service.dart`) and 10 mutations of
the guard's own logic (inverted comparison, off-by-one boundary, deleted ratchet,
deleted 100% rule, neutered stale check, neutered zero-line check, deleted
empty-manifest check, broken SF extractor, deleted parser-rot guard, ignored
margin override, last-file-wins aggregation, tolerated missing report) — **all
15 killed**. `--list` round-trips to the checked-in floors exactly, margin
overrides included.

*Superseded in part, 2026-08-04.* The floors work above was hardened after a CI
red (run 30964250098) caused by three HAND-EDITED floors sitting 0.06–0.72 points
above their measured values. The manifest is now maintained by two commands and
never by hand: `--lint [--fix]` (the static pin rule, wired at
`repo-guards.yml:462` and in the pre-commit hook) and `--repin <stack> <lcov>`
(raises only, never lowers). The measuring toolchains are pinned in
`scripts/ci/coverage_toolchain.env` (rustc 1.97.1 / Flutter 3.44.8; Flutter
3.50.1 since 2026-12-04), because a coverage percentage's denominator is a
compiler property, not a test property.
The Flutter aggregate moved out of inline `bc` into the shared
`scripts/ci/check_lcov_aggregate.sh` (`coverage.yml:247`); the Rust one is still
inline but shape-validated. One local gate, `scripts/ci/check_coverage.sh`, now
runs every check `coverage.yml` does.

**A7 — the count was right, the diagnosis was one lane short of the damage.**
"5 lanes omit the define" holds exactly for the E2E lanes: `e2e-integration`,
`e2e-background-catchup`, `e2e-relay-customization`, `e2e-profile` (Android job)
and `e2e-flakiness-stress` all built with no `--dart-define=HAVEN_LIVE_SYNC` and
therefore compiled `liveSyncEnabled = true`. Two *non*-lane workflows omit it
too — `build-check.yml` and `release-build.yml`, 7 workflows and 9 build
invocations in all — but those are correct omissions and are now declared as
such rather than fixed (below).

*The axis was never imaginary.* The worry the item implies — that the poll
variants are lying — does not hold. The dedicated poll lanes are the `e2e_android`
/ `e2e_ios` jobs `ci.yml` calls with no `with:`, and both reusable workflows
default `live_sync: false` and *pass that value explicitly* at the build. Poll
coverage of `e2e_combined` is real. What leaked was the mode of the five lanes
that were never about the receive path at all.

*Nor is there a build-vs-drive split to fix.* Android bakes the define at build
and drives a fixed APK (`flutter drive` never re-passes dart-defines); iOS builds
and drives in one `flutter test -d <udid>`. A drive step cannot set the value, so
there is no lane passing it at one and not the other.

*One lane's inherited value was actively wrong, and expensive.*
`e2e-flakiness-stress` inherited `true`, so since the Phase-B flip it has been
running the ten M11 live-sync scenarios inside a budget derived entirely from the
poll path: its header says it mirrors `e2e-android.yml` (deleted), its envelope cites "the
~12-minute `e2e_combined` ceiling", and each iteration gets
`run-single-avd-scenario.sh`'s default 20-minute `DRIVE_TIMEOUT` — against a
suite `e2e-android.yml` (deleted) explicitly widens to `HAVEN_DRIVE_TIMEOUT=28m` under a
45-minute wrapper. Nightly run 30733446211 shows iterations reporting `+15 -1` /
`+14 -2` (the LIVE test count) and failing on `[MapShell] live-sync start error:
... an MLS session is already open on this database (Rule 14)`; the schedule was
red on 8 of the last 12 nights. It is now `false` — the value its own design
document asks for. No coverage moves: the live suite is a required PR gate in its
own right, sized for itself, and stressing the live path does not fit this job
anyway: at the live drive's 28 minutes one iteration's worst case is 47m10s (the
workflow states the sum), so ten are ~472 minutes, and the job cap is already
GitHub's 360-minute ceiling on a hosted job.

*One lane ran two modes at once.* `e2e-profile` built its Android job from Dart's
default (live) and its iOS job from `run-ios-sim-scenario.sh`'s default (poll) —
one lane, one scenario file, two receive paths, neither stated anywhere. Both
halves are green on those values, so both are now written down as-is rather than
unified: flipping iOS to `true` is the production-parity option and is the change
that risks turning a required gate red, so it is left as an owner decision with
the rollback spelled out in the workflow.

*The fix is "no build without an answer", not "pass the define everywhere".*
Every E2E lane now declares its mode in the job `env:` and bakes it at the build.
`build-check.yml` and `release-build.yml` deliberately still pass none — they
build the SHIPPED artifact, whose receive path must come from
`live_sync_provider.dart`'s `defaultValue`, since that const is the documented
one-line M11 §8 rollback lever (pinned by check 14b of
`check_m7_native_wake_guards.sh`). A literal define there would silently outrank
it: a rollback would flip production while CI kept building and blessing the
abandoned path. They declare the *decision* instead, with the token
`HAVEN_LIVE_SYNC-INTENT: production-default`, honoured in those two files only.

*Enforced by* `scripts/ci/check_live_sync_define_declared.sh` (repo-guards, plus
its `--self-test`, 20 fixtures). Check 1 is JOB-scoped, not file-scoped —
`e2e-profile` is why: a file-level check would have let one job declare while its
sibling inherited, which is the defect that shipped. Check 2 pins that the shared
wrappers still FORWARD the define, because a workflow can declare a value that
`build-integration-apks.sh` quietly stops passing, and check 1 would stay green
through it. Comments and `--self-test` invocations are stripped before matching
in both directions, so a job can neither be accused of building because it
mentions a build, nor credited with declaring because it discusses a value.

*Belt and braces at runtime.* EVERY wrapper that compiles the app —
`build-integration-apks.sh`, `run-ios-sim-scenario.sh`, the local-fallback
builds in `run-single-avd-scenario.sh` / `run-m7-background-catchup.sh`,
`scripts/run_e2e_local.sh`, and the per-lane builders added since
(`build-b3-real-gps-apk.sh`, `build-kp-rotation-apk.sh`) — REQUIRES
`HAVEN_LIVE_SYNC` and fail closed on
unset or non-`true`/`false`. The former `:-false` default in the iOS runner was
the last place a caller could decline to answer, and `e2e-profile`'s iOS job was
taking it. `run-single-avd-scenario.sh`'s requirement is scoped to its fallback
branch only, so the CI drive path — which cannot influence a compiled-in define —
is untouched.

**A9 — DONE, and the count in the item was low.** `rust-check.yml` now runs
`cargo clippy --all-targets -- -D warnings` on all three crates (`haven-core`,
`rust_builder`, `tooling/e2e/local-relay`), and the working tree is clean under it. The real figure was **123** findings, not 71: bare
`cargo clippy` selects `--lib`/`--bins` only, so this crate's `#[cfg(test)]`
modules AND its ~29 `tests/*.rs` integration targets (32 today) were never linted.
`--all-targets` also pulls in dev-dependencies, which turns on the `test-utils`
feature — so it lints the `#[cfg(feature = "test-utils")]` lib surface (e.g.
`SessionManager::new_unencrypted`) that bare clippy never compiles either.

The most consequential class among the 123: **24 discarded `#[must_use]`
`StopOutcome`s**. A discarded `TimedOut` reports a drain that did not happen —
the same fail-open shape as the session-teardown bug the `#[must_use]` was
added to catch, sitting unlinted in the tests written to prove it.

**A8 — the wrapper half held; the "caps too low" half was backwards, and the
real defect is its mirror image.**

*The wrapper count was right.* Of the six Android emulator lanes that existed
when the item was written, exactly four ran their drive with no coreutils
`timeout` at all: `e2e-integration`, `e2e-relay-customization`,
`e2e-background-catchup` and `e2e-flakiness-stress`. Only `e2e-android` and
`e2e-profile` had one. A fifth joined since — `e2e-fgs-publish`, created
2026-08-02 — so the count at implementation time was 5 of 7. This matters
because the step cap is not a substitute: on a `reactivecircus/android-emulator-runner`
step it does not reliably reap the action's backgrounded emulator/adb/drive
subtree (recorded in `e2e-android.yml` (deleted) from runs 28056995601 and 28065762568,
where a hang ran the full ~45 min past a 30-minute step cap to the 60-minute job
cap), and a job-cap death SIGKILLs the runner before every `if: failure()` step —
no logcat, no drive log, no relay log. An unbounded drive step routes every hang
to that outcome.

*No step cap sits below worst-case runtime.* Measured from the GitHub Actions
API across the last 45 `ci.yml` runs (successful steps only):

| Lane | n | p50 | p95 | max | step cap |
|---|---|---|---|---|---|
| `e2e-integration` | 31 | 4.3m | 4.8m | 4.9m | 35m |
| `e2e-android` (poll) | 21 | 4.8m | 5.1m | 5.1m | 30m |
| `e2e-android` (live-sync) | 18 | 6.0m | 6.7m | 6.7m | 55m |
| `e2e-background-catchup` | 33 | 5.5m | 6.8m | 7.2m | 40m |
| `e2e-profile` (Android) | 27 | 2.3m | 2.7m | 2.7m | 30m |
| `e2e-relay-customization` | 34 | 5.8m | 6.5m | **25.8m** | 35m |
| `e2e-flakiness-stress` | 8 | 43.7m | 59.4m | 59.4m | 320m |
| `e2e-ios` `e2e_combined` (poll) | 21 | 18.4m | 24.9m | 25.3m | 65m |
| `e2e-profile` (iOS) | 23 | 15.2m | 32.8m | 34.1m | 65m |

Integration's healthy max is **4.9 minutes against a 35-minute cap** — 7x
headroom, not "35m vs ~84m". The ~84m figure is not a runtime at all; it is the
lane's theoretical *inner* budget (7 targets x a 10m per-drive timeout, plus
overhead). So the item inverted its own finding: the problem was never a cap
below the runtime, it was an **aggregate inner budget above the cap**. With
7x10m of inner bounds under a 35m step cap, a degraded run cannot let its own
per-target timeouts play out — GitHub kills the step first, anonymously. The fix
is an aggregate deadline between them, which is what the wrapper now is.

*Three genuine cap defects the item did not name.*

1. **`e2e-integration`'s APK-build step cap was 45 — equal to its job cap.** An
   equal cap can never fire first, so a hung Gradle build died at the job cap
   with no diagnostics: an inoperative bound that reads, in review, exactly like
   a working one. Build measured p95 14.7 / max 15.4m over 27 runs; now 35.
2. **`e2e-relay-customization`'s job cap was the thinnest envelope in the repo.**
   26 successful runs: p95 21m, **max 40m against a 45m cap** — 89% of its own
   cap on a run that went *green*. The 40-minute run is explained by the 25.8m
   step outlier above: one target wedged on cold attach, burned the full 20m
   per-drive default it inherited from `run-single-avd-scenario.sh`, and passed
   on the retry the lane is designed to make. Job cap raised to 60 (1.5x observed
   max; since re-derived from its step caps, see the table below),
   and the per-drive default is now 10m in `run-relay-customization.sh`, matching
   its structural sibling `run-integration-tests.sh` — at 20m that retry could
   not complete inside any deadline that also fits under the job cap.
3. **The `Create AVD snapshot` steps (7 lanes then, 13 today) and the
   `Boot iOS simulator` steps (2 then, 4 today) had no bound of any kind** — not a wrapper, not a step
   cap, not an `emulator-boot-timeout`. A step whose entire job is booting an
   emulator, with nothing bounding the boot, and boot is the most common
   emulator hang. Measured 91-130 s (Android snapshot, 23 runs) and 136-215 s
   (iOS boot, 32 runs); both now capped at 15 min with a 7-minute
   `emulator-boot-timeout` on the Android side. (The Android snapshot steps
   are gone since 2026-11-28, with the AVD cache they filled: with
   `-no-snapshot-save` the cache held no snapshot, only a booted data
   partition whose 6-27 s restore bought back a ~8 s first boot, and it carried
   the end state of whichever main run saved it into every lane.)

*Two lanes that HAD a wrapper had it wired so the inner bound could never fire.*
`e2e-android`'s poll path paired a **20m** `HAVEN_DRIVE_TIMEOUT` with a **16m**
outer wrapper, and `e2e-profile`'s Android drive inherited the same 20m default
under the same 16m wrapper. The outer SIGTERM always landed first, so
`run-single-avd-scenario.sh`'s attributable `flutter drive for X exceeded 20m`
was unreachable and every poll hang surfaced as a bare rc=124. Worse, the
harness's own documented retry budget — `(DRIVE_MAX_ATTEMPTS-1) x
CONNECT_WATCHDOG + DRIVE_TIMEOUT + overhead = 2x5 + 20 + 3 = 33 min` — did not
fit under 16 minutes either, so a run that hit the connect watchdog twice and
then recovered was killed mid-recovery. Both became 12m inner / 26m wrapper
(~~budget 2x5 + 12 + 3 = 25, which fits~~ — **it did not fit, corrected
2026-09-10**: that sum left out the route wait (120 s), the Wi-Fi wait (20 s),
the guard's two probe waits (30 s), 10 s of kill grace and settle per retry and
the drive's 30 s kill-after, i.e. 3m40s against 1 minute of slack, so the true
worst case was 28m40s inside a 26m wrapper before any barrier existed. The
install-broadcast barrier added that day (up to 120 s, for the `app_test.dart`
relaunch hang in CI run 34511084722) makes it 30m40s, and both wrappers became
**31m** with a **40** step cap — then **35m** / **45**, and a 65 job cap,
once the connect-flake retry's restore of the app was counted the same day; see
"CI run 34511084722" below. The job cap has since been re-derived from the sum
of the job's step caps, at `timeout-minutes` in e2e-android.yml (deleted)). Net effect on
a plain hang: it dies at ~13 min **named** instead of at 16 min anonymous.

*What landed.* `tooling/e2e/ci/run-with-deadline.sh` is the shared inner bound —
a coreutils `timeout` plus a banner naming the lane, because a raw `timeout`
that fires prints nothing and reads identically to a dozen other failures. It
distinguishes its own deadline from a command that exited 124 on its own (an
inner per-drive timeout propagating up) by elapsed time, so triage is never sent
to the wrong bound. Every Android lane now runs its drive under it. The iOS
lanes keep `nick-fields/retry`'s `timeout_minutes` — the macos-* runners have no
GNU `timeout` — and were already correctly ordered.

The resulting ladder, verified by the guard on every lane (which now covers 35
emulator/simulator steps and 18 drives; the table lists the lanes that existed at
the time — every lane added since inherits the same shape):

| Lane | per-drive | deadline | step cap | job cap |
|---|---|---|---|---|
| `e2e-android` (poll) | 12m | ~~26m~~ ~~31m~~ **35m** | ~~35~~ ~~40~~ **45** | ~~60~~ ~~65~~ **120** |
| `e2e-android` (live-sync) | 28m | ~~45m~~ ~~47m~~ **51m** | ~~55~~ ~~56~~ **61** | ~~90~~ **135** |
| `e2e-profile` (Android) | 12m | ~~26m~~ ~~31m~~ **35m** | ~~35~~ ~~40~~ **45** | ~~60~~ ~~65~~ **100** |
| `e2e-integration` | 10m | 25m | 35 | ~~45~~ ~~74~~ **90** |
| `e2e-relay-customization` | 10m | 25m | 35 | ~~60~~ **95** |
| `e2e-background-catchup` | 10m | 30m | 40 | ~~60~~ **90** |
| `e2e-fgs-publish` | ~~18m~~ **20m** | ~~25m~~ **28m** | ~~35~~ **38** | ~~70~~ **90** |
| `e2e-flakiness-stress` | 20m | 310m | 320 | ~~330~~ **360** |
| `e2e-ios` `e2e_combined` | 30m x2 / 45m x2 | (retry action) | 65 / 95 | ~~90 / 155~~ **165 / 195** |
| `e2e-ios` bg-mirror | 20m x2 | (retry action) | 45 | ~~90 / 155~~ **165 / 195** |
| `e2e-profile` (iOS) | 30m x2 | (retry action) | 65 | 90 |

The job-cap column moved last: each cap now clears the sum of every step cap its
job can run plus the most its uncapped work has taken (C6 below). Each
workflow's derivation above its job `timeout-minutes` is the source of truth;
this column only records where the ladder ended.

Step caps must CLEAR `deadline + 1m kill grace + 7m emulator boot`, which is the
arithmetic `e2e-android.yml` (deleted) already did by hand; the guard now enforces it as a
strict lower bound rather than leaving it maintained by hand (real caps sit 1-2m
above the sum, e.g. 26+1+7=34 against a 35 cap).

*Kept true by `scripts/ci/check_e2e_step_timeout_ordering.sh`* (repo-guards),
which fails on: a drive step with no inner deadline (C1); an inner budget at or
above the step cap (C2); any step cap at or above its job cap (C3); a per-drive
timeout at or above the deadline that would preempt it (C4); an
emulator/simulator step with no cap or no boot timeout (C5); a job cap below the
sum of its step caps plus its declared uncapped minutes, or a job with no such
declaration (C6 — the rule, the declaration's form and what it cannot verify
are in the guard's header). Both branches of every
`${{ inputs.live_sync && A || B }}` are checked, so a lane cannot be correct in
one variant and broken in the other.

**A10 — the anti-vacuity floor was itself vacuous, FIXED 2026-08-09.** The guard
refused to pass on fewer than 10 emulator/simulator steps or 8 drives. That is
the wrong SHAPE, not merely the wrong number: it was written when the repo had
~11 lanes, and by 35 steps / 18 drives the extractor could have lost two thirds
of them and still cleared it. A floor that does not move with the repo stops
being a floor.

It is now derived FROM the repo, by a different mechanism than the extractor
uses — the extractor parses workflow YAML into per-step records and classifies
them; the check greps the raw files for the marker strings. Two independent
readings of one source, so when the record parser rots the grep still sees the
lane and the mismatch NAMES it. Three layers:

* **an exact count** — `uses:` appears exactly once per step, so the number of
  `reactivecircus/android-emulator-runner` lines *is* the number of emulator
  steps (26 today). Not a floor, an equality.
* **set coverage** — every workflow carrying an emulator/simulator marker must
  contribute at least one counted step, reported by filename.
* **set coverage for drives** — same argument one level down, so a broken
  `is_drive_body()` cannot leave C1/C2/C4 silently asserting nothing.

Full-line comments are stripped first, exactly as the extractor strips them from
step bodies: a commented-out `uses:` line would otherwise read as a lane the
extractor had lost, and a guard that reds on a correct repo gets deleted rather
than fixed. `repo-guards.yml`'s hermetic `--self-test` invocations carry the same
marker strings and are excluded for the same reason.

Six hermetic fixtures (18 cases total, up from 12), and the check was
mutation-tested in both directions: neutering any of the three layers, dropping
either file-set accumulator, or removing the comment stripping is caught by the
self-test ALONE — no real repo needed. Breaking `is_emulator_step`,
`is_simulator_body` or `is_drive_body` against the real tree is caught too, each
naming the lanes that went dark. 12 hermetic fixtures, each a lane shape that
actually occurred here; both it and the wrapper are mutation-tested.

*Not addressed, deliberately.* The iOS poll `e2e_combined` attempt cap (30m) sits
above its measured max (25.3m) but by only ~18%. It has not produced a false red
and widening it cascades into the step and job caps, so it is left as a
watch-item rather than a change without a failure to justify it.


**A6 — the premise held, and the evidence is stronger than the item claimed.**
`e2e-ios.yml:181,211` (deleted) are the two `max_attempts: 2` lines, and neither step (nor
the iOS job of `e2e-profile.yml` (deleted), a **third** retry site the item missed — five sites
today, all narrowed the same way) sets
`retry_on`, so `nick-fields/retry`'s default `any` applied: every non-zero exit
was retried, a genuine assertion failure exactly like a simulator that never
launched.

*Measured, not assumed.* 97 iOS jobs / 156 attempts pulled from `gh api
.../actions/jobs/<id>/logs` (2026-07-13 → 2026-08-03):

| What attempt 1 did | Attempts | Retried? |
|---|---|---|
| Failed fast with reporter output naming the failure | 19 | yes, every one |
| Built, then no test ever STARTED — silence until the attempt timeout, or flutter_tools' own `Error waiting for a debug connection` (the second spelling, measured in run 35690725254) | 8 | yes — 4 then went GREEN |

The 19 include `::error::9 tests passed, 1 failed.` (job 89823392716), the FE-2
member-count `TestFailure` (job 88159861218) and the `set_profile_relays_for_test
already installed` setUpAll throw (job 91511139791, run 30753193231 — the same
failure that exposed A3b on the Android side). No observed green was ever
*produced* by retrying one of those, but nothing prevented it; each also cost a
full ~7-11 min Xcode rebuild.

The 8 are one signature, every time: `Xcode build done. <N>s` followed by
silence. That is the "~10% iOS-simulator launch/attach flake (presents as a HANG,
not a fast fail)" the workflow comments already asserted — now confirmed at ~5%
of attempts, always post-build and always pre-test.

*What was built.* `tooling/e2e/ci/ios-flake-lib.sh` — the iOS twin of
`is_connect_flake`, admitting that ONE signature and nothing else. It requires
four independent things before calling a failure retryable: a marker written by
our own watchdog, evidence the build completed, no trace anywhere that a test
ran (both reporters — CI gets test_core's GitHub reporter, `::group::✅` /
`🎉 N tests passed.`, which shares not one literal with the compact reporter),
and silence from `drive-log-lib.sh`'s independent app-side predicate, reused
rather than reimplemented.

*A log alone cannot tell a stall from a mid-suite kill*, so
`run-ios-sim-scenario.sh` now runs a first-test watchdog: once `Xcode build
done.` appears, the suite has 300 s to say anything (measured build-done → first
reporter line is 32 s median / 53 s p90 / 94 s max over 164 attempts). It kills
and marks a stall instead of letting the outer timeout swallow it anonymously.
It deliberately does not bound the BUILD — a hung build is deterministic, and
retrying it hides it.

*`nick-fields/retry` has no predicate input*, so the refusal lives in the command
it re-runs: a per-scenario verdict file, stamped `unproven` **before** the suite
starts and upgraded to `retryable` only by an attempt that reached classification
and proved the stall. Anything else — a genuine failure, a crash, an
outer-timeout kill, an unparseable verdict — makes attempt 2 exit immediately
with the original code. Fails closed: absence of evidence is not evidence of a
flake, which is A4's lesson pointed the other way.

*Gated by two `--self-test`s in `repo-guards.yml`* (25 predicate + 8 gate + 2
recording fixtures; 7 watchdog fixtures). The watchdog set drives the REAL
watchdog against a stubbed process and then hands its output to the REAL
classifier, so the marker one writes and the marker the other requires cannot
drift apart. Mutation-tested: 16 of 18 mutations are caught, and the 2 survivors
are the deliberately-redundant pair of activity checks inside one loop iteration
— removing BOTH is caught, and no hermetic fixture can separate them.

*Amended 2026-12-11: three wrappers re-rolled their own failures.* The B7
auth-tier, B4 real-GPS and background-publish wrappers delegate their drive to
`run-ios-sim-scenario.sh`, whose gate clears the verdict on a passing drive. A
check the wrapper ran after that drive (B7's tier discrimination, B4's proof
marker, the wire probe's `WIRE_LEAK` — a Rule 10 privacy finding) failed with no
verdict on file, and attempt 2 ran as if attempt 1 never had. Each wrapper now
reads the gate itself (`ios_wrapper_gate`, which never writes the verdict) and
installs an exit trap right after its argument check
(`ios_wrapper_exit_verdict`): a non-zero exit that left no verdict records
`genuine` (or `infrastructure` for rc 3), and one that left a verdict keeps it,
so the admitted stall still retries. A timeout
kills the attempt with SIGTERM, not SIGKILL; each wrapper's TERM trap turns it
into exit 143 (without one, bash runs the exit trap with `$?` = 0), and since
`nick-fields/retry` starts attempt 2 ten seconds later without waiting, the gate
also leaves a running mark that the trap removes: a mark with no verdict is an
attempt that ended unrecorded, and is refused. CI is stricter: a
harness-level failure in these lanes no longer gets a second attempt. The same change adds the simulator checkpoint (`ios-sim-lib.sh`,
failure mode 30 in `docs/E2E_TROUBLESHOOTING.md`), which re-boots a dead
simulator only at a job's first checkpoint.

---

## Workstream B — location reliability

**Nothing in CI exercises real location acquisition.** Every scenario injects
`FakeLocationService`, whose `getLocationStream()` yields one position then
completes (`haven/integration_test/e2e/_lib/fake_location_service.dart:47`), so
stream-lifecycle bugs — the class behind the iOS background regression — are
structurally untestable. Below the Dart `GeolocatorWrapper` mock nothing tests
the platform channel, `AppleSettings`, or the Android FGS.

**Trap that governs every scenario below — found building B1, 2026-08-02.**
`flutter_test` **unmounts the widget tree on a PASSING test**
(`flutter_test/lib/src/binding.dart:1684-1691`,
`runApp(Container(…)) // Unmount any remaining widgets`, guarded only by
`_pendingExceptionDetails == null`). `IntegrationTestWidgetsFlutterBinding` does
not override it. So any scenario that expects app state to survive *past* the
drive is building on sand: the `ProviderScope` is disposed, which fires
`backgroundServiceLifecycleProvider`'s `ref.onDispose(() => fns.stop())` and
**stops the foreground service**, and `_MapShellState.dispose()` removes the
lifecycle observer so a later `adb shell input keyevent HOME` never reaches
`_onPaused()`. Any scenario needing a real pause must deliver it **inside** the
test body — `tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused)`
runs MapShell's genuine `didChangeAppLifecycleState` → `_onPaused()` — and hold
the body open while the assertion window runs. Applies to B1 and to B5–B9.

Second trap, same origin: the FGS's foreground-active gate goes stale after
`2 * kBackgroundRepeatInterval` = 144s. Once the UI is gone the flag ages out and
the FGS publishes happily — **from a fresh process with no foreground session at
all**, which passes a naive oracle while exercising none of the contention. Any
scenario asserting cross-isolate behaviour must prove same-process identity (the
PID column of `logcat -v threadtime` is enough).

| # | Scenario | Mechanism | Est. |
|---|---|---|---|
| B1 | FGS-with-live-foreground (catches P0-1) — **IMPLEMENTED 2026-08-02**, `e2e-fgs-publish` lane. **P0-1 was REPRODUCED on the first run**; green since (CI 31216078806, 2026-08-07) | in-drive lifecycle pause, then: `Initialized (… locationSharing=true)` present (positive Rule-14 oracle, not an absence check), `onStart FAILED` absent, `Published to N/…` N≥1 **parsed and windowed to after the pause**, and publishing PID == handoff PID. Since Phase P2a it also carries the power oracles, read from a 5 s `dumpsys location`/`dumpsys power` sampler stamped into the same logcat: exactly ONE Haven location request while backgrounded, never below `kLocationPublishMinInterval − kBackgroundFixLeadTime`, with the foreground 1 s / 1 m request seen BEFORE the handoff and gone after it; `Haven:publish` never held past `kPublishWakeLockTimeout` and the plugin's permanent lock held throughout; ≥ 2 publishes, consecutive delivery-driven ones ≥ 90 % of that interval floor apart. AP suspension stays out of scope — the emulator never suspends | ~5m |
| B2 | **Background delivery assertion — IMPLEMENTED 2026-08-03.** The premise held exactly; the prescribed *mechanism* was not needed — see below | the lane's cold worker now arms the `ws://` opt-in through a CI-only WorkManager dispatcher that delegates to the production wake body, and `M7_REQUIRE_DECRYPT=1` is set in the workflow | M |
| B3 | Android real GPS — **IMPLEMENTED 2026-08-03**, `e2e-real-gps` lane. **The premise was HALF FALSE: three of the four mechanisms already existed in B1; the missing piece was the ORACLE — see below** | no `locationServiceProvider` override; `pm grant` verified through `dumpsys package`; `adb emu geo fix` on a re-issue loop; and the part nothing else did — a SEPARATE peer decrypts the kind-445 and its coordinates are compared numerically against the injection within 1e-5 | ~10m |
| B4 | iOS real GPS — **IMPLEMENTED 2026-08-03**, `e2e-ios-real-gps` lane. **The premise HELD; two corrections to the ordering and the cadence it implies — see below** | `simctl privacy grant location` + `simctl location set`, in the only order that works (build → install → grant → seed → drive, with `HAVEN_E2E_IOS_SKIP_UNINSTALL=1`), both subcommands probed for support rather than assumed; the drive asserts a peer's decrypted coordinates against the seed within 1e-5 and prints a terminal `[b4] PEER_DECRYPT_MATCH` the shell requires | ~15m |
| B5 | Permission revocation mid-session — **IMPLEMENTED 2026-08-03**, `e2e-permission-revocation` lane. **The premise held, but the item's own mechanism ENDS the session it wants to observe — see below** | `pm revoke` (+ `set-permission-flags user-fixed`), VERIFIED via `dumpsys package`, issued under a backgrounded drive; then a SECOND drive of the same target against the same install, because the revoke kills the app process. Absence is proven off the RELAY: a diff over kind-445-with-`expiration` event ids, polled across a bounded window | ~30m |
| B6 | Location provider toggle — **IMPLEMENTED 2026-08-03**, `e2e-location-provider-toggle` lane. **The item's claim was HALF wrong; the app does NOT surface the disabled state — see below** | `cmd location set-location-enabled false` mid-drive (the drive is backgrounded and toggled underneath, since the subject is one continuous session), then back on | ~25m |
| B7 | iOS WhenInUse vs Always — **IMPLEMENTED 2026-08-03**, `e2e-ios-auth-tier` lane. **The obvious framing of this item was INVERTED — see below** | one drive target run twice on one sim: `simctl privacy grant location-always` then `grant location`; each run reads the tier back through the production `MethodChannel` bridge and asserts the honest per-tier copy + continued background publishing; the shell then requires the two runs to have observed DIFFERENT tiers | ~35m |
| B8 | Clock jump ±6h — **IMPLEMENTED 2026-08-03, RE-SCOPED 2026-08-05**, `e2e-clock-skew` lane. **The premise HELD and the app was defective in both directions — see below** | `adb root` + a pinned `auto_time`, then a shell servo that fulfils `[b8] REQ_CLOCK` requests the drive emits, with an adb read-back per jump; the drive GATES the two skew SIGNALS (typed `DeviceClockRejected`, two-member in-ciphertext corroboration) and RECORDS the delivery cost as evidence. It does **not** assert relay acceptance or peer decrypt: a NIP-40-enforcing strfry refuses both skew directions at ingest, so there is no accepted event to measure | ~30m |
| B9 | Network loss/reconnect — **IMPLEMENTED 2026-08-03**, `e2e-network-reconnect` lane. **The item's MECHANISM does not exist; the premise it stands on HELD — see below** | `cmd connectivity airplane-mode enable` (device-wide, read back through `settings get global airplane_mode_on`) + a host-side iptables REJECT of the relay port for immediacy, both applied under a backgrounded drive; the drive proves the outage with its own in-process WebSocket probe and asserts a PEER location published after the reconnect is DECRYPTED (new coordinates, not presence) | ~25m |

**Lane status 2026-08-07.** All nine lanes are wired into the PR orchestrator
(`ci.yml:168, 180, 192, 220, 234, 249, 261, 274`, plus `e2e-background-catchup.yml:157` (deleted))
and every one was `success` in CI run 31216078806: `e2e_fgs_publish`,
`e2e_background_catchup`, `e2e_real_gps`, `e2e_ios_real_gps`,
`e2e_permission_revocation`, `e2e_location_provider_toggle`, `e2e_ios_auth_tier`,
`e2e_clock_skew`, `e2e_network_reconnect`. Every `--self-test` is invoked from
`repo-guards.yml`; none is orphaned. Several findings below still read as
though B2, B6 and B8 are unproven — that was the 2026-08-03 state.

**Also landed in this workstream: the publish-timestamp correlation fix.**
Parallel multi-circle publishing put one `created_at` on every circle's
kind-445, which a relay reads as "these circles share a member" without
decrypting anything. `haven/lib/src/services/publish_stagger.dart` spaces them
by a CSPRNG gap — `kPublishStaggerMinGap` 2 s (`:72`), `kPublishStaggerMaxGap`
9 s (`:75`), `kPublishStaggerMaxSpread` 30 s (`:78`) — and shuffles per-circle
order. Wired into the foreground path at
`providers/location_sharing_provider.dart:249-256` (which carries the
`NEVER restore Future.wait here` comment) and into the Android **foreground
service** at `services/background_location_task.dart:206, 938, 950, 985, 994` —
`flutter_foreground_task`'s `TaskHandler`, NOT WorkManager. Pinned by
`test/services/publish_stagger_test.dart`, which asserts
`kPublishStaggerMaxSpread < kStreamPositionMaxAge` (`:142`) so the stagger can
never outlive the freshness window it publishes into.

**Two guards this workstream produced, named here so they are findable:**
`scripts/ci/check_no_event_timestamp_cursor_advance.sh` (`repo-guards.yml:349`)
fails the build if any sync-cursor advance is derived from an inbound event's
`created_at`, or if any FFI entry point raises a cursor at all;
`scripts/ci/check_clock_skew_policy_parity.sh` pins the Dart mirrors
`kClockSkewAlertThreshold` 120 s and `kClockSkewTotalLossThreshold` 228 s
(`constants/location.dart`) against `CLOCK_SKEW_ALERT_THRESHOLD_SECS`
/ `TOTAL_LOSS_SKEW_SECS` (`relay/clock_skew.rs`). *(Corrected 2026-09-28: the
total-loss point was 288 s = retention + a 60 s receiver grace; the relay pool
drops at the expiration with no grace, so it is the retention itself, and the
guard now requires Rust to define it as `LOCATION_MESSAGE_RETENTION_SECS`.)* The user-facing
surface for the slow-clock verdict is
`widgets/location/clock_skew_banner.dart`, rendered from
`widgets/map/map_status_banners.dart:82` behind `LocationAccessBanner` so the
two never stack.

**B9 — `adb emu network disable/enable` IS NOT A COMMAND.** The emulator
console's `network` takes exactly four subcommands — `status`, `speed`,
`delay`, `capture` — confirmed against the help strings compiled into the
shipped `qemu-system-x86_64` (`network capture start <file>`,
`'network delay <latency>' allows you to…`, `'network speed <speed>' allows you
to…`; no `disable`/`enable` string exists anywhere in the binary). The only
connectivity kill switch the console offers is `gsm data <state>`, which
reaches the CELLULAR path, while an API-34 `google_apis` AVD routes over its
emulated Wi-Fi — so the item as written would have been a near-no-op that left
the lane green and disconnected nothing. The lane uses
`cmd connectivity airplane-mode enable` with an authoritative
`settings get global airplane_mode_on` read-back (the same "exit code is
worthless" trap `pm grant` has), plus an iptables REJECT of the strfry port on
the runner host — the emulator proxies guest TCP through host sockets under
QEMU SLIRP, the property `setup-network-guard.sh` already documents, so a host
OUTPUT rule reaches the guest connection and kills the socket with an RST
instead of leaving it to a 55 s WebSocket `PING_INTERVAL`.

**The premise itself held, and the recovery machinery is real but layered.**
Three independent mechanisms can restore live receive, spanning two orders of
magnitude:

1. the relay pool's own reconnect. `build_engine_client`
   (`haven-core/src/relay/live_sync/session.rs:64`) builds the client from
   `RelayPoolOptions::default()` / `ClientOptions::default()` and adds every
   relay with a bare `client.add_relay(...)` (`:485`, `:1045`), so each relay
   carries `RelayOptions::default()` — `reconnect: true`,
   `DEFAULT_RETRY_INTERVAL` 10 s adapting to `MAX_RETRY_INTERVAL` 60 s — and
   `post_connection` calls `resubscribe()`,
   which re-sends every stored filter VERBATIM (same subscription id, same
   `since`), so the relay replays whatever landed during the gap.
   `should_resubscribe` returns true after a drop because
   `connected_at > subscribed_at`.
   **Amended 2026-12-15 (owner, option B; L-145): mechanism (1) no longer
   exists as written.** The engine and inbox pools register every relay with
   `RelayOptions::new().reconnect(false)` (`register_live`,
   `live_relay_options`), so a relay's connection task makes one dial and
   exits when that connection ends. The session's repair task re-dials a relay
   whose connection ended, while the session is live, on the crate's step,
   cap and jitter (10 s stepping to 60 s, ±3 s, counted from the relay's last
   connection) and on a fresh relay object, then re-issues its REQs, each from
   the `since` it was last asked; a fresh object
   holds no REQ for `resubscribe()` to replay (`RepairPlane::redial`,
   `docs/MDK_UPSTREAM_TRACKER.md` `T-POOL-RETRY-ORPHAN`);
2. Haven's M8 subscription-health tick (`maintainSubscriptionHealth` →
   `resume_after_background` at the persisted cursor when any relay is
   `Disconnected`), scheduled at +90 s then every 15 min. **Amended
   2026-09-08 (power-efficiency P4): this mechanism is FOREGROUND-ONLY on every
   branch now**, gated both where the timer is armed and where it fires. It used
   to stay armed on iOS with background sharing on — the one branch whose process
   stays executable — and once P4 replaced the standing background subscription
   with one bounded burst per publish tick, a tick landing MID-BURST read a pool
   in the middle of `connect()` as dropped and repaired it through the FOREGROUND
   re-anchor, leaving standing REQs, an open socket and a 96 h `#p` gift-wrap
   replay behind at an instant that is not a publish. So for a backgrounded
   device this list is now two mechanisms plus the burst: on iOS with sharing on
   the burst on each publish tick is the repair (72-168 s, faster than this tick
   was), and on every other pause the engine is stopped and mechanism 3 is what
   brings it back;
3. `MapShell._healLiveSyncIfStopped` → `LiveSyncResubscriber.ensureRunning()`
   — the ONLY thing that restarts an engine `NostrSubscriptionService
   ._onStreamClosed` tore down — on a jittered 90–150 s timer that DOUBLES per
   consecutive failure up to ×8. A heal attempt made while the network is still
   down counts as a failure, so one wasted tick pushes the next out to
   180–300 s.

The lane's recovery budget (330 s) is sized to (3), not (1): a lane budgeted
for the fast path would report a product defect every time the slow path
legitimately ran. Which path a run took is recorded, not asserted
(`[b9] ENGINE_DURING_OUTAGE running=…`), because both are correct outcomes.

**Amended 2026-11-20 (owner decisions N1–N3): a fourth mechanism, the fastest,
and this one IS asserted.** Leaving airplane mode hands Android a new default
network, and an app in front re-dials both live-plane pools 3 s later
(`NetworkChangeReconnector` → `LiveSyncCore::reconnect_after_network_change`,
CLAUDE.md Architecture "Network changes"). The oracle's step 11 reads the Rust
re-dial's own line, `[live_sync] the network changed`, after the drive's
restore cue in the logcat, and requires the peer's location to surface within
30 s of the last such line before it (`b9_redial_verdict`,
`[b9] NETWORK_REDIALED ms=<N>`). A receive that came back with no re-dial
line — through (1) or (3) — is a finding, because only the line says which
path ran; one whose re-dial lines all follow it is an UNPROVEN note (the session's
own re-dial of the dropped relay got there first). The drive holds the session until the change
heard after the restore cue has been re-dialled (`[b9] REDIAL_SETTLED`), since
a settle still pending at the teardown is cancelled without a trace. A missing
hold is its own finding; one that did not settle is a finding in place of the
re-dial verdict only when no re-dial line follows the cue, and a note beside
one, since a later change can outrun the hold after the re-dial was seen. So is an engine down at the end of the outage
(`ENGINE_DURING_OUTAGE running=false`): the session reads not running only
once stopped or its worker died, nothing on a network loss does either while
the app stays in front, and with no session the re-dial proof would be
vacuous. The 330 s budget is unchanged. No lane changes the iOS simulator's network, so the iOS half is
DEFERRED to a physical device.

Two dead things surfaced while verifying the premise, neither load-bearing:
`BACKOFF_MIN_SECS` / `BACKOFF_MAX_SECS`
(`haven-core/src/relay/live_sync/config.rs`) are documented as the "supervisor
reconnect backoff" and are referenced NOWHERE — there is no supervisor-side
reconnect; the pool owns it. And `Monitor::new(64)` is installed on the engine
client with a comment admitting the task that consumes it is still a follow-up,
so reconnect re-anchoring is entirely the pool's `resubscribe()` today.
**Amended 2026-12-15 (L-145): neither is dead now.** The repair task's backoff
reads `BACKOFF_MIN_SECS` / `BACKOFF_MAX_SECS` (`repair.rs`), the radio-off
watch (`run_monitor`) consumes the clients' monitor, and no live pool
reconnects on its own: the session's re-dial (mechanism 1 as amended) owns it.

**Backlog replay is only partially provable from one emulator.** Bob and Alice
share one device, so an outage that stops Alice receiving also stops Bob
publishing. The lane gets as close as that topology allows: Bob's first
post-outage kind-445 is ENCRYPTED while still offline (local MLS work), so its
`created_at` falls inside the blackout, and it is published the instant
connectivity returns. A genuine "peer published while the receiver was
partitioned" proof needs a second, independently-connected publisher — a
`strfry import` of an adb-exported event, or a host-side relay client — and is
left as a follow-up.

**B2 — the premise HELD, verbatim and in production evidence. IMPLEMENTED
2026-08-03.** `M7_REQUIRE_DECRYPT` was read in exactly one place
(`tooling/e2e/ci/run-m7-background-catchup.sh`), defaulted to `0`, and appeared
in no workflow — `grep -rn M7_REQUIRE_DECRYPT .github/` returned nothing. At 0
the lane asserted `bootstrap ok` + `sweep complete:` + `circles>=1`; at 1 it
would additionally require `locations>=1 && relayErrors==0`.

**Turning it on would NOT have passed**, and the last green run says so
outright (CI 30792258968, `e2e_background_catchup`):

```
[phase-a] sweep counters: circles=1 locations=0 relayErrors=1
[phase-a] NOTE: decryption NOT observed in the cold worker …
```

The cause is a HARNESS gap, not a product defect, and that distinction is the
whole finding. `allow_ws_loopback_for_test` is an install-once `OnceLock` with
no on-disk form, so the worker process WorkManager starts after `am kill` never
inherits it; `validate_single_relay_url` then rejected `ws://10.0.2.2:7777`
before a socket was ever opened. The worker never reached the relay — nothing
about background *delivery* had been exercised, in either direction.

**The prescribed mechanism (a data-dir sentinel read at Rust init) was not
needed and was not built.** It would have put a persistent, on-disk lever
capable of relaxing the `wss://`-only transport policy into the app itself,
guarded only by `#[cfg(debug_assertions)]` plus a CI grep. The cheaper and
strictly safer seam was already there: WorkManager resolves ONE callback handle
per app, so a CI-only `@pragma('vm:entry-point')` dispatcher
(`haven/integration_test/e2e/_lib/m7_worker_ci_oneoff.dart`) can arm the opt-in
inside the cold process and then delegate to the production wake body. The only
production change is that `callbackDispatcher`'s task body is now the public
`runBackgroundCatchupWake()` — same reads, same gates, same sweep — so the lane
runs the app's wake and not a lookalike. Nothing test-only entered `haven/lib`,
and `scripts/ci/check_m7_background_delivery_assertion.sh` fails the build if it
ever does.

Two things came out of it beyond the assertion itself:

* **The C1/C2 negative phases were over-determined.** They assert "the gate
  declined the wake AND strfry stayed silent" — but with the opt-in absent, a
  leaked wake could not have reached the relay with every gate wide open. The
  silence proved the harness. The dispatcher now arms the opt-in for all three
  targets and both phases require the armed marker, so the silence proves the
  GATE.
* **`locations>=1` is only an honest decrypt oracle inside the TTL.** Past its
  228 s `expiration` the worker's relay pool drops the seeded event on receipt,
  with no grace, and the sweep reads `locations=0`. Phase A therefore also
  bounds seed→sweep (`M7_DECRYPT_FRESHNESS_S`, default 180 s — 48 s under the
  drop point for the drive's tail past the publish; measured 11–63 s across six
  2026-08 runs) and fails with that reason named, so a slow run is never read as
  a delivery regression. *(Corrected 2026-09-28: this read "the engine
  short-circuits an event past expiration + 60 s to `Stale`" with a 240 s
  default — that screen is deleted (W4), and 240 s was past the real drop point.)*

First observed green 2026-08-05 (CI 30980908814) with `M7_REQUIRE_DECRYPT=1`,
and green on every run since (31075503390, 31216078806).

**B3 — the premise was HALF FALSE, and the half that was missing is the
ORACLE, not the plumbing. IMPLEMENTED 2026-08-03.** Read against the tree, three
of the four mechanisms this item prescribes were ALREADY in the B1 lane
(`run-b1-fgs-publish.sh` + `b1_fgs_live_foreground_test.dart`): it declines the
`locationServiceProvider` override, it `pm grant`s the location permissions, and
it seeds `adb emu geo fix`. Writing B3 as specified would have re-plumbed all
three and added nothing.

What did not exist anywhere in the repo was the ASSERTION:

* **B1's oracle is the foreground service's `[BackgroundTask] Published to N/M`
  logcat marker.** It proves a publish HAPPENED and is silent about WHAT was
  published — a stale cached fix, a zeroed position, and the injected
  coordinates all print the identical line.
* **B1 disposes its peer before the proof window opens**, so nothing in that
  lane is positioned to decrypt anything. Across the whole repo, no lane
  asserted a decrypted COORDINATE: every multi-party scenario injects
  `FakeLocationService`, so the value a peer recovered was always a Dart
  constant that had never touched the OS.

So B3 is not a second GPS lane, it is the value oracle: `adb emu geo fix`
injects a known point, the drive target mounts `HavenApp` with **no** location
override, and a genuinely separate peer decrypts the kind-445 and compares the
recovered coordinates against the injection within **1e-5 degrees**. The markers
carry DELTAS, never coordinates.

*The oracle is deliberately doubled.* The numeric comparison can only live in
the drive target (`expect`), but `flutter drive` exits 0 on a failed suite and
on a suite that ran nothing (`drive-log-lib.sh`, run 30753193231), so the shell
independently requires three completion markers — `[b3] REAL_FIX_OBSERVED`
(the OS delivered the injected fix to the production service),
`[b3] PUBLISHED n=<N>` (**parsed**, not grepped: `n=0` is the publisher
reporting it published to nothing, which a presence check would read as a pass),
and `[b3] PEER_DECRYPT_MATCH`.

*Three traps it is built around.* ~~`adb emu geo fix` is a ONE-SHOT injection
into the goldfish GNSS HAL — it starts no stream and the HAL discards any
requested interval — so the fix is re-issued on a loop for the life of the
drive, or a one-shot `getCurrentPosition()` lands in a gap and times out.~~
**CORRECTED 2026-09-11 — the premise was false, the lane is not.** `adb emu geo
fix` SETS the emulated position, and the emulator then streams it to the guest's
GNSS HAL as NMEA once a second for as long as the platform runs a GNSS session,
whether or not the injection is repeated. CI run 34642726338's FGS-lane capture
shows both halves: the ranchu HAL logged `Gnss:onGnssLocationCb` once a second
inside every GNSS session — 20:44:56–20:45:00, 20:47:40–20:47:44 and
20:49:30–20:49:34, each ending 8 ms before one of Haven's deliveries — minutes
after that lane had stopped its own `geo fix` drip, and the first session drained
~239 NMEA sentences that had been buffered one per second since the seed. So the
injection does not expire and stopping it creates no no-fix condition. B3's
re-issue loop is therefore **REDUNDANT, not wrong** — it retries a console
command that failed to land — and nothing about this lane's behaviour changes;
what changes is what the loop may be read as. It is not a lever: a lane that
needs a no-fix condition makes one at the platform instead
(`run-b1-fgs-publish.sh`'s `arm_no_fix` replaces the `fused` provider with a test
provider nothing ever gives a location to, and reads it back). A REJECTED
`pm grant` still exits 0 (the hard-restricted gate is a bare `return` after a
`Log.e`), so `dumpsys package` is the gate and the drive re-reads the permission
through the plugin as an independent second check. And the `google_apis` AVDs
could resolve geolocator to FUSED while `geo fix` feeds the LocationManager
provider — production already sets `forceLocationManager: true`, so the two
agree, but that flag is where to look first if the lane ever goes dark on a
healthy emulator.

*What was built.* `.github/workflows/e2e-real-gps.yml` (deleted) +
`tooling/e2e/ci/build-b3-real-gps-apk.sh` + `tooling/e2e/ci/run-b3-real-gps.sh`
+ `haven/integration_test/b3_real_gps_test.dart`, with the shell's parsers
pinned by hermetic `--self-test` fixtures in repo-guards.

**B4 — the premise HELD; two corrections to the mechanism the item implies.
IMPLEMENTED 2026-08-03.** Unlike B3, this one was true as written. Every iOS
scenario overrides `locationServiceProvider` with `FakeLocationService`
(`e2e_combined.dart:475` and `:5172`, `e2e_profile_sharing.dart:706`), and
`run-ios-sim-scenario.sh`'s own header says so — "No native location-permission
grant … so CLLocationManager is never touched". On iOS the "GPS fix" was a Dart
constant, and the authorization path, `AppleSettings` and the simulator location
stack ran nowhere in CI.

Two things the item's phrasing gets wrong about HOW, both found while building
it:

* **`simctl privacy grant location` requires the app to be already INSTALLED**
  — it resolves the bundle id against the simulator's installed apps — and the
  resulting grant does **not** survive a `simctl uninstall`, which the shared
  runner performs on entry for its own hermetic reasons. A `flutter test` builds,
  installs, launches and reports in one step, so there is no gap inside it to
  grant in. The only ordering that works is therefore **build → install → grant
  → seed → drive**, with `HAVEN_E2E_IOS_SKIP_UNINSTALL=1` so the shared runner
  cannot erase the grant between the grant and first launch. Every alternative
  rests on a running CLLocationManager observing a live TCC change, which Apple
  documents nowhere.
* **`simctl location set` needs no re-issue loop.** ~~Unlike `adb emu geo fix`
  (B3's one-shot HAL injection), it~~ **CORRECTED 2026-09-11: the contrast with
  B3 was drawn against a premise that is false (see the B3 item above — `geo fix`
  does not expire either). What stands is the property itself:** `simctl location
  set` is persistent DEVICE state: it holds until
  `clear` or shutdown and is not app-scoped, so it survives the re-install the
  delegated `flutter test` performs. One call is correct, and a missing fix
  therefore means the simulator never delivered — never that a seed expired.
  `simctl location` (with `set`) ships from **Xcode 14**, and `simctl privacy`
  from 11.4; both are still PROBED from their own usage text rather than
  assumed, because a lane whose subject is "did the OS deliver a fix" must not
  discover a missing tool as an ambiguous timeout 20 minutes in. If a future
  image lacks it, raise the image — substituting a fake reinstates the exact
  hole this lane closes.

*A guard gap this surfaced, worth more than the lane's own findings.* B4 was
initially **invisible to `scripts/ci/check_live_sync_define_declared.sh`**: that
guard matches build sites through a literal list of wrapper names (`BUILD_RE`),
and `run-b4-ios-real-gps.sh` — which compiles the app, and therefore bakes in the
receive path — was not in it. The lane passed the guard **vacuously** until the
wrapper was added (the same pass added `build-b3-real-gps-apk.sh` and
`run-b7-ios-auth-tier.sh`, which had the identical hole). A guard whose inventory
is a hand-maintained list only covers what someone remembered to list; this is
the recurring failure mode of this document, found for once inside a guard rather
than inside a lane.

*What was built.* `.github/workflows/e2e-ios-real-gps.yml` (deleted) +
`tooling/e2e/ci/run-b4-ios-real-gps.sh` +
`haven/integration_test/b4_ios_real_gps_test.dart`. The seed is a
both-negative South-Pacific point so a sign-dropping regression in the encode
path cannot hide behind it, `(0, 0)` is refused as a seed (it is exactly what a
simulator with no simulated location reports), and the shell requires the
terminal `[b4] PEER_DECRYPT_MATCH` because a drive that exits 0 without reaching
its assertions proves nothing (A3b). 17 hermetic `--self-test` fixtures pin all
of it.

*Scope boundary.* The simulator runs no GNSS hardware and does not suspend a
backgrounded app, so this proves the FOREGROUND acquisition → publish →
peer-decrypt chain against real CoreLocation. Real radio behaviour and real
background suspension stay on the physical-device checklist.

**B7 — the premise was INVERTED, and the app was already right. IMPLEMENTED
2026-08-03.** The natural reading of this item — "background publishing needs
Always, so prove the app neither publishes nor claims to under When-In-Use" —
is false on iOS, and a lane built on it would have asserted a false claim
against correct code:

* A CLLocationManager session started while foregrounded with
  `allowsBackgroundLocationUpdates = true` and the `location` UIBackgroundMode
  declared **keeps delivering under When-In-Use**; the blue status-bar indicator
  is the price. `MapShell._onPaused()`'s iOS branch — selected by
  `MapShell.shouldKeepPublishingWhilePaused(backgroundSharingEnabled, isIOS)`,
  the only branch that may install the burst coordinator — keeps the **coalesced
  publish scheduler** (`LocationPublishSchedulerNotifier`, ONE
  `JitteredScheduler` whose tick publishes every eligible circle) and the motion
  trigger running purely on that predicate: the tier is never consulted,
  deliberately, and `GeolocatorLocationService`'s own `checkPermission`
  reasoning documents why. **Two corrections, 2026-09-09:** there has been no
  *per-circle* scheduler since P5(a) coalesced them (`PUB-COALESCE`), and both
  line citations here had drifted — this entry now cites symbols, which is what
  the rest of this file's newer entries do.
* What "Always" genuinely buys is the receive-only SLC relaunch after iOS
  terminates the app: `HavenSLCHandler.startMonitoring()`
  (`HavenSLCHandler.swift:161`) refuses to arm without `.authorizedAlways` and
  says the path is "purely additive".
* **The copy is already honest in both directions**, and the ARB says so
  explicitly: `@locationSettingsIosLimitedNote`'s description requires that
  While-In-Use never be presented as insufficient for background sharing *and*
  never as loss-free. `locationSettingsIosLimitedNote` renders only under
  When-In-Use; `locationSettingsIosGuidance` only under Always. No honesty
  defect was found. (The separate P0-2 over-claim in `locationSettingsIntro` is
  unrelated and still open.)

So the lane asserts what actually varies: the tier the app READS BACK, the copy
it renders for that tier, and that background publishing continues across a real
`AppLifecycleState.paused` under **both**. Its own worst failure mode is
silent-green — if `simctl privacy grant location-always` no-ops, both runs
observe the same tier and every per-tier branch still passes — so
`run-b7-ios-auth-tier.sh` requires the two runs to have observed *different*
tiers and probes `xcrun simctl help privacy` for the `location-always` service
rather than assuming it. A second silent-green route was found in adversarial
review 2026-08-03 and closed: the tier marker is printed **before the first
assertion**, so a `skip: true`, a `markTestSkipped` or an early `return` left
the discrimination gate satisfied while nothing was proved about the copy or the
background publish. The shell now also requires both terminal proofs —
`[b7] COPY_OK` and `[b7] BACKGROUND_PUBLISH_OK`, **one per tier log** — and says
in its failure message that a rc-0 drive missing them is a body that never ran,
not an assertion that fired (24 hermetic `--self-test` fixtures in repo-guards
pin all of it). Not provable on a hosted runner, and still owner-checklist items:
real background delivery on hardware, an actual SLC or BGTask fire.

**B5 — the premise held, but the mechanism it names ENDS the session it wants
to observe.** The item's claim — that `pm revoke` "reaches the
denied/deniedForever branches the fake can never produce" — is correct about
the gap: those branches
(`geolocator_location_service.dart:410-448`, `:726-727`, `:751-754`) are exercised only by
a mocked `GeolocatorWrapper` in
`haven/test/services/geolocator_location_service_test.dart`, and every E2E
scenario injects `FakeLocationService`, whose `checkPermission()` is a
hardcoded `LocationPermissionStatus.always`
(`e2e/_lib/fake_location_service.dart:58-59`). Three things the item did not
anticipate shaped the lane:

* **`pm revoke` KILLS the app process, so "mid-session" is over the moment it
  lands.** AOSP's `PermissionManagerServiceImpl
  .revokeRuntimePermissionInternal` calls back into
  `PackageManagerService.onPermissionRevoked`, which posts
  `killUid(appId, userId, KILL_APP_REASON_PERMISSIONS_REVOKED)`. On Android,
  revocation is therefore enforced by the **platform**, not by Haven, and
  Haven's own denied branches run only on the NEXT launch. A single-drive lane
  (B6's shape) could only ever have proved "a dead process publishes nothing",
  which is true of every app. Hence TWO drives: ACT 1 holds the live session
  for the revoke, ACT 2 relaunches into the revoked state and is where the
  branches actually execute. ACT 1 does **not** assume the kill — if the
  process survives it measures the tail from the inside — and the kill is
  recorded as evidence, never gated on, so a platform that stops killing does
  not redden the lane.
* **THE STALE-FIX CACHE BYPASSES THE PERMISSION GATE TOO — same root cause as
  B6's first finding, now confirmed on the permission path.**
  `getCurrentLocation()` **returned** the cached `_lastStreamPosition` whenever
  the cached GPS **fix time** was within `kStreamPositionMaxAge` (**168 s**) —
  *before* it consulted `isLocationServiceEnabled()` **and before it consulted
  `checkPermission()`**. Nothing cleared that cache on permission loss:
  `clearCachedPosition()` was called only on logout and on background-sharing
  opt-out (`location_provider.dart:47`). *(Pre-fix offsets deliberately omitted
  — the file has since drifted ~340 lines. Post-fix the gate
  `_ensureAccessOrThrow()` runs at `geolocator_location_service.dart:552`, ahead
  of the cache read at `:572`.)* So wherever the process
  survives losing location access, Haven keeps publishing the user's last known
  position for up to 168 s after the permission is gone. On Android `pm revoke`
  masks this — the cache is process-local and dies with the kill — which is
  exactly why ACT 1 MEASURES it (`MIDSESSION_TAIL tail=<S>`) instead of
  assuming either outcome, and why ACT 2's absence window is sized above 168 s.
  **The reachable variant is `appops`**: `cmd appops set <pkg>
  android:fine_location deny` removes location access WITHOUT killing the
  process, and `checkPermission()` — which reads the permission grant via
  `ContextCompat.checkSelfPermission`, not the app-op — keeps reporting
  granted, so the whole gate is bypassed and the cache runs its full 168 s.
  That variant is NOT in this lane (the item names `pm revoke`, and B6 already
  asserts the same tail on the service-enabled path); it is the honest way to
  observe this one, and belongs in a follow-up.

  **FIXED 2026-08-03.** Both halves, because either alone leaves the hole open.
  *Gated read:* `getCurrentLocation()` now opens with `_ensureAccessOrThrow()`,
  and BOTH shortcuts — the cache read and the `_isIOS && !_foregroundActive`
  `getLastKnownPosition()` branch — moved inside its granted arm, so nothing in
  the method can produce a coordinate before the provider-enabled and
  permission reads have run **on that same call**. `getCurrentLocationFresh()`
  was rewritten onto the same helper (it carried a byte-identical inlined
  gate). *Eager invalidation:* a new `_noteAccessLost` nulls the cache from
  every site that learns access ended — the gate's denial branches, the public
  `isLocationServiceEnabled()` / `checkPermission()` / `requestPermission()`
  readers, and a `StreamTransformer` on `getLocationStream()` catching a stream
  **error or close** (cancellation deliberately fires neither, so a settings
  rebuild does not discard the warm fix the iOS background path needs).

  A per-call gate was chosen over a memoised one deliberately: a TTL re-creates
  the exact hole being closed, and the cost is at worst a doubling of two cheap
  property reads the app already performs several times a minute. Mutation M7
  exists to keep that decision from being quietly reversed.

  The fix also closed an adjacent hole nobody had named: a **direct**
  `deniedForever` from `checkPermission()` was never handled — the old code
  branched only on `denied`, so the hardest denial the OS offers fell through
  to the one-shot, whose failure path then returned `getLastKnownPosition()`.

  9 mutations, 0 survivors. Two matter most: M1 (gate moved back below the
  cache read — the defect verbatim) and M9 (the cache made unusable, i.e.
  "fixing" this by re-breaking the iOS background publish path).

  **The `appops` residual is NOT closed**, and is documented at the call site
  rather than implied away: under `appops` the platform simply stops
  delivering, so exposure is bounded by the fix ageing past 168 s or the stream
  reporting error/close — shortened, not eliminated. Closing it needs an
  `AppOpsManager.unsafeCheckOpNoThrow` channel geolocator does not expose.

  `MIDSESSION_TAIL` consequently changes meaning: it was a measurement, it is
  now a **regression signal** (expected ~0; a tail approaching 168 s means the
  ordering was reverted). The lane's windows were deliberately NOT tightened —
  they bound an ABSENCE, so a generous bound makes the assertion stronger and
  is the only thing that would still catch the regression.
* **The publish path RE-PROMPTS — but, since the fix, only while foregrounded.**
  `_ensureAccessOrThrow()` calls `requestPermission()` when `checkPermission()`
  returns `denied` AND `_foregroundActive` is true
  (`geolocator_location_service.dart:410-425`); backgrounded it logs and fails
  closed without prompting. On Android `checkPermissionStatus` can only ever
  return `denied`, never `deniedForever`, without an Activity round-trip, so a
  FOREGROUND publish tick after a revocation raises the SYSTEM permission dialog
  with no user gesture behind it. A background tick can no longer do so. The lane pins `pm set-permission-flags ...
  user-fixed` to keep ACT 2 deterministic and RECORDS the read-back, so a
  missing flag presents as a named finding rather than a hang; the drive target
  bounds the probe and reports a `TimeoutException` as exactly this.

Two lane-design notes worth propagating. **Absence must be a DIFF over event
ids, never a count**: kind-445 location events carry a NIP-40 `expiration`
(`created_at + 228 s`) and strfry deletes them on its expiry cron, so the total
falls on its own and "count unchanged" proves nothing — and the window must be
POLLED, because an event published early can expire before the window closes.
**The `expiration` tag is also the discriminator** that separates a location
publish from the MLS commits ACT 2's own circle creation legitimately emits on
the same kind. And ACT 2 needs `pm clear`, not because the scenario wants it,
but because the E2E keyring is in-memory and process-scoped
(`useInMemoryKeyringForTest`): a second process mints a new SQLCipher
passphrase and physically cannot open ACT 1's MLS database. `pm clear` resets
runtime permissions, so the revoke is re-applied and re-verified after it.

**B6 — the premise held only halfway, and the other half is a live defect.**
The item asks for a lane that "asserts the app stops publishing and surfaces
the disabled state rather than failing silently". Read against the tree **as
found on 2026-08-03**, Haven did the first and **not** the second. Both halves
were fixed the same day; the findings are kept because the lane was built
against them:

* **Stops publishing — yes, but not immediately.** `getCurrentLocation()`
  served the cached `_lastStreamPosition` whenever the cached GPS **fix time**
  was within `kStreamPositionMaxAge` (= `kLocationPublishMaxInterval`, **168 s**)
  and only *then* consulted `isLocationServiceEnabled()` — the ordering the fix
  reversed (`geolocator_location_service.dart:552` now precedes the cache read
  at `:572`). So for up to 168 s after the
  user switches location off, Haven keeps publishing their last known position.
  No *new* information leaves the device, but the peers' "last seen" freshness
  keeps advancing for nearly three minutes after the user said stop. The lane
  MEASURES that tail (`PUBLISH_STOPPED tail=<S>s`) rather than assuming it, and
  only asserts "stopped" outside it — four consecutive zero-publish cycles.
* **Surfaces the disabled state — NO. It failed silently.** Both listeners of
  `locationStreamProvider` handled it with `next.whenData(...)` (in
  `haven/lib/src/pages/map/map_page.dart` and `map_shell.dart`), which discards
  the `LocationServiceDisabledException` the Android plugin raises from
  `LocationManagerClient.onProviderDisabled`. Both call sites are now gone —
  only the comments recording their removal remain (`map_page.dart:274`,
  `map_shell.dart:865`). The map's only error surface was gated on
  `_obfuscatedLocation == null` — false in every mid-session case, since a fix
  is already on screen. The publish paths swallowed the
  `LocationServiceException` into a `debugPrint` and returned 0. Net effect: **location
  sharing stops, the map keeps showing the last fix, and the user is told
  nothing.** The lane asserted the surfacing anyway and WAS expected red on that
  step — the B1 precedent: the red is the deliverable. It is no longer red; see
  the fix below.

  **FIXED 2026-08-03.** A new `locationAccessProvider`
  (`providers/location_access_provider.dart:180`) owns detection, and a new
  `LocationAccessBanner` (`widgets/map/location_access_banner.dart:137`) renders
  it through `MapStatusBanners` (`widgets/map/map_status_banners.dart:81`),
  which `_MapShellState.build` passes to `MapShell.buildLayers` as
  `statusBanners:` (`map_shell.dart:1570`, positioned at `:216-226`). Both
  `whenData` sites are gone — only the comments recording their removal remain
  (`pages/map/map_page.dart:274`, `map_shell.dart:865`).

  Three design points worth keeping:

  * **The cause is never inferred from the exception type** — it always comes
    from the two platform reads. That is load-bearing on iOS, where a denial
    and a transient GPS failure arrive as the *same* generic
    `PositionUpdateException`; naming the cause from the error would be
    confidently wrong there. Pinned by a test that feeds an error *looking*
    like service-disabled while the platform reports a permission problem, and
    asserts the platform wins. Five states are distinguished
    (service off / denied / permanently denied / both / unknown), and `unknown`
    asserts no cause at all — it is what the honest case degrades to.
  * **Detection cannot key on stream events alone.** An Android mid-stream
    permission loss produces no error and no `done` — just silence — so a 30 s
    silence watchdog is the only thing that catches it. Every trigger (error,
    silence, resume, failed one-shot, retry tap) funnels into one `refresh()`.
  * **The stale marker is cleared, not restyled.** A dot under a "location is
    off" banner asserts exactly the thing that is no longer true. Two knock-ons
    are tested: `showLoadingScrim` treats blocked as *not* loading (otherwise
    clearing the marker drops the map behind an eternal "Loading map…"), and
    the full-screen error is suppressed so the banner is the single surface.
    (Neither full-screen surface exists any more — the map is never covered,
    `docs/LAUNCH_RESPONSIVENESS_PROPOSAL.md` W2.1. The same two rules now sit
    on what replaced them: `MapPage.showLocatingIndicator` and
    `MapPage.showLocationErrorBanner`, both false while access is blocked.)

  12 mutations, 0 survivors — but **M1 initially SURVIVED, and that was a real
  defect in the test**: with the watchdog running, the `AsyncError` assertion
  passed even with the error branch deleted, because the timer quietly did the
  work. The test named after the `whenData` bug was proving nothing about it.
  Fixed by running that case with the watchdog disabled. Worth carrying: a
  redundant recovery path can silently make the test for the primary path
  vacuous.

  Development also surfaced a genuine production bug: a watchdog tick landing
  after teardown threw `Cannot use a Notifier after it was disposed`.

  Seven new ARB keys were needed after all — the existing pair is only the
  service-off title and the calm first-run body, and reusing that body would
  have told a user whose sharing just *stopped* the same thing it tells a user
  who never started.

  **Adversarial review then found eight further defects in that fix; all are
  closed (2026-08-04, 15 further mutations, 0 survivors).** The two that
  mattered:

  * **The banner was occluded and untappable at the bottom sheet's 0.85 snap.**
    It was Stack child #4, the sheet child #5 with an opaque background: on an
    iPhone 13 only ~15.6 of its 208 dp showed and the remedy button was
    unreachable. The fix is ineffective in a common resting state, and — the
    part that matters for CI — **this lane cannot catch it**, because
    `find.text(...).evaluate()` matches occluded widgets. Fixed by reordering
    the Stack; `MapShell.buildLayers` was extracted `@visibleForTesting` so
    `test/pages/map_shell_banner_layering_test.dart` can compose the REAL
    banner over the REAL sheet and assert by hit test, never by finder.
  * **At 200 % text scale the banner ran off-screen and its guard could not
    fire.** 652 dp at 390 wide, 788 at 320. `PositionedDirectional` without
    `bottom:` leaves max height unbounded, so the Column never overflows — it
    silently leaves the viewport, and the test asserting `takeException(), isNull`
    was structurally incapable of failing while pumping at 320×900, taller than
    any phone. Fixed at both ends; the test now pumps 320×568 and asserts the
    button rect is inside the viewport AND hit-testable.

  Also closed: `notDetermined` was classified as a revocation, so the banner
  claimed "Haven no longer has permission… sharing has stopped" — both clauses
  false — while the OS prompt was still on screen (`classify` now takes
  `everGranted`; on iOS `denied` covers `notDetermined`/`restricted` and
  therefore never means revocation, verified in `AuthorizationStatusMapper.m`);
  a dead disclosure fast path documented as load-bearing; an app-ops test that
  set `permission = denied`, which app-ops provably does not do; `refresh()`
  able to permanently disarm the watchdog via a throw outside its try; and the
  watchdog never cancelled on pause.

  **On app-ops the honest answer is that nothing can be surfaced.** The stream
  carries `distanceFilter: 1`, so a stationary device legitimately emits
  nothing for hours; surfacing on silence alone would fire exactly the false
  alarm another test forbids. *(2026-08-30: the filter became toggle-keyed on
  iOS — the background-sharing-ON arm carried `kCLDistanceFilterNone` (`-1`),
  Unit F 2026-08-28 — while the toggle-OFF arm kept 1 m. 2026-09-04, power-plan
  P3: that arrangement is gone. App-ops is an Android concern, and on Android
  the filter is now per-profile — 1 m on the foreground arm, 0 on the
  background-service arm — while iOS has no distance filter in either toggle
  state, because its session belongs to `HavenLocationStreamHandler`, which
  sets `kCLDistanceFilterNone` once in `init` for both accuracy profiles. The
  conclusion is unchanged under every one of those shapes: with a metre-scale
  filter a stationary device emits nothing, and with no filter silence still
  cannot distinguish an app-op denial from a phone that has simply stopped
  producing fixes.)* The test now asserts current behaviour with the
  limitation named, plus an anti-vacuity clause so it cannot pass because
  nothing ran.

  Two more self-caught vacuities worth recording, both the same shape as M1:
  deleting the "a delivered fix proves access works" fast path failed only a
  stream-churn count while the *state* assertion in the test named for it still
  passed (the watchdog did the work); and `stays quiet before the prominent
  disclosure is accepted` was satisfied by a watchdog that never fired, since
  the provider starts `available`.
* **Recovery is split — and the "dead stream" half of this finding was WRONG.**
  Re-enabling the provider restores publishing via the one-shot
  `getCurrentPosition` path (asserted). The claim that the STREAM cannot come
  back does not hold: `geolocator_android-5.0.2`'s `_wrapStream` returns
  `incoming.asBroadcastStream(onCancel: (sub) { sub.cancel();
  _positionStream = null; })`, so the cache **is** cleared when the last
  listener cancels. A full unsubscribe→resubscribe therefore yields a fresh
  native subscription; the corpse is only handed back if you re-subscribe while
  the old subscription is still alive, and `ref.invalidate` gives the right
  ordering. The recovery edge now does exactly that.

  It remains true that `onProviderDisabled` calls `removeUpdates` and that
  `onProviderEnabled` is empty, so nothing re-arms itself *without* a rebuild.

  **The banner deliberately does not depend on any of it.** State is set before
  the invalidate, and the invalidate is best-effort — pinned by a test whose
  fake hands back the same dead stream forever. A banner stuck on screen after
  the user fixed the problem would be worse than the silence it replaced.
  `STREAM_RECOVERED` / `STREAM_DEAD` stays EVIDENCE-only: the rebuild gives it
  a real chance to flip, but it depends on third-party behaviour and should not
  be promoted to an assertion without a run that shows it stable.

**B8 — the premise held, and the app is defective in BOTH skew directions.**
Verified from source before a line of lane was written, because this backlog
has been wrong several times:

* `created_at` is `SystemTime::now()` with no monotonic source and no
  relay-time correction — the MDK peeler stamps the inner app event with
  `now_unix_seconds()` (`transport-nostr-peeler/src/event.rs:180,217`) and
  **binds the outer kind-445 `created_at` to it** (`peeler.rs:169`).
* The 228 s TTL is real and rides the same clock: Haven stamps every circle
  with `message-retention.v1 = LOCATION_MESSAGE_RETENTION_SECS`
  (`haven-core/src/nostr/mls/manager.rs:338-343`,
  `haven-core/src/location/ttl.rs:80`) and the engine derives the NIP-40
  `expiration` as `inner_created_at + retention` for APPLICATION messages only.
* The `since` cursor is real, but — since the P0-5 fix — it is **not
  event-derived**. `run_catchup_all_circles` advances the persisted cursor to
  the fetch WINDOW's own local open time (`catchup::cursor_advance_ms` →
  `cursor::cursor_ms_for_window`); an unapplied event's
  `created_at` may only hold the advance BACK, never raise it
  (`catchup.rs:23-25` states the contract verbatim). `since_for_stream`
  (`cursor.rs:261-276`) re-derives the next REQ floor as
  `cursor − GROUP_RESUBSCRIBE_BUFFER_SECS` (60 s, `cursor.rs:72`), capped to
  `now`. *(As found on 2026-08-03 the cursor did advance to the sender's
  `created_at`; findings 3 and its mirror below are written against that older
  contract and are marked RESOLVED accordingly.)*
* **Nothing in `haven-core` or `haven/lib` compares the device clock against
  any external reference.** The only clock-skew hardening in the tree is the
  reclaim backoff's backward-jump tolerance
  (`background_location_task.dart:154-164`), which is unrelated.

Three consequences follow, and the lane asserts the correct behaviour against
each rather than documenting the current one:

1. **Fast clock ⇒ the device cannot publish at all, silently.** Every event it
   signs carries a future `created_at`, and a spec-conformant relay bounds
   that (`tooling/e2e/strfry.conf:16`, `rejectEventsNewerThanSeconds = 900`;
   the same guard exists in every mainstream relay). `publishLocation` only
   `debugPrint`s the rejection, so location sharing is dead for the session
   with no user-visible signal and no way for the device to find out why.
2. **Slow clock ⇒ every location is born already expired.** `expiration =
   created_at + 228`, both from the skewed clock, so an event published 6 h
   behind carries an expiration ~6 h in the past *at the moment it is written*.
   A NIP-40-honouring relay may drop it, and a correctly-clocked peer's relay
   pool discards it on receipt, with no grace (`nostr-relay-pool`
   `relay/inner.rs:1193`). The publisher still sees a successful OK-ack and
   reports success: the loss is total and indistinguishable from working.
   *(Corrected 2026-09-28: this cited Haven's `process_event` screen with a 60 s
   grace; the screen is deleted (W4) and the pool, which applies none, was
   always the first to drop.)*
3. **A backdated event was below the `since` floor forever — RESOLVED by the
   P0-5 cursor fix.** The cursor then sat at the newest applied `created_at`
   and the next window opened only 60 s below it, so anything minted further
   back was outside **every** subsequent REQ. It is now anchored on the fetch
   window's local open time with unapplied events only holding it BACK, so a
   backdated event is re-fetched rather than stranded — CI-enforced by
   `scripts/ci/check_no_event_timestamp_cursor_advance.sh`
   (`repo-guards.yml:349`).
   The Rule-12 saturation guard does not cover this — the window is never full,
   it simply never contains the event — and the same shape is reachable
   without any clock jump, from a peer whose clock merely runs behind. A
   dropped location ages out; a dropped **commit** on this path strands the
   epoch chain, which is the exact consequence `catchup.rs`'s own doc gives as
   the reason saturation must hold the cursor.

The mirror of (3) was analysis-only in the lane and is **also RESOLVED**: a
*future-dated* peer event would then have advanced the cursor past `now`, after
which `since_for_stream`'s `cap_timestamp_to_now` pins every subsequent floor at
`now` for the duration of the skew — i.e. catch-up degrades to "only what is
published after each fetch". It can no longer happen: `cursor_ms_for_window`
clamps through `cap_timestamp_to_now` (`cursor.rs:231`), and no advance is
derived from an event timestamp at all. The lane could not exercise it in any
case, because strfry refuses the ±6 h write in the first place (finding 1).

*(The 2026-08-03 text named `contiguous_prefix_cursor_ms` as the function
applying no ceiling. No such symbol has ever existed in this repo — it was a
misremembered name, and is recorded here so a future reader does not go looking
for it.)*

**That mirror turned out to be the mild form of a SECURITY defect — see P0-5.**
The cursor is derived from the inbound event's OUTER `created_at`, which is
never authenticated for any outcome, so the "skewed peer" framing above
understates it: any relay observer can supply the timestamp deliberately.

**FIXED 2026-08-03 — the silence, in both directions. Not the delivery.**

*Signals, both from connections Haven already makes* (no NTP, no third-party
time host — that would add a correlatable network fingerprint to a
privacy-first app):

* **Ahead — the relay's `OK false` reason.** The swallow was deeper than this
  item described. `publish_with_retry` had `Ok(_) => last_err =
  RelayError::AllRelaysFailed`, discarding the whole `PublishResult` — every
  relay's stated reason — before the FFI; `NostrRelayService.publishEvent`
  then swallowed it twice more into a generic exception. The reason never
  crossed the boundary at all. Now classified before collapsing, returned as a
  typed `RelayError::DeviceClockRejected { complaint }`, and retries stop when
  every answering relay blamed the clock — re-offering the same signed event
  with the same `created_at` is provably hopeless.
* **Behind — MLS-authenticated peer timestamps.** Deliberately NOT the outer
  `created_at` (see P0-5: it is attacker-writable). The detector consumes
  `DecryptedLocation.timestamp` — the sender's own clock reading from *inside*
  the ciphertext — keyed by the MLS-authenticated member id. An outside
  observer cannot contribute a sample at all, since a forged event never
  decrypts. Samples are keyed by member with only the latest kept, so one
  member cannot supply two; a false alarm needs two colluding CURRENT members,
  who already hold the user's location, and the ceiling on their gain is a
  warning banner. Nothing signed, published or stored ever changes.

Only the positive direction is inferred, and that asymmetry is principled: a
correctly-clocked peer never stamps a future time and every source of delay
pushes the observed offset more negative, so a consistently positive offset
can only be clock disagreement. The negative direction is structurally
unobservable here — the relay pool already dropped anything older than the
retention, so every surviving sample satisfies `offset ≥ −228 s`.

*Threshold* `CLOCK_SKEW_ALERT_THRESHOLD_SECS` = 120 s. *(Re-derived 2026-09-28:
it was `2 × RECEIVER_EXPIRATION_GRACE_SECS`, "60 s is the band the protocol
absorbs by design", against a 288 s total-loss point. Nothing absorbs a
disagreement — the pool judges the expiration with no grace — so the total-loss
point is 228 s and a lag of `d` leaves `228 − d` s of residency.)* Lower bound:
below a 108 s lag the residency still exceeds the median (120 s) publish
interval, so the holes are the jitter's tail. Upper bound: at 228 s a
correctly-clocked peer discards 100 % of this device's locations. And it is
already a real defect at 120: a publisher lagging 120 s has effective residency
108 s, under the 168 s interval ceiling, so most cycles leave a peer who catches
up later a hole — asserted as arithmetic, not prose. Pinned in both directions
on both sides.

*`created_at` is never rewritten.* Correction would need its own analysis —
the TTL, the `since` cursor and the peeler's inner/outer binding all ride that
value.

**Still silent, honestly.** (a) The ahead-direction receive path where no
configured relay bounds `created_at`: inbound events are dropped by the
expiration gate as `StaleReason::AlreadySeen`, a mislabel Haven cannot fix
because `StaleReason` is an upstream `cgka_traits` enum with no `Expired`
variant. (b) The behind direction in an account with exactly one other member
across all circles, since corroboration needs two distinct member ids —
relaxing that would let any single peer's bad clock accuse the user's phone.

**Why the lane WAS red, and was not simply weakened.** As first written, `b8`
asserted that a ±6 h jump leaves *delivery* intact. That is unachievable
without clock correction: `forward-skew-publish` can only be cleared by not
signing a future `created_at`; `backward-skew-retention` / `-receive` follow
mechanically from `expiration = created_at + 228` on the same skewed clock, and
a peer's relay pool drops them on receipt with no local lever
(`nostr-relay-pool` `relay/inner.rs:1193`; the replay-defence grace this cited
is gone with Haven's screen, W4); `backward-skew-catchup` is
a cursor-window property no detection change touches.

A permanently-red lane is worse than no lane — it trains people to ignore it
and cannot detect a regression — so the resolution below re-scoped it rather
than deleting the measurements or relaxing what could still hold. One of the
four supposedly-unachievable properties looked achievable and was KEPT as a
gate: `backward-skew-publish`, on the reasoning that `tooling/e2e/strfry.conf`
sets `rejectEventsOlderThanSeconds = 94608000` (3 years), so a −6 h `created_at`
is accepted and a refusal there would be a real, fixable regression.

> **CORRECTION — 2026-08-05. That premise was wrong, and the gate is now
> narrowed rather than kept whole.** `rejectEventsOlderThanSeconds` is only ONE
> of strfry's two write-time time checks; NIP-40 expiry is a separate ingest
> path with no knob in that config. Haven stamps `expiration = created_at +
> LOCATION_MESSAGE_RETENTION_SECS` with BOTH values taken from the skewed clock,
> so a −6 h event is born ~6 h expired and is refused at ingest — the same
> "cannot publish at all" outcome as `forward-skew-publish`, and with the same
> single lever (clock correction, deferred). CI proved it twice, both times with
> `"invalid: event expired"`: runs 30925179141 and 30964250098. This is the same
> reasoning error the code comment made, and it is why `backward-skew-publish`
> and `forward-skew-publish` were treated asymmetrically when they are
> mechanically symmetric.
>
> `backward-skew-publish` is therefore now **classified, not gated wholesale**:
> a refusal that classifies as `DeviceClockComplaint.behind` (the born-expired
> one) is recorded as EVIDENCE; every other refusal reason — including an
> unrecognised one, which classifies as null — still emits `[b8] FINDING` and
> fails the lane. *(Since W9q-D1 the slow-side publish goes through the
> driver's own send and the classification is the core's typed answer,
> `LocationPublishFfi.clockBehind`; anything else is the FINDING. The Dart
> copy of the phrase tables is gone.)* This keeps the regression-detecting power the decision above
> wanted while removing the part that could never pass. It is a re-scope on new
> evidence, not a relaxation to quiet a red lane; `run-b8-clock-skew.sh:104-105`
> and CLAUDE.md Testing Requirement #5 both forbid the latter.

**OWNER DECISION — TAKEN 2026-08-04: re-scoped to the SIGNALS.** The lane now
gates what the app is actually responsible for and RECORDS what it is not,
using the same evidence-vs-finding split B1, B5, B6 and B9 already use:

* `[b8] FINDING` (**gated**) — a fast clock's relay refusal must reach Dart as
  a typed `RelayError::DeviceClockRejected` rather than collapsed into a
  generic publish failure, and must reach a consumer that raises a verdict; a
  slow clock must be inferred from two distinct MLS-authenticated members'
  in-ciphertext timestamps, and ONE outlying peer must NOT raise it; both
  faults must reach the user saying DIFFERENT things.
* `[b8] EVIDENCE` (**recorded, not gated**) — the delivery each skew direction
  still costs, measured every run — with one caveat added 2026-08-05: because
  a NIP-40-enforcing relay refuses BOTH skew directions at ingest, the
  read-side costs (`backward-skew-retention`, `-receive`, `-catchup`) have no
  accepted event to measure and are reported as a single explicit
  `backward-skew-readside` note stating that they were not measured and why,
  rather than being silently skipped. Re-homing the receiver-expiration gate
  and the cursor-window comparison somewhere they can actually run is open
  work; today they are covered by unit tests only.

This closes the gap the previous paragraph flagged: the detection work was
gated by unit tests only, and is now proven on a device. It is a re-scope, not
a relaxation — the lane asserts strictly more code than it did, and the
delivery cost it stops asserting is the part that provably cannot be fixed
without clock correction (which moves the TTL, the cursor floor and the
peeler's inner/outer binding, and needs its own security analysis). The two
marker classes are parsed by disjoint extractors and `--self-test` fixture (15)
fails if either can be read as the other, so "convert a FINDING to EVIDENCE to
quiet the lane" cannot happen silently.

*Kept true by* `scripts/ci/check_clock_skew_policy_parity.sh` (repo-guards),
which fails if the Rust and Dart thresholds drift apart, or if the Rust
declaration is renamed such that the guard would scan nothing — that last one
being the vacuity case. (The classifier token it also pinned is no longer read
by Dart: the clock verdict crosses the FFI as a typed field.)

*What was built.* `.github/workflows/e2e-clock-skew.yml` (deleted) +
`tooling/e2e/ci/run-b8-clock-skew.sh` + `haven/integration_test/
b8_clock_skew_test.dart`. The drive cannot set the system clock, so it ASKS
(`[b8] REQ_CLOCK <seq> <offset>` on logcat) and the shell answers with a real
`adb shell date` against a rooted emulator; the drive then polls its own wall
clock against a monotonic `Stopwatch` until it observes the discontinuity, so
the rendezvous is an observation and never a blind sleep.

*Two vacuity routes, closed explicitly.* The publisher and the receiver share
one device clock, so jumping it moves both and every comparison stays
self-consistent — the naive version of this scenario proves nothing. The
asymmetry comes from the hermetic strfry (the only clock in the lane that does
not move: it judges the fast-clock publish exactly as a correctly-clocked peer
would) and from TIME (the slow-clock event is minted skewed and read back after
the clock is restored). Separately, `date` exits 0 in cases where it changed
nothing — no root, a re-enabled `auto_time`, a read-only clock — so the oracle
keys on a per-jump **adb read-back**, not on an exit code, and Phase 0 fails
closed if `adb root` or the `auto_time` pin does not take. Both halves are
pinned by `--self-test` fixtures in `repo-guards.yml`, the critical one being a
servo record whose drift equals the full requested magnitude (i.e. the clock
never moved); without it the lane could go green having applied no skew at all.

*State hygiene, fixed in adversarial review 2026-08-03.* Phase 0 pins
`auto_time` / `auto_time_zone` to 0 so NITZ/NTP cannot undo a jump, and the EXIT
trap restored the clock VALUE but not the pin — the only unrestored mutation
among the four state-mutating lanes (B5, B6 and B9 all restore theirs). It
outlives the run, and every Android lane shares one `actions/cache` key over
`~/.android/avd/*`, so a pinned-clock AVD could in principle be published to all
of them. The trap now un-pins both, and a `--self-test` fixture asserts
structurally that every global the script pins to 0 has a matching restore to 1
AND that `cleanup()` actually calls it — an unreferenced restore helper restores
nothing.

*Also noted while deriving this, since FIXED under P0-4:* `strfry.conf` sets
`maxFilterLimit = 500` while the catch-up page limit was 512, so strfry clamped
the REQ to 500 and `fo.events.len() >= 512` could never be true — saturation was
undetectable in CI, and (the larger half of the finding) equally undetectable in
production, where all three default relays run strfry. The page limit is now 500
so our own `limit` is the binding one. Belonged to P0-4, not B8.

Also: make the Phase-B re-arm failure fatal (`run-m7-background-catchup.sh:818-821`
is a non-fatal NOTE), and remove the `|| true` from `strfry_conn_count` /
`strfry_line_count` (`:618-625`) — an unreadable container currently makes the
silence proof pass vacuously as `0 == 0`.

**The `|| true` is the smaller half of that defect — CONFIRMED against a real
artifact 2026-08-02** (run `30734503776`, `e2e-background-catchup` →
`strfry.final.log`). Two findings, both evidence-backed:

* `strfry_conn_count`'s pattern
  (`connection (open|opened|established|accepted)|new connection|client
  connected`) matches **zero** lines of a real strfry log, so the Phase-C1/C2
  "authoritative silence proof" is vacuous even when the container reads fine —
  an **eighth** instance of the recurring failure mode. Note the obvious fix is
  also wrong: `Connect from` matches zero lines too. At `dumpInEvents = false` /
  `dumpInReqs = false` (`tooling/e2e/strfry.conf:72-73`) and default verbosity,
  strfry logs **no** connection, REQ or EVENT lines at all. The whole log for a
  full four-phase lane is **13 lines**: startup banner plus one
  `HTTP request for [/]` healthcheck per minute. A real fix needs
  `dumpInEvents`/`dumpInReqs` enabled for the E2E config, or an LMDB-side
  `strfry scan --count` query — not a better grep.
* `strfry_line_count` therefore grows by ~1 line/minute from healthchecks alone,
  independent of any app behaviour. M7 asserts it is *unchanged* across a ~5s
  settle window, so a healthcheck landing inside that window is a spurious RED
  waiting to happen — and any "activity increased" assertion built on it (the
  B1 lane originally had one) is satisfied by healthcheck noise and can never
  discriminate. Removed from B1 for exactly this reason.

**Spike — DONE 2026-08-01. Verdict: the docs were wrong; the conclusion holds.**
`pm grant ACCESS_BACKGROUND_LOCATION` is expected to SUCCEED on API 30+ for an
`adb install`-ed package. The spike's own premise was also wrong in the opposite
direction: the permission **is** `hardRestricted` in AOSP (same class as SMS /
Call Log, unchanged android11→android15). What makes the grant work is the
installer allowlist — `PackageManagerShellCommand.makeInstallParams()` sets
`INSTALL_ALL_WHITELIST_RESTRICTED_PERMISSIONS` unless `--restrict-permissions`
is passed — so the package is installer-exempt and the gate passes. The real
Android 11 restriction governs `requestPermissions()`/`GrantPermissionsActivity`
(background location cannot be *requested* alongside foreground location); the
old claim inferred a `pm grant` limit from a UI-consent limit, which does not
follow.

Two traps this surfaced, both worth propagating:

* **A rejected `pm grant` still exits 0** — the hard-restricted gate is a bare
  `return` after a `Log.e`. Every grant site in `tooling/e2e/ci/` currently
  trusts the exit code or `|| true`s it. Verify with `dumpsys package`.
* **The permission→app-op sync is asynchronous** (`PermissionPolicyService` posts
  to `FgThread`), so `cmd appops get` must be POLLED for `allow`; a single
  immediate read can still show `foreground` on a grant that landed.

Consequences: it does NOT change B1's design — B1 starts the FGS from a visible
activity, where `foregroundServiceType="location"` carries location access
without this permission. It DOES keep FGS-on-boot testing blocked on holding the
permission, because API 34+ refuses to create a `location` FGS from the
background without it. **Empirically CONFIRMED on an API-34 `google_apis` emulator** by the
`e2e-fgs-publish` probe (CI run 30753193231):

```
android.permission.ACCESS_BACKGROUND_LOCATION: granted=true,
  flags=[ USER_SENSITIVE_WHEN_GRANTED|USER_SENSITIVE_WHEN_DENIED|RESTRICTION_INSTALLER_EXEMPT]
```

`granted=true` carrying `RESTRICTION_INSTALLER_EXEMPT` is exactly the installer-
allowlist mechanism predicted above, and logcat contained no
`Cannot grant hard restricted non-exempt permission`. The claim is settled: the
grant works, and FGS-on-boot testing is unblocked on the permission axis.

(Probe caveat: the `cmd appops get <pkg>` read-back printed nothing for the
location ops — with no prior location access there is no entry to report — so
the app-op half of the probe is uninformative as written and burns its full
30s poll. `dumpsys package` is the authoritative signal and did answer.)

**New, unrelated risk this surfaced for B3/B4:** ~~`adb emu geo fix` is a
one-shot injection into the goldfish GNSS HAL with no stream between injections
(the HAL discards the requested interval), so any real-GPS scenario needs a
re-issue loop.~~ **WITHDRAWN 2026-09-11 — this was never a risk, because the
premise is false.** `adb emu geo fix` SETS the emulated position and the emulator
streams it to the guest at 1 Hz for as long as the platform runs a GNSS session,
whether or not the injection is repeated (CI run 34642726338; derivation on the
B3 item above). No real-GPS scenario NEEDS a re-issue loop to keep a fix
available — the loops B3/B5/B6 run are retries for an injection that failed to
land, and they are harmless where they are. Read nothing else into them: in
particular, stopping such a loop does not create a no-fix condition.
Separately, the AVDs run `google_apis` images where geolocator may resolve to
FUSED location while `geo fix` documents only the LocationManager provider —
`forceLocationManager: true` is the diagnostic lever if the emulator goes dark.

**Out of scope for hosted runners** (keep the manual pre-release checklist):
physical-iPhone BGTask/SLC fire, real jetsam suspension, OEM background killers,
true Doze deferral timing, real GPS radio behaviour.

---

## Workstream C — relay-observer privacy oracle

*As found.* `_assertWirePrivacyInvariants` was a **forbid-list by explicit
design**, scoped to one circle's kind-445 stream: a new kind, a new tag, or an
MDK-introduced field passed silently. (It has since been trimmed to its Rule 2/4
core; the forbid-list half now lives in the scenario's standing watch. Line
citations in this section predate that change — the function now begins at
`e2e_combined.dart:4690`.)

It is also **silently degrading**: application kind-445s carry
`expiration = created_at + 228`, the Android lane's strfry enforces NIP-40 (the
iOS lane's `haven-local-relay` does NOT — it retains every event for the process
lifetime, `tooling/e2e/local-relay/src/main.rs`), and the oracle's `collectN`
runs late in a 720s scenario — so on slow runs the location
events are already evicted and the ephemeral-key and no-`p`-tag checks shrink to
the commit subset while `isNotEmpty` stays satisfied by commits.

| # | Item |
|---|---|
| C1 | **Recording WebSocket proxy** in `tooling/e2e/local-relay` — NDJSON of every frame both directions, with `wire_seq`/`conn_id`. Not in-relay hooks: those see only EVENT and REQ, and strfry vs `LocalRelay` differ. Immune to NIP-40 eviction because it records what was *sent*. Fail open |
| C2 | Meta-floors: journal non-empty; ≥1 event per participant pubkey; sentinel-anchored snapshot so background wakes can't race the read |
| C3 | Closed kind set over de-duplicated lines. Use a **set, never a multiset** — counts are nondeterministic. Kinds 0/5 allowed-but-not-required. 10051 is **forbidden**, not allowed: its only live emit path is a one-shot empty retraction on a pre-Dark-Matter migrating install, which no lane is, and allowing it would loosen a check `e2e_combined.dart:513` already makes (recorded in `wire_allowlist.json` `_disagreements`) |
| C4 | Per-kind `observed ⊆ allowed` **and** `required ⊆ observed` — not exact set equality, which false-reds on absent optional tags. Day-one allow-list is recorded in the audit notes |
| C5.1 | **No ONE publisher sends two 445s with different `h` in the same `created_at` second** — the peeler binds outer to inner timestamp, so a relay learns two circles share a member. Live leak. Asserted per sending connection over `dir == "c2r"`: the journal is multi-tenant (the app, a dozen in-process `SyntheticUser` peers, the harness's own multiplexed sockets), and a journal-wide reading reports two devices coinciding as one device serving two circles — see "First real traffic" below |
| C5.2 | **REQ-filter allow-list** — kind-3 is banned as an event; a multi-author `Filter::authors([...])` would re-create the same social-graph disclosure as a different frame type. Currently ABSENT from the tree (`profile/fetch.rs` uses singular `Filter::author`, one relay per author) and banned by `check_profile_privacy_boundaries.sh:628-644`; the wire allow-list is the regression tripwire, not a live-leak finding |
| C5.3 | 445 tag-names ∈ {`h`}, {`h`,`expiration`} — the MDK-bump tripwire |
| C5.4 | No `g`/`alt` tag on any kind — guards `haven-core/src/nostr/event.rs:203-227`, a live-but-unreachable builder emitting a truncated geohash |
| C5.5 | 1059 tag-set == {`p`} — the MDK-bump tripwire for invitation delivery. Written against `giftwrap::wrap_welcome`, an orphaned `pub` builder stamping a 30-day expiration whose own unit test therefore asserted the OPPOSITE of the shipped wire; that builder was DELETED 2026-08-12 on the P0-5 reasoning, and the expiration-free property is now also asserted host-side against the engine's real wrap (`mls_e2e_security_tests::rm_welcome_gift_wrap_privacy_sweep`) |
| C5.6 | Publish-target containment, keyed on the UPSTREAM (`relay_url`). On the core lanes there are two upstreams, the plain store (7777) and the gated one (7778): the kind-445 pool names only 7777, so a 445 reaching the gated inbox relay fails C5.6 there; every other kind's pool names both, so for those kinds it cannot fail on these lanes. Containment per relay plane (which listen a frame reached) is C8's, which keys on `listen` and is where the core lanes prove it |
| C6 | Canaries: circle display name (high value), petname, coordinates. **Drop locale and timezone** — no wire field can carry a timezone, and locale already has a stronger static gate |
| C8 | **Relay-plane placement**, keyed on `listen`: every client→relay EVENT, REQ filter and NEG-OPEN lands only on a proxy listen whose declared role (inbox, key-package, discovery, profile, location) admits it, a circle's traffic only on its declared routing (`HAVEN_WIRE_ROUTING` declarations, `docs/WIRE_JOURNAL.md`), every role witnessed. Runs on the poll AND live-sync variants (outside C5's gate). Judges ROLE PLACEMENT with no sender (union rules); the per-identity bindings are the Rust layers' |
| C7 | Egress guard. *As found*, it rejected only TCP 80/443 and recorded nothing (it drops them instead since 2026-12-12: "The Android guarded lanes cancelled mid-drive by the runner itself"). Plan: log first (`-j LOG`, publish observed destinations), assert once nightlies show it stable — the logging is done; the host-side assertion stays blocked on attribution, and the assertion is made in the guest on the app's own UID instead, on e2e-android only (see C7's status row below). **Skip the iOS half** — that lane is a macOS runner (`xcode-27`, no iptables), and the in-process hermeticity covers the relay and profile planes only (`setup-network-guard.sh`, "SCOPE") |

**Scope honestly:** a wire transcript is a *send-side* instrument. It says
nothing about a hostile relay withholding, reordering, or forging inbound events
(eclipse, welcome suppression, stale-KeyPackage serving).

### Status 2026-08-10 — WIRED into both lanes; not yet PROVEN on real traffic

C1–C7 are implemented, wired, and green. The contract they share is published at
`docs/WIRE_JOURNAL.md`; `tooling/e2e/wire_allowlist.json` is the day-one
allow-list, linted by both consumers.

| Item | Artefact | Self-test |
|---|---|---|
| C1 | `tooling/e2e/local-relay/src/{proxy,frame,journal,summarize,loopback}.rs`, `bin/wire_proxy.rs` — listens on 7788, forwards to 7777; a non-loopback listen is refused at the bind with no override | `cargo test` in that crate — the suite count is NOT carried here: it read "120" and the tree holds 119 `#[test]`/`#[tokio::test]` functions, 87 of them in the six files this row names and the rest in `config.rs` and `tests/wire_proxy_*.rs`, which is exactly how a prose count of a suite goes stale. The two oracles below carry counts because theirs are PINNED by `MIN_CASES` |
| C2–C4 | `tooling/e2e/ci/check-wire-journal.sh` | **156 fixtures** (152 before the pager's `until` and the slot retraction's `k` were admitted; 128 before the MDK v0.10.4 migration added C-NEG's NIP-77 cases and others), `MIN_CASES` pinned exactly |
| C5.1–C5.11 | `tooling/e2e/ci/check-wire-correlation.sh`; on all four core-flow lanes since 2026-11-28 — the poll variants pass `--c51-precondition-not-asserted` (the app holds one circle at a time on that path — each INV scenario starts from a wiped store — and the two-circles-at-once M11 group is live-sync only; a sequential pair on one surviving socket could meet the floor on some runs, so asserting it would be intermittent), which waives only C5.1's two-circle floor, prints the waiver and drops C5.1 from the banner, while C5.1's collision check and C5.2–C5.11 run in full. C6 runs on Android and iOS, both variants, from the proxy's canary sidecar | **224 fixtures**, `MIN_CASES=224` (pinned exactly; 157 before the MDK v0.10.4 migration) |
| C6 | `haven/integration_test/e2e/_lib/wire_canaries.dart`, CLI `tooling/e2e/ci/check-wire-canaries.dart` | 85 Dart tests (`haven/test/e2e/wire_canaries_test.dart`, counted 2026-09-09); the live-term total is a PER-RUN property printed in that run's own canary manifest, so no fixed figure for it belongs here |
| C7 | `tooling/e2e/ci/setup-network-guard.sh` + `egress-allowlist.txt`. **Observe only**, on every lane that installs it (e2e-android both variants, e2e-profile, e2e-location-provider-toggle, the Android launch gate): TCP 80/443 blocked for every UID as before C7 (dropped, not refused, since 2026-12-12, so the runner's own lease renewal is not cancelled by a refusal), everything else LOGged and permitted, each external flow labelled by class and socket UID, and the report ends with every runner-UID class on no line of the list ("observed, not failing: …"), so the nightlies keep building the evidence base; it fails only when it cannot see (rc 3). **In-guest gate on e2e-android (2026-12), not yet run in CI:** `tooling/e2e/ci/app-egress-gate.sh` arms inside the drive step after the host guard — `adb root`, then guest `iptables`/`ip6tables` counting rules keyed on `--uid-owner` over every app UID (10000–19999) that no package held at arm time, so the app's own UID across flutter drive's reinstalls; a chain of its own jumped to from OUTPUT's head, netd's chains untouched — allowing only `-o lo` and TCP to 10.0.2.2 on the ports of the lane's own `HAVEN_E2E_*` endpoints (no second list). `collect` reads both families' counters once after the drive and removes the rules (ten guest iptables processes at arm, ten at collect); the step "App egress verdict", placed after the wire oracles so a red one skips no later proof (its self-test pins the order), is 0 clean, 1 the app sent packets elsewhere (counts by family and port class, never a destination: Rule 15), 3 the gate could not install, read, balance or attribute its counters (adb root refused, no owner match, a moved jump, a package other than the app on a judged UID, no allowed packet seen at all). Count-only, never REJECT: a refusal changes the product's timing and retries; the host guard keeps its TCP 80/443 block. Not seen: lookups netd makes for the app (the connection that follows a successful one is), UIDs the app delegates to, and a send with no route. Self-test in repo-guards' `harness` job (stubbed adb, every verdict and breakage, the lane's wiring); its first CI run tests the platform assumptions listed in the script's header. **Every other lane is still observe-only.** An enforce mode for e2e-android's poll variant was built and dropped before merging (2026-12): FRAGILE, because the list from ten nightlies (runs 165-174) lacked a class seen in 4 of 17 later runs — the guest's NTP to time.google.com, UDP 123 to 216.239.35.0/28 (runs 46201065355, 46801079459, 46201288814, 46152882063; now a recorded class) — and any image update can add another; and BLIND, because TCP 80/443 and UDP 443 to any address had to be background classes, so the app dialling a production relay over wss/443 was refused at the host and stayed green. From the host the app's sockets are the emulator's (one UID), which is why the in-guest gate above exists (the E2E build passes no Stadia key, so the app requests no map tile: `map_page.dart:767`, `tile_prefetch_service.dart:106`). `install` refuses `HAVEN_EGRESS_MODE` other than `observe`. iOS uninstrumented (no iptables; a `pf` + `pflog0` counterpart is possible but not small) | `--self-test` (repo-guards): the parser's refusals, UID attribution, the closing summary of unlisted classes, the refusal of `HAVEN_EGRESS_MODE=enforce`, the rule set with TCP 80/443 dropped below both LOG rules, the verdict read-back alone and in `install` for each installed family, and a teardown that removes the guard before `runner-cancel-cause.sh` runs, whatever that reader does; `app-egress-gate.sh --self-test` (repo-guards `harness`): the verbatim rule set, a v4 and a v6 violation, every rc-3 breakage, a reinstall under a new UID, the endpoint refusals, the iptables process count, the lane's wiring and step order |
| C8 | judge `tooling/e2e/local-relay/src/planes/` (binary `haven-wire-planes`, built by `start-wire-proxy.sh`), lane wrapper `tooling/e2e/ci/check-wire-planes.sh`; inside the oracle step of e2e-android and e2e-ios, before the `live_sync` gate. Discovery has its own listen there (7792, the `HAVEN_E2E_DISCOVERY_RELAY` override) since 2026-11-28; inbox and key-package still share 7788 (one debug override, `set_default_relays_for_test`, seeds both lists — splitting them needs a separate inbox-seed override in haven-core) and every circle shares 7789 (a one-relay location pool; separating circles needs the scenario to create them on named, different relays) | judge: `cargo test` in that crate (`tests/wire_planes.rs`, `CLI_CASES` pinned); wrapper: `--self-test`, `SELF_TEST_CASES` pinned exactly. The unproxied multi-relay lanes read the same matrix from relay STORES (`integration_test/e2e/_lib/plane_store_check.dart`) |
| — | `scripts/ci/check_wire_proxy_test_only.sh` — the proxy may never be reachable from app code (NEGATIVE half) | green |
| — | `scripts/ci/check_wire_oracle_lane_reachable.sh` — the oracles must be REACHED by a lane (POSITIVE half); link 6 holds C8's `--plane` table to the proxy's routing table and above the `live_sync` gate | **53 fixtures**, `SELF_TEST_CASES=53` pinned by equality (52 before the oversized-harness fixture; 45 before C8; 39 when added 2026-09-09; until then this figure lived only in this cell, so a deleted fixture would still have printed `self-test: OK`) |

**The harness itself carried a flaky test, found 2026-08-17** while verifying
the work above — and found only because a full-crate run happened to be made
under concurrent load. `free_port()` bound `:0`, read the assigned port,
**dropped the listener**, and returned a bare `u16`; from that instant the port
was unowned, so `start_relay()` could lose it and die on `AddrInUse`. Three
copies existed, in binaries cargo schedules concurrently. It is a logic defect,
not a probabilistic one — the helper returned a port it did not hold — and the
first fix that suggests itself is wrong: omitting `.port(...)` hands the job to
`nostr-relay-builder`'s `find_available_port`, which has the identical
bind-drop-report race, memoises the address into a `OnceCell` *before* `run()`
binds, and draws from the whole 1024–65535 range (four of five sampled picks
landed below this host's ephemeral floor, i.e. in the registered range). Fixed
by deleting the shape entirely: the helper now owns the bind, because "we ended
up with a port we actually hold" is only observable there. Bounded at 8
attempts, non-contention errors (`PermissionDenied`, `AddrNotAvailable`)
returned untouched on the first attempt, and exhaustion naming every port that
was taken. Proved deterministically — the interleaving is forced, so it fails
100% pre-fix and passes 100% post-fix, with no sleeps.

**Wiring, 2026-08-10.** Both `e2e-android.yml` (deleted) and `e2e-ios.yml` (deleted) point the app at
the proxy on 7788, mint ONE sentinel token and thread the same string through the
APK build, the drive and the host-side oracles. `e2e_combined.dart` emits the
sentinel from a final `testWidgets` (not `tearDownAll`, whose failures never
reach the map `integrationDriver()` inspects) and plants three canaries with
plant proofs. Android runs all three oracles; iOS runs the journal oracle and C6.

**C5.7/C5.8/C5.9 were added** to carry the Security Rule 2 wire checks that until
now lived only inside `_assertWirePrivacyInvariants`: fresh ephemeral key per
kind-445, no real MLS group id on the wire, no `p` tag on a 445. **The in-drive
assertion is deliberately KEPT, not replaced** — nothing has yet proven the
oracles read real traffic correctly, and porting a check while deleting its only
other implementation leaves a window where neither is proven. Delete it only
after a green journal shows the oracle equivalent firing.

**PARTIALLY TRIMMED 2026-08-11, and the remainder is not deletable yet.** Run
31507917222 is green across all 34 jobs and the Android live-sync lane reports
all nine C5 invariants holding with a non-empty sample each, including the
sidecar-fed C5.8. That discharges the exit condition **for the live-sync lanes
only**: the whole C5 arm is gated on the `live_sync` input in both
`e2e-android.yml` (deleted) and `e2e-ios.yml` (deleted) (C5.1 needs an application kind-445 from two
distinct groups, which only the two-circle live-sync scenario produces), so on
the poll lanes the oracle asserts none of C5.7/C5.8/C5.9. Deleting the in-drive
ephemeral-key and group-id checks would therefore have left Security Rules 2 and
4 unenforced on the wire for half the lanes — a coverage cut disguised as a
de-duplication. They stay, with the gate written into the function's doc comment
so the next reader has the exact, checkable condition rather than a judgement
call.

*2026-11-28:* the poll lanes now run C5 too, with only C5.1's two-circle floor
waived by name, so C5.7/C5.8/C5.9 are asserted on all four core-flow lanes. The
in-drive checks stay until a green run of each poll lane shows those three
firing on real traffic — the same exit condition, now reachable.

What DID come out is the forbidden-KIND half, and not by trusting C3 either. The
kind-443/10051 REQ was a strictly weaker duplicate of a check already in the same
test: the scenario's standing privacy watch opens before Phase 1 and asserts the
same kinds empty at the end of the run. Kinds 3 and 444 moved into that same
watch, which upgrades them from a 3-second REQ at Phase 4 to whole-run coverage
that also spans both leave flows and — because a standing subscription sees an
event at relay-ACCEPT time — cannot be emptied by the NIP-40 eviction this
section already flags as the in-drive oracle's silent-degradation mode. What a
standing watch canNOT see is an event the relay REJECTS: both hermetic relays
verify signatures, so an UNSIGNED bare 444 — the exact shape Rule 3 names —
never reaches a subscriber. Only C3's send-side `_forbidden_by_omission` entry
catches that, so it is not a duplicate of this watch and must not be retired as
one. The bare-444
signature scan folded into that assertion's reason string, where it was always
purely diagnostic: it could only fire in a world where "no bare 444" had already
failed. Net effect on every lane, including `e2e-flakiness-stress.yml` (deleted), which
runs this drive nightly with no recorder in path: strictly more coverage, one
fewer duplicate, two fewer empty-result relay round-trips. C3 forbids the same
four kinds by omission from `wire_allowlist.json` and is ungated, so both
journalled lanes now carry them twice over.

The `p`-tag check also stays, for a weaker reason recorded honestly: C4's
per-kind tag allow-list (445 → `{h, expiration}`) is ungated and catches it on
both lanes — its own self-test fixture is literally a `p` on a 445 — but C4 reads
the journal, and the stress lane has none.

**The MLS group-id channel — LANDED 2026-08-10.** C5.8 needs the real id as
ground truth, and it cannot come from the journal (its absence there IS the
assertion) or from the drive log (uploaded, 14-day retention, and C6's
`--manifest` input). It now travels a device→host control channel:
`["HAVEN_WIRE_MLS_GROUP_ID","<hex>"]` on the same socket as the sentinel, which
the proxy INTERCEPTS — never forwarded, never journalled — appending each
distinct id to a per-instance sidecar the lanes read into `--mls-group-id`.
Interception sits BEFORE `journal.record`, because the journal has no retraction
for a line it already wrote. The ack is emitted only for a value that validated
AND reached the sidecar: an ack meaning merely "I parsed your frame" would let a
lane run C5.8 against a needle set the host never received.

`--exclude-conn` and iOS C5 (gated on `live_sync`) are wired. The
`--mls-group-id-not-asserted` escape hatch remains implemented and fixture-tested
but is **used by no lane**.

**A Rule 4 violation this work introduced, and closed.** The announce was
unconditional, and `e2e-flakiness-stress.yml` (deleted) drives this same scenario straight
at strfry (`ws://10.0.2.2:7777`, no proxy) nightly — so the real MLS group id
would have gone to a relay, 15 s before the missing ack could be noticed. Both
halves now fail closed: `TestRelay.announceMlsGroupId` throws before anything
reaches the socket when `wireRecorderDeclared` is false, and the caller skips.
The gate is the sentinel define, which `check_wire_oracle_lane_reachable.sh`
link 4 already pins as a lane's declaration that a recorder is in path. Pinned by
`haven/test/lints/wire_mls_group_id_announce_sites_test.dart`.

**Closed by the 2026-08-10 review fleet** (three reviewers over the channel;
each finding fixed and mutation-proven):

* **A Rule 4 violation this work introduced.** The announce was unconditional
  and `e2e-flakiness-stress.yml` (deleted) drives the same scenario at strfry with no
  recorder, so the real id would have gone out nightly, 15 s before the missing
  ack could reveal it. Both halves now refuse before anything reaches the
  socket, gated on the sentinel define that CI already pins as a lane's
  declaration that a recorder is in path. The refusal is the FIRST statement —
  it was briefly behind a 15 s writability poll despite gating on a
  compile-time constant.
* **Interception was a PARSER property, not a verb property.** Malformed JSON,
  a non-array, or a Binary frame fell through and was both journalled (whole id
  inside a 200-char `raw_preview`) and forwarded. Now a byte-level gate ahead
  of classification; refused without an ack, because acking an unrecordable
  declaration tells the drive the host holds a value it does not.
* **The artifact ban keyed on LOCATION for a file whose path is caller-chosen.**
  Two reviewers defeated it from opposite directions — the `.log` exemption and
  relocating out of `/tmp`. It now keys on the name shape, with fixtures for
  both bypasses and one proving the `.log` exemption is still load-bearing.
* **Three comments claimed a wide safety margin that does not exist.** OpenMLS
  mints a **16-byte** group id (`openmls/src/group/mod.rs:73`,
  `rng.random_vec(16)`) = 32 hex chars, sitting EXACTLY on all three floors.
  Anyone "tightening" one on the strength of those comments hard-fails every
  lane. All three now say the floor is exact.
* **Dart accepted ids Rust rejects** (no maximum vs a 128-hex cap), so an
  over-long id would transmit, be refused silently, and surface as an ack
  timeout blaming the recorder for a caller bug. Both validators now fail on
  the same inputs.
* **The lanes rebuilt the `default` instance's sidecar filename** while reading
  the journal path from a claim in the same file. A stale sidecar is worse than
  a missing one: C5.8 would scan for a previous plane's ids and report clean.
  The recorder now claims the path and both lanes read it.
* **`_announcedMlsGroupIds > 0` could not catch removing ONE call site** — and
  one is enough, since `_m11AliceCreatesCircle` covers the two-circle scenario
  whose 445s are the only ones satisfying C5.1. A source lint pins the site
  count by equality.
* **The iOS envelope omitted an unbounded release cargo build** from its own
  arithmetic. That step is now bounded and counted (195/130). The envelope has
  been wrong twice in the same direction, so every step in the sum is now
  bounded — which is what makes the sum checkable.
* Smaller: `LC_ALL=C` on the two harness-log greps (repo convention, and the
  sentinel line carries a UTF-8 em-dash amid binary log noise); a rejected
  `--mls-group-id` reported by length instead of echoed into a public job log.

**Raised as open — all four are now CLOSED.** Kept in full rather than deleted,
because each records *why*: two were closed by a route different from the one
first proposed (item 2's re-read was not enough on its own; item 3 was closed as
a deliberate non-fix, with the real defect turning out to be the justification
rather than the missing cap).

1. ~~**`--exclude-conn` names one connection SEGMENT, not one actor.**~~ CLOSED
   2026-08-11 by the fix below: every `TestRelay` now emits the sentinel on
   every socket it opens and re-emits it after each reconnect
   (`TestRelay._declareHarnessSocket`), and both oracles read those declarations
   out of the journal and union them with `--exclude-conn`. The flag is kept as
   an independent liveness check on the recorder chain, not as the only source.
2. ~~**The `Duplicate` ack is issued from an in-memory set**, not re-read from
   the file, so an id acked after an external rotation would be acked but
   absent.~~ **CLOSED — in two stages, and the second was the one that
   mattered.** The ack was first made truthful by deleting the in-memory set and
   re-reading the sidecar per declaration. That still left the recorded residual
   — *an external rotation loses ids that are never re-declared* — and it was
   demonstrated rather than argued: declare two circles, `rm` the sidecar,
   declare a third, and the file holds ONE id while `lost` stays 0 and the notice
   reads "1 distinct id(s)", indistinguishable from a healthy first declaration.
   The drive announces each circle once, so nothing re-declares them. **FIXED
   2026-08-16**: the sink remembers every id an ack promised and puts back any the
   file no longer holds — on each declaration and on the `stats()` read the
   shutdown summary makes, which is the last chance before the lane reads the
   file. The id with a LIVE declaration is exempt, so the re-read that made the
   ack truthful still answers from the file as found; that exemption is
   load-bearing and pinned (dropping it reddens the pre-existing rotation test).
   Restoring can only ADD a needle, so it cannot manufacture a pass.
3. ~~**No cap on distinct declarations** — `seen` is an unbounded `BTreeSet`.
   Loopback-only, so inside the runner's trust boundary.~~ **CLOSED as a
   deliberate non-fix — a cap could only DROP a declaration, and a dropped
   declaration narrows C5.8's needle set while the run stays green, which is
   strictly worse than unbounded growth. The `seen` set is gone anyway with
   item 2's rewrite.** What did need fixing was the justification: "loopback-only"
   held by LANE CONFIGURATION, not by the crate — `HAVEN_WIRE_PROXY_ROUTES` with a
   `0.0.0.0` listen started cleanly, printed "is up on 127.0.0.1", and `ss` showed
   it bound to every interface. **FIXED 2026-08-16**: the crate refuses a
   non-loopback listen with no override, deliberately NOT reachable by
   `HAVEN_WIRE_PROXY_ALLOW_REMOTE` — recording a remote upstream is a choice about
   your own journal; accepting off-host connections is a choice about everyone
   else's.
4. ~~**No lane cross-checks the declared count against the number of circles.**~~
   **CLOSED 2026-08-16**, and it was vacuous in the way that matters: the same
   journal passed rc=0 with the needle set holding both real ids, half of them, or
   one foreign id — the lane's only guard was `mls_count -eq 0`.
   `--expect-mls-group-ids <n>` now holds the lane's independently-derived count
   of what the drive announced against what arrived, and a mismatch EITHER way is
   a META-FLOOR: fewer means a circle went unscanned, more means needles that
   cannot be found. The summary names the cross-check only when it ran.
   *Follow-on defect, found and FIXED 2026-08-17 — it had made the iOS lane fail
   on **every** run since.* The cross-check derived its count by grepping the
   drive log at oracle time, but iOS reuses one fixed `LOG_FILE` and truncates it
   per scenario, and a background-mirror scenario runs between the drive and the
   oracle. So the oracle grepped a log the mirror had already emptied, the count
   came back empty, and the channel verdict fired every time. Android was never
   affected: one scenario, one truncation, no later writer before its oracle. The
   count now travels through `$GITHUB_ENV` from a capture step that runs while
   the log is still the drive's, and the failure text names the two links that
   can actually break instead of inviting the next maintainer to re-add the grep.
   The lesson generalises past this lane: **a check that reads a shared mutable
   artifact at a distance is reading whatever the last writer left**, and its
   fail-closed branch then reports the guarantee as broken rather than the
   plumbing.

**Two more instances of the recurring failure mode, both self-inflicted this
round** (the count above is now 13):

11. The `--mls-group-id-not-asserted` escape hatch shipped WITHOUT a fixture,
    and its first mutation survived — the same defect it was written to repair.
12. The success banner still read "all nine … hold" three lines under an
    advisory saying C5.8 was never scanned. A banner is an assertion: the line
    a reader greps to conclude "green ⇒ the rule held" must never name an
    invariant that did not run.

**Both journal-gated items are now CLOSED 2026-08-11** against run 31507917222
— see "The journal-gated items, closed" below.

### The journal-gated items, closed 2026-08-11

Run **31507917222** (commit `825bdf6`) is green across all 34 jobs, and the
Android live-sync lane's journal is the first real traffic these oracles have
ever read. It is also non-vacuous, which is the part that mattered:

```
wire-correlation: clean — C5.1 … C5.9 all hold, and all nine had a non-empty sample.
C5.8: 12 MLS group id(s) declared from the proxy sidecar (values withheld — Security Rule 4).
wire-journal summary: 30 unique SENT event(s) …; kinds [445,1059,10002,10050,30443]
```

**Kinds 10002 and 10050 → `required: true`.** All four consuming lanes were
checked, not just the one that produced the quote above: iOS 16 events, Android
16, Android live-sync 30, iOS live-sync 30 — every one reports the same kind set.
Without the promotion the `allowed` tag sets for these kinds passed vacuously
over a run that sent neither.

**Their `r`/`relay` tags stay optional, against what the now-deleted `_followups` block instructed.**
The recorded reason for the caveat — that a zero-tag unpublish tombstone would
false-red — turns out not to be reachable: `decide_relay_list`
(`relay/maintenance/relay_list.rs:143`) returns `Suppressed` on an empty relay
list, the heal is the only production publisher of either kind, and the two
zero-tag builders reach Dart as `buildUnpublishRelayList` with no caller in
`haven/lib`. So the false-red is latent, not active — which is an argument FOR
promoting the tags. Declined anyway, on a ground that does not depend on lane
reachability: requiring `r`/`relay` asserts the user's relay URLs MUST be on the
wire, so a user withdrawing them — strictly LESS disclosure — would read as a
regression. That is the wrong direction for a privacy oracle. What it would buy
is a functionality assertion whose failure mode is privacy-benign.

**One new red-lane vector, recorded so the first occurrence is diagnosed and not
"fixed" by demoting the kind.** `decide_relay_list` returns `NoOp` when no relay
responds, and unlike the 30443 tick the relay-list tick has no retry ladder — it
re-arms at 30 min, longer than a run. Several invalidation-driven attempts per
run make this unlikely, but a lane reddening here is a probe hiccup, not a
privacy finding.

**The trim's own non-vacuity hole, closed in the same pass.** The retained Rule
2/4 scan reads its sample with a `collectN` guarded only by `isNotEmpty` — and
commits carry `h` alone while only application messages carry NIP-40
`expiration`. So the exact degradation this section's opening already warned
about (the sample "shrink[ing] to the commit subset while `isNotEmpty` stays
satisfied by commits") could still happen silently, on the poll lanes where
nothing else asserts Rules 2 and 4. The function now also requires at least one
collected 445 to carry an `expiration`, which turns that documented degradation
into a loud failure for one `expect` over a list it already walks.

**Fixture counts** moved 121 → **128** (`MIN_CASES` pinned by equality), all
seven proving the new `required` actually fails when the kind is absent —
mutation-tested in both directions, including that promoting either tag would
false-red a zero-tag unpublish.

 C5.6 is vacuous for every kind whose pool names every upstream of the lane
(on the core lanes, all but kind 445) — the lane must not be read as proving
that containment; C8 proves it per listen.

### First real traffic, 2026-08-11 — C5.1 was measuring the harness, not the app

Run 31461369362 (and the two before it) reddened BOTH live-sync lanes on the
same finding: `C5.1 timestamp correlation: 2 DIFFERENT groups published a
kind-445 at the same created_at`. It reproduced 3/3, and it was not a Haven
defect. The device logs name the two events outright:

```
05:44:37.830 [SyntheticUser:bob]   published location evt=f53009cd…   (group 1e24a149…)
05:44:37.865 [SyntheticUser:carol] published location evt=4ea4dc02…   (group 32051d08…)
```

Two SIMULATED PEERS, 35 ms apart, in M11 scenario (e). Both went out over the
M11 group's `TestRelay` socket, because `SyntheticUser.publishLocation`
publishes through whichever `TestRelay` its scenario holds.

Three faults compounded, and all three are fixed:

1. **The oracle asserted a per-device property over a multi-tenant journal.**
   One E2E process runs the app under test, a dozen in-process peers with their
   own relay clients, and the harness's sockets. "Two circles shared a second"
   over that union is not a statement about Haven — with fifteen devices in a
   twenty-minute window it is a birthday collision, which is why it reproduced.
   C5.1 now partitions by sending CONNECTION, the only publisher boundary the
   journal has.
2. **C5.1 read BOTH directions.** Even excluding the harness socket, the relay
   echoes a peer's 445 to Alice's live-sync subscription, so the same pair
   re-entered the sample inbound. It is now scoped to `dir == "c2r"`, for the
   reason C5.7–C5.9 already were: an inbound frame is the relay's output.
3. **A `TestRelay` is not a device.** It multiplexes several peers onto one
   socket, so even per-connection it would look like one publisher serving two
   circles. Harness sockets now self-declare (open item 1 above).

**The coverage this exposed as missing.** With attribution corrected, the run
had NO sample at all: `[LocationPublish] 0 visible circle(s), 0 accepted` on
every M11 pump, and the pre-M11 scenario has one circle. Nothing in the live-sync
lane ever put the app in two circles *and* made it publish — so C5.1 had never
asserted anything about Haven's decorrelation, in either direction. M11 (e) now
drives the production `locationPublisherProvider` burst after Alice's second
circle exists and asserts it reached both, which is the sample the invariant was
written for. Without it the new per-connection precondition META-FLOORs, which
is the correct verdict for a run that proves nothing.

**Trap for the next instrument.** An oracle that "cannot distinguish the defect
from a coincidence" is not conservative, it is unusable: in a harness that runs
many simulated devices, the coincidence arrives every run and the finding is
noise. Ground truth for attribution has to be designed in — here, a connection
plus a self-declaration — not argued away in a header comment.

**Review-fleet lessons, 2026-08-10** — five reviewers over the wiring round:

* **A success banner is an assertion.** The C5.8 opt-out left the clean line
  still reading "all nine … hold", three lines under an advisory saying C5.8 was
  never scanned. The line a reader greps to conclude "green ⇒ the rule held" must
  never name an invariant that did not run.
* **A precondition must be scoped like the assertion it guards.** C5.7's floor
  was discharged by an identity key seen in EITHER direction while the assertion
  is send-side only, so an inbound peer keypackage satisfied it while the local
  account's key was never in the comparison — a 445 signed by the local identity
  key reported CLEAN.
* **An escape hatch needs its own fixture.** The first banner fix shipped without
  one and survived mutation M6 — the same defect it was repairing.
* **A guard's fixtures are workflow-shaped, and other guards read them.** A new
  guard's heredoc fixtures tripped `check_live_sync_define_declared.sh`. The
  repair over-stripped three ways (comments processed after the awk; unanchored
  `match()` sliding into `<<<` and `1 << shift`) and failed OPEN on a
  receive-path invariant. When stripping is ambiguous, leave it unstripped: a
  false red is seen, an over-strip is a silent green.
* **Set-membership pins leak at the population edge.** `candidates` and `wired`
  derived from the same text meant a lane leaving both simultaneously landed in
  neither, exiting every check silently. The population now reads one call
  deeper, as the link-4 check already did.
* **An exact pin beats slack.** `MIN_CASES` sat 10 below the fixture count on a
  self-refuting rationale (slack "for legitimately-skipped fixtures", one line
  after "every case is unconditional"). Ten cases could be deleted silently.

---

## Workstream D — security-rule enforcement

| Rule | Status | Residual |
|---|---|---|
| 12 backpressure | **COVERED** by P0-4's paging suite (`catchup_sweep_e2e`: a `limit+k` window is drained whole and only then advances; a clamping relay is drained too; an unpageable window holds the cursor and reports `windows_truncated`), plus pure `Pager::step` cases for each bound | Remaining: the convergence-buffer intake cap, which is a different Rule-12 surface from the fetch bound |
| 11 nonce | **COVERED** — `security_rule_gates.rs::rule11_kind_445_nonces_never_repeat_under_one_epoch_key`. Two bursts of 445s asserted to sit in ONE epoch, the second drawn after the `SessionManager` is dropped and reopened on the same MLS database: a nonce source that is per-run-random but deterministic ACROSS restarts repeats its whole sequence under the same `group_event_key` (a restart does not advance the epoch), and no single-session sample can see that. The union must be distinct, no byte position may be constant (fixed prefix), and the sequence may not be monotonic (counter) | Byte-level uniformity is deliberately NOT asserted: at this sample size no distribution test separates a CSPRNG from a biased source, so it buys flakiness and no power. Rule 2 rides the same sample — a fresh ephemeral author per 445, never the identity key |
| 8 no raw errors | **COVERED** — `haven/test/lints/caught_error_interpolation_test.dart` parses every `catch` / `on … catch` clause for the identifier it actually BINDS, then flags interpolation of that identifier outside `debugPrint` and `assert`, exempting only `${e.runtimeType}`. Binding rather than grepping is the point: the repo convention is `catch (e)`, nothing stops `catch (err)`, and a literal `$e` grep dies on the rename. Whole-`lib/` scan, no allowlist, all sites clean | Two anti-vacuity floors: >50 files scanned and >50 bound catch clauses found, so the scan cannot pass by having gone blind |
| 14 single session | **COVERED (static half)** — `check_mls_session_single_owner.sh` (a `repo-guards.yml` step) pins the three-opener set, the `releaseForHandoff` latch and `initialize`'s consultation of it, and now check 3: each opener file must release at least as many SESSION handles as it opens, counted over handle-shaped receivers on a comment-stripped view, so an unrelated `.dispose()` can no longer stand in for a session release | Residual: a count is a FLOOR, not a matching. `nostr_circle_service.dart` releases its one handle on three exit paths (`:282`, `:394`, `:1755`), so two further undisposed opens there would still pass, and the guard states that slack at the check rather than implying a matching. Tracing the handle is out of a grep's reach: the open is a closure result inside `withFreshSecret`. Its fixtures (`--self-test`, five cases, mutation-proved against a receiver-blind counter, an unstripped comment view and a dropped drift branch) run as their own `repo-guards.yml` step beside the guard. Runtime proof is B1. **The Dart lint beside it was crediting a real leak shape, fixed 2026-08-17**: it read the guarded body's END state, which is the state of the path that did NOT throw, so `try { await risky(m); m.dispose(); } on Object catch (_) {}` read as released on every path. A `catch` now MOVES the obligation rather than discharging it — the clause is entered in the state the raise left behind, probed by re-walking the body for throw-site leaks. The best-effort `try { handle.dispose(); } on Object catch (_) {}` idiom is still credited, because its clause is genuinely unreachable. New honest residual in its place: `rethrow` reads as an ordinary statement, so a clause that rethrows while live leaks along its own outward edge unreported unless it also falls out of the function live |
| 5 retention | **COVERED** — `security_rule_gates.rs::rule5_retention_constants_are_pinned` pins `app_message_past_epoch_limit() == 5` **and** `DEFAULT_MAX_PAST_EPOCHS == 5` in both directions (widening keeps stale exporter secrets alive, narrowing drops legitimate offline backlog), plus their mutual agreement — an accept window outrunning the epochs whose keys still exist accepts what it can never decrypt. `rule5_epoch_n_ciphertext_still_decrypts_at_the_window_edge` supplies the positive edge, driven off the pinned bound, against the existing N+6 negative in `mls_e2e_security_tests` | Deliberately **not** an at-rest byte scan: SQLCipher always encrypts and no past-epoch exporter secret is persisted, so that check would be doubly vacuous |
| 3 444 unsigned | **COVERED** — `security_rule_gates.rs::rule3_welcome_rumor_json_carries_no_signature` peels the 1059 by hand (two `nip44::decrypt` layers, asserting the kind-13 seal itself IS signed) rather than through `unwrap_welcome`, whose `UnsignedEvent` serde shape has no `sig` field and would therefore report a signature the sender really put on the wire as absent, then asserts the raw rumor JSON object carries no `"sig"` key | — |
| 13 publish-before-apply | **COVERED** — `publish_before_apply_send_e2e.rs`, two tiers, because the halves fail differently. The production `RelayManager` plane, which publishes only what has no durable record (since the MDK v0.24.0 migration no commit, proposal, Welcome or location: each has one and leaves through the runtime), is driven against in-process relays that ack, answer `OK: false`, accept-and-never-answer, or break the transport, pinning the boolean each yields — the third is the whole rule, since onto the socket is not acked. The fanout driver's three commit-bearing changes (add, remove, relay update) are then crossed with those outcomes, asserting the engine consequence: an epoch, roster or relay list that moved only on an ack, a commit discarded only when its relay proved it refused it, and one that may have landed kept; the founding create, which has no commit to confirm, is never rolled back (`create_never_rolls_back`). *(Rewritten 2026-10-26: this read four ops resolved through a staged reference that Dart confirmed or rolled back; the MDK v0.10.4 migration deleted that path.)* | Residual of 2026-08-12 closed: the shipped send path was Dart calling `confirmPublished` / `publishFailed` directly. The bridge now carries no confirm, rollback or pending ref, `publish_then_resolve` and `resolve_receive_publish_work` are deleted, and the fanout driver is the only way a commit leaves the device (`security_rule_gates.rs::a_fanout_is_the_only_way_a_commit_leaves_the_device`) |
| 6 no key logging | **COVERED** — `check_no_key_logging.sh` (a `repo-guards.yml` step, its `--self-test` fixtures a second one) reads Rust and Dart SOURCE, so it reaches every path, build profile and encoding the runtime scanner cannot: `scan-logs-for-secrets.sh` matches seven secret shapes over captured device logs, and a `Zeroizing<[u8; 32]>` rendered `[171, 205, …]` by a `{:?}` on a path no lane drives is none of them. It analyses ONLY the interpolated placeholders and argument expressions — never the message prose, which is what lets it be aggressive about the word "key" without drowning in `"…key migration deferred: {e}"` — and classifies whole identifiers, so `wire_token()` is not a token and `pubkey` is not a key. String state carries ACROSS lines, so a multi-line literal cannot leak prose into the analysed text. Reviewed sites take an inline `// log-scan-ok:` with a reason, unhoistable to the top of a file. It also pins the `keyring_core` → Off filter on EVERY backend `init_app` installs, and their install ORDER: both are first-call-wins, so a filtered backend installed after FRB's pair silently no-ops | Anti-vacuity floors of 70 Rust / 380 Dart call sites (measured 92 / 479) and ≥2 backends. Blind by construction to a secret bound to a name that says nothing (`canonical`, `buf`); banning `{:?}` outright would ban the redacting `Debug` impls this codebase writes on purpose |
| 7 zeroize | **COVERED** — `check_secret_fields_zeroized.sh` (a `repo-guards.yml` step, its `--self-test` fixtures a second one) flags any raw byte/string field (`[u8; N]`, `Vec<u8>`, `String`, `Box<[u8]>`, `&[u8]`, `&str`) whose name — or whose enclosing STRUCT's name — reads as secret material and which is neither `Zeroizing`-wrapped nor inside a `ZeroizeOnDrop` struct. The struct-name half is load-bearing: `ProfileRelaySalt`'s field is called `bytes`. Composed fields are covered by induction (the inner type is scanned by the same guard) rather than by a type whitelist, which is what rotted the compile-time list — never grown past two entries while the tree reached five secret-bearing types, one of the two dead since Dark Matter | Anti-vacuity floors: ≥110 structs scanned, ≥3 secret-shaped fields found. A secret whose field name says nothing (`ProcessedAvatar.canonical`) stays covered by the RM-Z2 projection witnesses in `zeroization_security.rs`, whose return type is the wrapper — so demoting one is a build error, not a change the scan cannot see |
| 9 Dart secret lifetime | **COVERED 2026-08-16 — held, not ratcheted: the allowlist is EMPTY.** — `haven/test/lints/secret_bytes_scrub_test.dart` walks every `getSecretBytes()` call in `lib/`, follows `await` / parens / the `Uint8List.fromList` repackaging idiom to the local it binds, and requires a `fillRange` on THAT local in the SAME enclosing function; a sibling-method fixture proves it is not a whole-file substring match that would launder an unrelated scrub. Pass-through shapes bind no name and need none: the `withFreshSecret` tear-off (never a `MethodInvocation`), an arrow-closure provider, a direct return, an argument handed straight on | All four sites are scrubbed and `knownOpenViolations` is now `<String>{}`, the same empty steady state `announcement_keys_reachable_test.dart` keeps. **The two `base64Encode` sites were the reason this could not simply be ratcheted shut**: a `fillRange` on the captured local would have satisfied the lint mechanically while leaving the byte buffer live. The encoding moved INSIDE `withFreshSecret`'s callback, which shortens the raw buffer's life to the callback. **It does NOT remove the immutable Dart `String`** — `flutter_secure_storage` accepts only `String` values, so a base64 copy of the nsec still reaches the heap and is collected rather than erased. That is an irreducible residual of the plugin's API, and an earlier version of this entry wrongly described it as closed. Two further residuals were found by review rather than by the lint, and **both are now FIXED (2026-08-17)**: `withFreshSecret` itself copied its input (`Uint8List.fromList`) and scrubbed only the copy, leaving the FFI-owned source live at every call site — two live 32-byte keys per call, one wiped — and neither guard could see it, because the AST lint climbed THROUGH `Uint8List.fromList` and credited a scrub of the wrapper (a self-test named "permits the `Uint8List.fromList` wrapper shape WITH a scrub" had enshrined that as correct), while `identity_secret_scrub_test.dart` matched `fillRange(0, <ident>.length, 0)` with `\w+`, establishing nothing about WHICH buffer was wiped. A new `takeSecretOwnership` returns the FFI buffer itself when it is already a `Uint8List` — so production now mints **zero** copies — and wipes the source before returning when a copy is unavoidable; the wipe happens BEFORE the callback runs, never from the `finally`, because six call sites pass `const []` and an unmodifiable list's `fillRange` throws unconditionally, which from a `finally` would have masked the real exception. The lint now flags the `Uint8List.fromList` shape unconditionally (it has no correct variant: the fetched buffer is an unnamed temporary no `fillRange` can reach), its name key was widened from the single literal `getSecretBytes` — which had left two of seven call sites invisible — and the source-substring check was replaced by behavioural tests. Eight mutations, each reddening exactly one assertion. A **third** site was found one layer down and had been invisible to every guard: `nostr_circle_service.dart` copied the secret again and handed the copy to the FFI unscrubbed, defeating `withFreshSecret` from inside its own callback, on the `createCircle` onboarding path. Deleting the copy was the fix, not scrubbing it — those FFI methods take `List<int>` and flutter_rust_bridge already converts; scrubbing it would have been a live bug, since the buffer is caller-owned and shared across a parallel batch, and a callee-side wipe zeroes it while siblings are still decrypting. The other two took the same helper (`name_circle_page`) and a `try/finally` around a deliberately-shared batch fetch (`invitation_provider`). Each of the four was individually reintroduced, shown to redden the lint by name, and reverted byte-identically. One citation in this document was stale by a line — `name_circle_page.dart:290` was really `:291` — in the prose only; the lint had it right. |
| 1 key separation | **COVERED** — `mls_e2e_security_tests.rs::p3a_leaf_signature_key_differs_from_nostr_identity_key` reads both keys off every leaf through `SessionManager::members()`, the leaf-level source the deleted `get_ratchet_tree_info` walk provided: `Member::credential` carries the leaf SIGNATURE key and `Member::id` the 32-byte x-only account key — `cgka-traits`' doc comment has the two TRANSPOSED, so a reader who trusts it writes the assertion backwards and it still passes. Asserted over Alice's post-create AND Bob's post-welcome view, anchored on the harness's own keypairs so it cannot pass comparing two strangers' keys, with both lengths pinned at 32 so the inequality is a real byte difference and not a truncation artifact. It catches the mutation that reuses the Nostr secret as the MLS signer, which `account-identity-proof.v2` does NOT: the proof binds the account to the leaf, it never requires them to differ | `p3a_key_separation_identity_proof_enforced_and_identity_not_used_for_group_messages` keeps the complementary half no leaf read can give — key separation as observed BY A RELAY |

Also: `haven/rust_builder/clippy.toml` now carries `haven-core`'s `thread_rng`
ban, so the crate that mints both SQLCipher keys (`get_or_create_circle_db_key`,
`get_or_create_tiles_db_key`) sits under the same `disallowed-methods` lint as
the core. *(2026-11-16: rust_builder moved to rand 0.10, where the thread-local
generator is `rand::rng`; its `clippy.toml` bans that path and every `rand::`
free function that draws from it, and the keys come from `SysRng`.)*

### What writing the gates FOUND, 2026-08-12

Enforcing the rules turned up three live defects and one item that was never
actually blocked. Each is recorded in its row above; collected here because the
pattern is the point — an unenforced rule is not a rule that happens to hold, it
is a rule nobody has checked.

**Rule 6 was violated on a shipped platform.** The `keyring_core` → Off log
filter was `#[cfg(target_os = "android")]`-only, while FRB installs an
*unfiltered* `oslog` backend at `Trace` on iOS/macOS — so keyring-core's
`debug!("get secret from entry {:?}", …)` reached the Apple unified log with
nothing dropping it. Scope, stated precisely rather than dramatically: this bites
DEBUG builds, where the mock store's `CredData` derives `Debug` over the raw
secret and `set_max_level(Debug)` is in force. Release sets `Warn` and ships a
store whose credential `Debug` renders specifiers, not secrets. The concrete
exposure was therefore **iOS E2E lanes, whose logs upload as CI artifacts** — not
a shipped-app leak. Filtering one target keyed a confidentiality property to one
platform.

**Rule 3's gate could not have detected a violation.** The pre-existing check was
type-level (`UnsignedEvent`), and `UnsignedEvent` has no `sig` field at all — so
a genuinely signed kind-444 peels into a rumor with the signature silently gone
and the gate stays green. Demonstrated during development against a hand-signed
444; the replacement asserts on the raw rumor JSON object instead, and asserts
the SEAL's signature is present so it cannot pass by decrypting the wrong layer.

**Rule 9's gap was larger and differently shaped than recorded.** The lint found
four unscrubbed `getSecretBytes()` locals, only two of which this document had
named; two sites it *did* name were already fixed. Two of the four
`base64Encode` the bytes into an immutable Dart `String` before handing them to
`flutter_secure_storage`, whose `write` accepts only a `String` — so the
prescribed `fillRange` remedy cannot reach them, and **no relocation of the
encoding ever will.** Moving it inside the callback bounds the *raw buffer's*
lifetime, which is worth doing and is done; the base64 copy is an irreducible
residual that lives until the GC collects it. Both sites previously carried
comments claiming the exposure had been closed, and now state what is and is
not scrubbed.

**The lint that was supposed to catch all of this was itself blind**, found
2026-08-17 while closing the residuals. `withFreshSecret` — the helper every
call site was migrated *to* — copied via `Uint8List.fromList` and scrubbed only
its copy, leaving the FFI-owned source live under no name any `fillRange` could
reach: two live 32-byte keys per call, one wiped. The AST lint climbed *through*
`Uint8List.fromList` and credited a scrub of the wrapper, and a self-test named
"permits the `Uint8List.fromList` wrapper shape WITH a scrub" enshrined that as
correct. Its companion source-scan matched `fillRange(0, <ident>.length, 0)`
with `\w+`, so it never established *which* buffer was wiped and would have
passed on a decoy. Both are fixed and mutation-proved; the shape is now flagged
unconditionally, because it has no correct variant.

**Rule 1 was never blocked.** This document recorded it as waiting on "an MDK API
exposing the leaf signature key". `SessionManager::members()` has been `pub` the
whole time, and P0-3 had already added a direct `openmls` dependency, so the
premise was stale in both of its parts. The trap that kept it looking blocked is
worth carrying: **`cgka-traits`' own doc comment on `Member` has `id` and
`credential` transposed** relative to every construction site in the engine. A
reader who trusts the doc writes the assertion backwards — and it still passes,
because both values are 32 bytes and differ. Only reading the construction sites
gets it right.

**Two traps for the next round of gate-writing.** A guard's *ordering* assumption
needs its own fixture: the Apple fix rests entirely on first-call-wins, and the
first version of its guard would have stayed green with `setup_default_user_utils`
moved above the backend installs — i.e. green while the leak was re-opened. And a
sample drawn inside one process cannot see a source that is per-run-random but
**deterministic across restarts**: the first nonce gate passed all three of its
assertions against a splitmix sequence keyed on burst index, which is exactly the
repeat-under-a-fixed-key shape Rule 11 exists to forbid. Both were caught by
review, not by the suite.

---

## Workstream E — self-confirming doc↔code↔CI agreement

**Status 2026-08-17: E1–E4 are BUILT and enforcing; E5 is the only part not
done.** `docs/privacy/privacy_invariants.json` carries 81 invariants and
`check_privacy_invariants.sh` runs 15 rules over them — every cited symbol,
test, guard and doc anchor resolved, each cited test verified to be declared,
running *and* asserting, and CI always ratchets. It has already earned its keep
twice: it caught a renamed test silently decoupling a live privacy claim from
its proof, and a draft whose cited tests delegated all their assertions to a
shared helper. What it cannot do is notice a proof that was never cited —
`docs/privacy/README.md` is explicit that keeping the register complete is a
human duty, and the 2026-08-17 pass found the curated-pool removal test, the
UI half of that invariant, and a new accepted deviation all unregistered.

Two tiers. **The AI can only fail a build, never pass one.**

* **E1 — deterministic hard gate.** `docs/privacy/privacy_invariants.json`: a
  join table mapping invariant → the user-facing claim backing it (ARB key /
  doc anchor) → implementing code symbols → proving tests/guards → status. JSON
  + `jq` so it runs in the toolchain-free repo-guards job.
* **E2 — `check_privacy_invariants.sh`.** Every cited symbol exists; every cited
  test exists *and is not skipped, ignored, or tautological*; **every cited
  guard is still wired in `repo-guards.yml`** (this alone would have caught the
  orphaned tile-cache guard); every UI privacy claim maps to an entry; every
  constructed event kind maps to an entry; ratchet vs merge base.
* **E3 — schema decision that carries the weight.** Split `assertion_arb_keys`
  (promises) from `disclosure_arb_keys` (warnings). Assertions forbidden on
  accepted deviations; disclosures **required and non-removable**. Yields the
  most valuable check in the design: *you cannot silently delete a privacy
  warning*.
* **E4 — constant pinning. Largely DONE by Workstream F 2026-08-12**; what
  remains is the rule, not the backlog. Every constant backing a user-facing
  claim must be pinned by a test that fails on change **in either direction**,
  and where the copy quotes the value the pin should tie the constant to the
  STRING (`haven-core/tests/privacy_copy_ties.rs` reads `app_en.arb` and is the
  pattern to copy) so the two cannot drift apart independently. Closed since this
  item was written: the jitter fraction (was inclusion-style, so a 40 %→20 %
  narrowing — the privacy-regressing direction — passed every test; now pinned
  both ways plus `check_publish_jitter_fraction_parity.sh` deriving the Dart
  window from it), `kMotionTriggerDistanceMeters` (was `greaterThan(0)`),
  `kLocationPublishOverlapGuard`, `LOCATION_RETENTION_SECS` **and** its
  derivation, `kTileMaxRetention`, the circle-name limit, `DEFAULT_BLOSSOM_SERVER`
  and both relay-pool counts. ~~Still open: the iOS app-switcher blur has no test
  or guard at all (the Android `FLAG_SECURE` half is pinned by
  `check_flag_secure_app_wide.sh`), and `LOCATION_MESSAGE_RETENTION_SECS = 228`
  — quoted as "about four minutes" — survives only as a conjunction of two
  unrelated `clock_skew.rs` assertions, so loosening either silently unpins
  it.~~ **BOTH CLOSED by `84833b9`; this text was stale and was re-reported as
  open on 2026-08-17 before the commit was checked.** The iOS blur was never
  unguarded *or* unimplemented: `AppDelegate.swift` installs a
  `UIVisualEffectView` on the window at `applicationWillResignActive` and
  removes-and-re-nils it on `applicationDidBecomeActive`, and
  `check_ios_privacy_blur.sh` (wired enforcing in `repo-guards.yml`, 50 pinned
  fixtures) pins an 8-link union — hook, real blur material, geometry, z-order,
  unconditional add, removal *and* re-nil, absence of a scene manifest, and the
  promise still being made in all 13 locales. *(Superseded 2026-11-28 by the
  UIScene migration: the blur is installed at scene connect and on
  `SceneDelegate.sceneWillResignActive`, removed on `sceneDidBecomeActive`, and the guard's link 7 now REQUIRES the scene manifest
  naming `SceneDelegate`, link 8 refuses a blur or UI-lifecycle override left on
  `AppDelegate`; see its header for the current links and fixture count.)* The retention constant is now tied
  to the string in `privacy_copy_ties.rs` and pinned to ±1 s in BOTH directions,
  with the derivation read live from the Dart constants rather than mirrored —
  so moving `kTtlNetworkBufferSeconds` alone also reddens. The stale
  characterisation was accurate for the tree it was written against: the two
  surviving assertions live in `src/relay/clock_skew.rs` (not a
  `tests/clock_skew.rs`), one a hard-coded `228 + 60` literal and one a
  one-sided `< 168`, which together left the privacy-regressing direction — a
  window that silently GROWS — free up to 288 s.
  **Lesson, and the reason this is written down rather than deleted:** a
  tracking document that is re-read faster than it is re-verified will report
  closed work as open, which costs an agent-hour and, worse, makes every other
  entry in it slightly less trustworthy. Entries here are claims about the tree,
  not memories of it.
* **E5 — AI layer, advisory.** Copy `l10n-ai-review.yml`'s wiring exactly:
  `claude-code-action@v1`, `pull_request` (never `_target`),
  `continue-on-error: true`, sticky comment, prompt declaring diff content
  untrusted. Its job is only what no grep can do — *this change weakens a stated
  guarantee; this new UI string claims something no invariant backs; this test
  was weakened*. Require `file:line` + verbatim quote, re-verified
  deterministically so hallucinations self-demote. Weekly *Manifest Author* job
  proposes updates as a PR; the model's output becomes a reviewed checked-in
  artifact, never in the verdict path. Empty/failed output ⇒ NEUTRAL.
* **Prerequisites:** `.github/CODEOWNERS` **now exists (2026-08-16)** — 31
  patterns (30 paths plus the `*` default; recorded here as 27 until 2026-08-17,
  which undercounted by omitting `*` and predated the review below), every one
  verified to resolve to a real path, covering the privacy manifest, the guards
  and their workflow wiring, the E2E manifests, the security-critical Rust, the
  platform manifests, the ARBs, and CODEOWNERS *itself* (without that last one,
  a single PR removes every rule above it). Review on 2026-08-17 found the
  original set had **holes where the manifest's own proofs live**: neither
  `/haven-core/tests/` nor `/haven/test/` was covered, though
  `privacy_invariants.json` cites proofs across 14+ files in the first and seven
  subdirectories of the second — so the manifest was owned while the tests it
  rests on were not. Added those, plus `/haven/lib/src/services/` (raw secret
  bytes, no `zeroize`) and `/haven-core/src/tiles/` (encrypted tile cache).
  `/scripts/ci/` widened to `/scripts/` so `build_release.sh` — the only thing
  forcing `--obfuscate --split-debug-info` and running the committed-secrets
  guard — is covered.
  Broad default first, specific paths after, so adding a co-maintainer to `*`
  cannot silently widen the enforcement surface. **Branch protection on `main`
  remains OPEN, and until it is switched on the file does nothing** — it is a
  routing table, not a gate. The owner action is: require a PR before merging,
  require review from Code Owners, 1 approval, block force-push and deletion, no
  bypass list (classic UI: "Include administrators"). Honest limit for a solo
  repo: a code owner cannot approve their own PR, so with those settings and no
  bypass you cannot self-merge — either add a second reviewer, or keep the rules
  on and make each admin override a deliberate, logged act. What lands either
  way is the part that matters: no PR from anyone else can change the manifest,
  a guard, a workflow, the wire allow-list or the security-critical Rust without
  the owner's review.
  The copy prerequisite — "land the privacy-page copy rewrite before authoring
  the manifest" — is **met**: Workstream F closed below. Author the manifest
  against that corrected copy, and start from F's resolution table, which already
  maps each claim to the code and the test or guard that now backs it.

---

## Workstream F — user-facing copy — CLOSED 2026-08-12

**The register was rebuilt before anything was edited, and it was wrong in both
directions.** The original count of 113 was ARB-only and treated keys as claims:
of the 83 `privacy*` keys only **54** assert anything checkable, the rest being
headings, labels and announcements. Against that, the rebuild found **10 factual
claims living OUTSIDE the ARB entirely** — 4 iOS `Info.plist` usage strings and 6
hardcoded `LocationDisclosureStrings` constants — and two of those were the worst
items in the whole workstream. Final register: **139 claims, 13 non-TRUE**.

The lesson generalises past this workstream: *a claim register scoped to the
localization files cannot see the claims a user is most likely to believe.* The
iOS permission prompt and the Play consent dialog are the two screens where the
user is actively deciding whether to trust the app, and neither is an ARB string.

**What "fixed" meant here.** Where a promise could be made TRUE more cheaply than
it could be re-litigated across 13 locales, the CODE changed and the copy stood —
that is how `privacyWhatOthersSeeScreenshots` and `identityAdvancedDeleteBody`
were closed. Weakening copy was the fallback, not the default.

**Sweep-level finding, as found: no test checked any Privacy claim against
BEHAVIOUR.** `haven/test/pages/settings/privacy_page_test.dart` renders
`privacyHubSummary`/`privacyTitle` and pins the topic list, but asserted only
that the strings APPEAR — never that they are true. All 83 `privacy*` ARB keys
could therefore drift from behaviour with fully green CI.

That hole is now **partly** closed, and it is worth being precise about which
part, because the remainder is exactly Workstream E's job. Every claim this
workstream corrected acquired a test or guard that fails when the claim breaks:
four new CI guards (app-wide `FLAG_SECURE`, delete-identity prefs residue,
jitter-fraction cross-stack parity, plus the disclosure-claim lint), both-direction
pins on every constant the copy quotes, and copy-tie tests that read `app_en.arb`
so a constant and the prose that quotes it cannot drift apart. What is still
missing is the *general* mechanism: nothing stops a NEW claim from being written
tomorrow with no invariant behind it. Only E1's join table does that.

**A latent test defect surfaced while doing this, and it is the recurring shape
again.** Correcting `privacyHubSummary` made the hub summary one line taller,
which turned two privacy-hub navigation tests red. The change was not at fault:
`_reveal` returned as soon as the tile's finder evaluated non-empty, and a
`ListView` BUILDS children inside its cache extent while they are still
off-screen — so the helper reported "revealed" for a tile the subsequent `tap`
could not hit. The tests had been passing on luck about where the tiles landed.
Existence is not visibility; the helper now ensures both. This is the same lesson
the 2026-08-12 review round recorded for slivers, arriving from the other
direction.

All contradicted and stale claims are now closed. What each one turned out to be:

| Key | Problem as found | Resolution |
|---|---|---|
| `privacyWhatOthersSeeScreenshots` | "blocks screenshots everywhere in the app" — `FLAG_SECURE` was set on ONE Activity's window, so `UCropActivity` rendered the user's picked photo full-screen unprotected | **CODE**: registered from `ActivityLifecycleCallbacks` in `HavenApplication.onCreate`, reaching every Activity in the process including ones Haven does not own the source of. Copy unchanged because it became true. `check_flag_secure_app_wide.sh` (14 fixtures) pins the union |
| `identityAdvancedDeleteBody` | "deletes all circle data" — `haven.security.pending_leaves` kept hex `nostr_group_id`s in plaintext prefs; a publish timestamp and a *decryptable* stranded legacy MLS DB + its keyring key also survived | **CODE**: all three cleared. `check_identity_delete_prefs_residue.sh` now forces EVERY SharedPreferences key to be either cleared on delete or on an explicit reasoned keep-list (17 confirmed, 11 kept), so new residue cannot appear silently. Copy corrected only where it mis-stated *where* the photo survives (a Blossom image host, not a relay) |
| `privacyHubSummary` | "the one thing that is public is the display name and photo" — 10002/10050/30443 are public and identity-signed, and relay-list publishing is on by default | Copy: enumerates the keys and relay lists too, reusing the phrasing `privacyRelaysMeansForYou` already established |
| `privacyWhatHavenIsMeansForYou` | "nobody is holding it" — relays retain 0/10002/10050/30443 with no deletion path for the KeyPackage, and Blossom holds the photo with no DELETE | Copy: scoped to LOCATION (genuinely unreadable to a relay) and paired with published-is-permanent |
| `privacyInferenceActivityPattern` | stated the 100 m trigger unconditionally; verified TRUE in only **3 of 8** app states — it lives in the Flutter UI isolate, so the Android background service has no motion awareness at all | Copy: scoped to on-screen plus iOS-background-alive, and now states the 60 s rate bound |
| `privacyWhatOthersSeeDetailTag` | "not something Haven can change" — **false, not merely stale**: the Marmot routing component explicitly permits rotation and pinned MDK v0.9.4 implements it end to end | Copy: attributes the choice to Haven, and keeps that rotation is forward-only |
| `privacyRelaysDetailIndexers` | described one pool where the profile-plane separation created two disjoint ones (8 profile / 6 discovery) | Copy: rewritten as two disjoint pools, and it now also states that you may ADD your own profile relays but cannot REMOVE the eight — which is what the code does, since `usable_profile_relays()` unions the curated pool back in. New `privacyRelaysDetailProfileLookups` discloses one-author-per-request, the **at-most-two** disclosure bound, the never-reshuffled assignment, and the real publish target |
| `privacyRelaysMeansForYou` (stale) | attributed name+photo, keys and relay lists all to one relay — false since the plane separation | Copy: split, since no single relay sees all three |
| `privacyWhatOthersSeeCannotPause` (stale) | "after you close the app" — a **fourth** carrier of the claim P0-2 believed it had killed in three | Copy: first matched to `locationSettingsIntro`, then BOTH were corrected again when the completeness audit found the sentence they now shared was itself false on Android. Final state is platform-split — see the review-fleet section |
| `NSLocationAlwaysAndWhenInUseUsageDescription` | the same dead claim, live in the **iOS permission prompt** — shown at the moment the user grants Always-location | Copy: describes what iOS actually does (background wakes are receive-only) |
| `LocationDisclosureStrings.background` | true on Android, FALSE on iOS, shown ungated on both | **CODE**: split per platform behind an injectable `isIOS` seam. Android's Play wording untouched — its behaviour genuinely is stronger |
| `LocationDisclosureStrings.how` | asserted a third party's privacy policy as fact, human-verified once with nothing re-checking it | Copy: attributed ("Stadia Maps says…") so the sentence stays true whatever Stadia later does; dated provenance kept in source |
| `circleDetailsRelaysNote` | "copied from your inbox relays" — a circle's relays are the union of the **invitees'** published lists; the creator's inbox is only the FIRST fallback, and Haven's built-in defaults are the second, so in the empty-inbox case the circle's traffic rides relays the user never chose | Copy corrected to name all three tiers; the derivation is pinned by three tests that seed a distinct sentinel URL per tier, so a pass cannot come from the wrong source winning. Length is now a correctness constraint on this string — see "Left open" |
| `nameCircleCreatedSnack` | **not a copy bug at all** — the call site passed the invitee count, so 1-of-3 delivered reported "3 invitations sent" | **CODE**: reports the acked count. A dedicated `nameCircleCreatedPartialSnack` was added rather than reusing `addMemberPartialDelivery`: that string was written for the add-member screen, where the circle already exists, so on the create flow it reported delivery while silently dropping the outcome the user came for |

_2026-10-31:_ the `circleDetailsRelaysNote` row above describes the derivation as it stood then. The relay-plane segregation replaced it: a create that names no relays now draws up to three relays at random from Haven's location pool, never the invitees' inbox relays, the creator's inbox or the seed, and the note was reworded to "This circle's encrypted updates travel over these relays. They were set when the circle was created and cannot be changed in Haven yet; edits to your relay list do not affect them." Of the three tier tests that row cites, the two fallback ones were deleted with the fallbacks; `INV-R-CIRCLE-RELAYS-FROM-LOCATION-POOL` in `docs/privacy/privacy_invariants.json` names what pins the pick now.

**The undisclosed behaviours are now disclosed** — each was decided as
*disclose*, except the last, which was decided as *change*:

* the per-install assignment, its disclosure bound and the publish fan-out →
  `privacyRelaysDetailProfileLookups` (new). Both halves of the trade-off are
  stated: lookups are SPREAD across the eight, **but** each assigned server
  accumulates a durable record of your interest in that person — the honest cost
  of not rotating the salt (SECURITY.md P5). Note the phrasing that must never
  come back: "no single server sees everyone you look up" states an invariant the
  code does not have. The assignment is a hash, so collisions follow the birthday
  bound (P1 records ~79 % for a five-member roster over eight relays) and for a
  small circle one server genuinely can be assigned everyone. The copy says so.
* one socket carrying both filters → `privacyWhatOthersSeeDetailOneConnection`
  (new). The correction that matters: the `#p` filter carries the reader's OWN
  key (the gift-wrap recipient tag), not their contacts' — every locale was
  warned, because the wrong reading says Haven ships your contacts to a relay.
  It also states the overlap is the DEFAULT, not a misconfiguration.
* membership-change timing as a public discriminator → folded into
  `privacyWhatOthersSeeDetailExpiry`, where the mechanism already lives.
* 24 h retention of members' coordinates → `privacyWhatOthersSeeDetailOnDevice`
  (new), separating the automatic purge from what a member deliberately saved.
* `haven.security.pending_leaves` in plaintext → **changed, not disclosed.** It
  is now cleared on identity deletion; see the table above.

**The counts in that copy are load-bearing and are now pinned.** Writing "eight"
and "six" into user-facing prose created a dependency nothing enforced —
`relay_pool.rs`/`discovery.rs` only compared a runtime value to the constant's
OWN length, so growing a pool stayed green while the copy silently went false.
`tests/privacy_copy_ties.rs` now reads `app_en.arb` and holds constant and
prose together. Same treatment there for `DEFAULT_BLOSSOM_SERVER` (named
verbatim in copy), and in Dart for `kTileMaxRetention` (7 days) and the
circle-name limit (50).

**The jitter fraction was the most dangerous unpinned constant, and it was not on
the original list.** `PUBLISH_INTERVAL_JITTER_FRACTION_BP = 4000` (±40 %) backs
"Haven varies the gap between updates on purpose", and every existing test was
inclusion-style: narrowing to ±20 % — *the direction that is a privacy
regression* — passed all of them, and would silently falsify the Dart 72/168
constants too. Now pinned in both directions, with
`check_publish_jitter_fraction_parity.sh` computing the Dart bounds from the Rust
fraction so the two stacks cannot drift apart.

*(Two items were struck 2026-08-07 as already false of the tree: the roster was
never sent as one batched `authors[]` request — `.authors(` occurs nowhere in
`haven-core/src` and is CI-banned in profile paths — and the FGS isolate's
`debugPrint`s ARE silenced in release, at `background_location_task.dart:67-68`,
with `background_catchup_worker.dart` and `main.dart:77-78` doing the same.)*

### What the review fleet found, and why a copy workstream needs one

Five independent reviewers (completeness, security, test quality, code quality,
and four localization reviewers) read the finished work. The security review
found **no privacy regression** — every change moves in the disclosing or
hardening direction, and no key material, `nostr_group_id` or internal
identifier reaches any log, string or persisted field. The completeness audit
returned **INCOMPLETE**, and it was right: the copy workstream had itself shipped
three new false sentences. All are fixed, and the pattern in them is worth more
than the fixes:

* **A correction can overshoot into a new falsehood.** `privacyRelaysDetailProfileLookups`
  said Haven "always asks the same server about the same person" and that the
  pairing "never changes". The real bound is **at most two of the eight** — a
  retry ladder (`PROFILE_MAX_RELAY_RANK = 2`) promotes an author to a second
  relay when the first misses, which is the normal case for a new contact. The
  paragraph whose entire job is to state the honest cost of never rotating the
  salt was stating half of it.
* **The dangerous direction is the one that reads as reassurance.** "If the
  system closes Haven, sharing stops until you open it again" — a P0-2
  correction, inherited and extended here — is FALSE on Android: `RebootReceiver`
  is enabled with `autoRunOnBoot`, so a device reboot resurrects the foreground
  service and location transmission resumes with **no user action**, and the
  service also survives a swipe from recents. A user who reboots believing they
  are not sharing is still broadcasting. This is now stated per platform.
* **Our own new disclosure contradicted an older claim.** `privacyWhatOthersSeeDetailOnDevice`
  (new) says every member's phone holds your last position for a day; that makes
  `privacyWhatHavenIsMeansForYou`'s "Nobody can be made to hand over your
  location" false, since a seized member device is somebody. Narrowed to relay
  operators.
* **A deleted test's assertions must be counted, not assumed relocated.** The
  gift-wrap deletion moved three of four privacy properties onto the real
  engine-produced artifact — a genuine strengthening — but **ephemeral-key
  uniqueness for welcomes simply vanished**, with no successor anywhere. That is
  invitation unlinkability. It is now asserted against three real engine wraps
  drawn from two different batch shapes, which is stronger than what was deleted.
* **A guard's headline claim outran the guard.** The prefs-residue guard promised
  every SharedPreferences key has a deliberate fate, while its extractor matched
  only `^const String`, missing a string-literal key already in `main.dart`.

An agent also **refused an instruction and was right to**: told to correct
`privacyRelaysDetailIndexers` to say the eight profile relays are user-chosen, it
found that removals silently do not take effect, and that making the requested
edit would have shipped a *new* false claim in the dangerous direction.

### Three defects found by auditing copy that were not copy at all

* **A destructive security operation reported success while doing nothing, then
  latched itself off.** `destroy_legacy_mls_state` deletes the pre-Dark-Matter
  `haven_mdk.db` AND destroys its SQLCipher keyring entry, but the keyring half
  needs a backend installed in the process first — the FFI does not install one,
  and `storage.rs` treats a missing store as `Ok(())`. `LegacyCutoverService`,
  the path that runs on every upgraded install, called the RAW FFI with no init,
  so: no store → `Ok` → `_markDone()` writes the sentinel → the destroy is never
  attempted again. The database file went, **the key that decrypts its
  wear-levelled residue stayed, permanently**, and both layers reported success.
  The fix routes the cutover through the interface method that installs the
  backend, and makes the destroy function a REQUIRED constructor parameter, so
  the bug class is now a compile error rather than a warning in a doc comment.
  One residual of the same shape is recorded under "Left open".
* **A snackbar reported an outcome it had not verified** — recorded in the table.
* **A translation had its placeholders reversed.** Nepali
  `addMemberPartialDelivery` read `({sent} मध्ये {total})`, and Nepali *X मध्ये Y*
  means "Y out of X" — so one-of-three delivered rendered as "3 out of 1". Found
  by a translator writing the sibling string, not by any gate: `arb_parity_check`
  verifies that both placeholders are PRESENT, never that they are in an order
  the language reads correctly.

Also corrected while here: `haven/pubspec.yaml` described the app as
"forward-secret", which `haven-core/SECURITY.md` records as an accepted
deviation, the privacy copy is forbidden from claiming, and a relay-settings test
already asserts never reaches the UI. It is not distributed (`publish_to: none`),
but internal documentation accuracy is a listed pillar.

### The localization round, and why the reviewer layer is not ceremony

15 English strings were touched — 11 corrected and 4 added; 12 locales were
retranslated by four agents on disjoint file sets, then checked by four
**independent** reviewers that translated none of the languages they reviewed.
It took three passes, because two rounds of corrections landed in the English
*after* translation: see the process trap recorded below. The reviewers were not a rubber
stamp — they caught a **truncated French sentence** (`Cela ne montre jamais où.`,
missing its complement) and a Spanish rendering that had dropped its subject
entirely, in the one paragraph whose whole job is to bound a privacy claim.
Neither is visible to `arb_parity_check.dart`, which was green on both.

Three findings worth carrying:

* **Correcting the source after dispatching translators poisons the round, and
  parity cannot see it.** Two corrections landed in the English mid-flight. The
  first left nine locales carrying "no single server sees everyone you look up" —
  the exact wording the final English forbids as false — while three carried the
  corrected text, and `arb_parity_check.dart` was green throughout, because every
  key was present with matching placeholders. It was caught only because the last
  reviewer noticed the brief it had been given was already stale. Freeze the
  source before dispatching, or budget an explicit re-sync pass; a mid-round edit
  is not free, and nothing mechanical will tell you it happened.
* **A stale translation outlives the English correction that caused it.** Two of
  the strings still carried, in all 12 locales, the claim P0-2 deleted from the
  English months earlier — `privacyWhatOthersSeeCannotPause` said the toggle
  governs sharing *after the app is closed*, contradicting each file's own
  already-corrected `locationSettingsIntro`. Correcting an English string does
  not correct the app; the locales are where most users read it.
* **Translators improved on the source, again.** The register the source needed
  was recovered per language — Russian perfective binding resumption to a single
  user act, a Japanese cleft because `だけ` after a noun scopes over the NOUN, and
  explicit head nouns wherever an English pronoun's nearest antecedent was the
  wrong one. Three separate reviewers independently flagged the same weakness in
  the English (`"by its absence"`, whose nearest antecedent was "a location
  update" — a misreading that yields a different and false claim); the English
  was fixed because of it.

### Left open, deliberately

* ~~**`circleMemberRemoveTooltip` is unreachable, and the reason is a FEATURE
  GAP, not a redundant string.**~~ **CLOSED — the affordance shipped**
  (`dd2aa61`). `CircleService.removeMember` had been fully implemented and
  integration-tested, including a forward-secrecy proof, with **zero callers in
  `haven/lib`**: no admin could evict anyone from a circle in the shipped app,
  and membership was add-only plus voluntary departure. The string is now live
  on the member tile's remove control (`circle_member_tile.dart`, as both
  `tooltip` and `semanticLabel`, because a tooltip alone becomes a HINT rather
  than a label under iOS VoiceOver). Keeping the string rather than deleting it
  is what made this a wiring change instead of a re-translation round — deleting
  it would also have deleted a genuine accessibility regression test and
  foreclosed the fix, which is the argument for keeping an unreachable string
  whose absence is a feature gap.
* **One English cohesion nit**, reported by more than one reviewer and resolved
  correctly in every locale anyway: `privacyInferenceActivityPattern` opens "From
  that pattern" while the preceding paragraph names the referent "metadata", so
  each locale had to invent the noun. Not a truth defect; left rather than
  spending another 12-locale sync. (The sibling nit reviewers raised — "by its
  absence", whose nearest antecedent was "a location update", a misreading that
  yields a different and false claim — WAS fixed, because that one changed the
  meaning.)
* **The iOS OS-label strings** (`「常に許可」` where iOS ships `「常に」`; Nepali
  `'सधैँ'` where iOS has no Nepali UI) remain as P0-2 left them — pre-existing,
  paired with untouched neighbours, and fixing one of a pair breaks the
  consistency that currently exists.
* **A copy string can silently degrade a gesture, and only English is guarded.**
  Lengthening `circleDetailsRelaysNote` to name the third relay fallback made the
  circle-details sheet scrollable at 1.0x, which breaks its drag-to-dismiss (once
  the body scrolls, the drag scrolls instead of dismissing). Two
  `circle_details_layout_test.dart` cases caught it — but **only for `en`**: that
  file's per-locale sweep asserts no overflow at 1.5x, and scrolling raises no
  overflow exception, so an over-long TRANSLATION of the same string is caught by
  nothing. The English was tightened and the twelve locales re-synced by hand;
  extending the "not gratuitously scrollable" assertion across the locale sweep
  is the durable fix and is **not done**.
* **Two consent artefacts survive identity deletion**, deliberately and now
  explicitly: `haven.location.disclosure_accepted` and its background twin are on
  the residue guard's keep-list. Consequence, stated rather than implied — delete
  identity, hand the phone to someone else, create a new identity, and neither
  the Play prominent-disclosure dialog nor the corrected iOS sentence is shown
  again; location proceeds on the previous user's consent. Defensible as a device
  preference, but it is the one keep-list entry governing a consent artefact
  rather than a UI preference, and it is an owner call.
* **The profile relay list lies about removal.** Settings → Relays offers
  add/remove/restore-defaults for the eight profile relays, but
  `usable_profile_relays()` unions the curated pool back in, so removing one has
  no effect — the UI shows seven while Haven keeps contacting eight. The copy was
  written truthfully around this ("you can add your own, but you cannot take
  these eight out"), which is why it is not a false claim today; the UI/behaviour
  divergence itself is a code fix and is **not done**.
* **One keyring-init asymmetry remains.** `NostrIdentityService.deleteIdentity`
  calls the raw `tileCacheWipe()` FFI with no keyring init of its own; it is safe
  only because its single caller always runs it after two calls that do install
  the backend. That is order-dependent safety, not a self-contained guarantee —
  the same shape as the legacy-cutover bug this workstream fixed.

---

## Relay separation — residuals

The implementation is complete (`haven-core/SECURITY.md` P1–P7 records the
accepted deviations). One residual remains:

* **RESOLVED 2026-08-07.** Both `e2e_profile_android` and `e2e_profile_ios` ran
  green in CI run 31216078806, exercising the hermetic relay pool, the harness
  wiring and the plane-separation lane. One residual is left, below.
* **The relay pool is behaviourally unvetted.** Two of five selection criteria
  (accepts unauthenticated kind-0 writes; no NIP-42 AUTH on read) require
  probing each host. A relay that silently rejects our publish makes the user
  invisible to every peer whose salt lands there.
* Minor: a whole-relay outage reads as a miss and promotes authors to their
  rank-2 relay. Bounded at two permanently and documented, but a design choice
  worth revisiting.

---

## Cross-cutting note: the recurring failure mode

Six times during this audit, code was found that looked complete, passed review,
and executed nowhere:

1. `check_no_tile_cache_secrets.sh` — written, passing, wired into no workflow.
   **RESOLVED** (A2) — now a step in `repo-guards.yml:301`.
2. `contamination.rs` — 281 lines at the time, never declared in `circle/mod.rs`,
   so never compiled and its 6 tests never ran. **RESOLVED** — now
   `pub mod contamination;` at `circle/mod.rs:31` (319 lines today).
3. A welcome-cascade write site — 17 lines of doc comment explaining why it was
   essential, with the actual call missing.
4. A debug-only relay override that two runtime call sites bypassed by reading
   the raw constant, making it inert.
5. `profile_pool_status` counting from the raw constant while the resolver used
   the effective accessor — with a comment asserting they were the same.
6. `profile_pool_status` itself: exported, bindings generated, called by nothing,
   while another doc claimed Dart surfaced it. **RESOLVED 2026-08-02** — it is
   now the oracle in `e2e_profile_sharing`: the counts are SAMPLED in `setUpAll`
   immediately after the first `CircleManagerFfi` is built (`:587`) and ASSERTED
   in the scenario's first `testWidgets` (`:628-651` —
   `configured == _profileRelayUrls.length`, `excluded == 0`,
   `isUnderflow == false`). Deliberately not asserted in `setUpAll`, whose
   failures never reach the results map `integrationDriver()` inspects
   (`e2e_profile_sharing.dart:578-586` records the reasoning). It is also
   surfaced in production now, via `profilePoolStatusProvider` →
   `relay_settings_page.dart`'s underflow banner. That converts the scenario's
   install-before-any-DB *ordering argument* into a test: a `configured` of 8
   or 11 is the unmistakable signature of the curated PUBLIC pool having been
   seeded, which previously surfaced only as kind-0 timeouts pointing nowhere
   near the cause.

Plus the l10n analogue: two ARB keys whose English changed, where the parity
checker cannot detect a stale translation because it only verifies key presence.

**Three more instances, all produced by the 2026-08-03 defect-fix round itself**
— which is the point: the shape is not historical, it is what this codebase
generates by default when work is done in parallel.

7. `haven-core/src/relay/clock_skew.rs` — 582 lines when found (601 today),
   complete and tested, **not declared in `relay/mod.rs`**. It compiled nowhere
   and ran nowhere until the omission was caught. **RESOLVED** —
   `pub mod clock_skew;` at `relay/mod.rs:28`.
8. `LocationAccessBanner` and later `ClockSkewBanner` — both written, both
   analyzer-clean, both with passing widget tests, and **rendered by nothing**.
   A widget test that pumps a widget in isolation proves it works; it says
   nothing about whether the app ever builds it. **RESOLVED** — both are built
   by `widgets/map/map_status_banners.dart:81-82`, and a source lint
   (`test/lints/location_stream_error_handling_test.dart:526`) now iterates both
   names so a future un-wiring reds.
9. `clockSkewAnnouncement` — an ARB key with a `@` description citing WCAG 2.1
   SC 4.1.3, **translated into 13 locales, and spoken by no code path**. The
   banner set its live-region label to title+body instead. Found by a
   *localization* reviewer, not by any code review, because it was the only
   agent whose job was to trace where each string is consumed. **RESOLVED** —
   the key was deleted from all locales, and
   `test/lints/announcement_keys_reachable_test.dart` now fails any announcement
   key no code path consumes. Its expected set is deliberately EMPTY; that is
   the steady state, and the durable part of the fix.

10. `check_lcov_aggregate.sh --self-test` — 8 fixtures, **wired into no
    workflow**. It runs only inside `scripts/ci/check_coverage.sh:155`, i.e. in
    the local pre-commit/pre-push gate, and nowhere in CI (`repo-guards.yml`
    wires the floors and filter self-tests but not this one). Since this gate
    replaced `very_good_coverage@v3` as the only thing enforcing the Flutter 50%
    aggregate, its self-test decaying would be invisible to CI. Found 2026-08-07
    by the audit of this very list. **RESOLVED 2026-08-09** — now a
    `Coverage lcov aggregate self-test` step in `repo-guards.yml`, with a header
    entry matching its two siblings.

**The fourth shape, and the one that generalises furthest: a test that passes
for a reason other than the one it is named for.** Found four times in one
round, always where a redundant recovery path silently does the work of the
mechanism under test:

* the `AsyncError` test that passed with its error branch deleted, because a
  silence watchdog cleared the state anyway;
* the "a delivered fix clears the state" test whose *state* assertion survived
  deleting the entire fast path, leaving only a stream-churn count with teeth;
* the cache-clear-before-`requestPermission` whose only covering test stubbed
  the re-grant as another denial, so a later clear did the work;
* a guard's own `--self-test` fixture that matched a call site before the
  declaration, so it would have failed a healthy tree while reading as a find.

The tell in every case: **deleting the code under test changes nothing, but
the suite is green because something else compensates.** A mutation that
merely weakens a guard does not catch this — the mutation has to reproduce the
shape the code actually had *before* the fix.

**Any review of this codebase should hunt both shapes specifically**: for every
new module, function, constant, guard, widget, ARB key and test, ask whether it
is actually *reached*; and for every test, ask what else could make it pass.
The first question found nine instances, the second four.

---

### Review round 2026-08-12 — what three independent reviewers found

The layout fix and the two Workstream-C items went through a security review, a
UI/accessibility review and a principles audit, none written by the implementer.
All three verdicts were "merge-ready with findings"; the findings were real and
are folded in above. What is worth keeping:

**A test written for a promise can assert the wrong thing and still look right.**
The first version of the populated-roster test asserted `find.byIcon(...)` on a
member tile. It failed — not because the layout was broken, but because at a 2x
text scale the tile is a lazily-built `SliverList` child below the viewport and
therefore *not in the widget tree at all*. `find` cannot see an unbuilt sliver
child. The assertion had to move to the roster header (eagerly built) and, for
the disclosure, to `scrollUntilVisible` rather than `ensureVisible`. Any sliver
test that asserts presence with a plain finder is testing the cache extent.

**Two real defects only surfaced once the populated branch was tested at all.**
The restructure shipped with tests covering only the empty branch — the code it
actually wrote had none. Adding that coverage immediately produced a **261px
horizontal** overflow in the selected-count header (a `Row` holding the count
and "Clear all", which at 2x cannot fit; now a `Wrap`, which moves the button to
its own line instead of overflowing) and a **488px vertical** overflow of the
page body. The second is the deeper one: unpinning the disclosure fixed the
empty case, but with a roster present the remaining pinned chrome — search
field, header, CTA — still exceeded the body. The whole body is now one
`CustomScrollView` with only the CTA pinned. Clipped chrome cannot be read and
cannot be tapped, so scrolling it is strictly better than pinning it.

**`viewPaddingOf` was reserving dead space in exactly the squeezed case.** The
engine collapses `padding` to zero while the keyboard covers the home indicator
but deliberately keeps `viewPadding`, so the page held 34px below the keyboard
line — against an original overflow of 7.8px. Now `paddingOf`. Note the harness
sets only `viewInsets`, so **no current test can tell the two readings apart**;
that gap is real and unclosed.

**A claim this document made was wrong, and the audit disproved it by deletion.**
An earlier draft called `mainAxisSize: min` "load-bearing in both directions".
Removing it from both widgets leaves the entire suite green: `SliverFillRemaining`
lays its child out TIGHT, and `RenderFlex` already shrink-wraps on an unbounded
main axis. Corrected above. The lesson is the method — the way to test a claim
about a safety mechanism is to delete the mechanism and see whether anything
goes red.

**Documentation drift is the failure mode that keeps recurring.** This round
alone: a `_followups` block deleted while three files still described the check
it governed; a citation moved to `:508` that landed on a comment rather than the
`:513` it meant; a sentence in `wire_allowlist.json`'s own README left
unparseable by a careless replace; and two sibling docs (`docs/WIRE_JOURNAL.md`,
`check-wire-correlation.sh`) still asserting a commit-subset degradation that
the new `expiration` assertion now closes. Every one was introduced by an edit
whose *code* was correct.

**Known-open from this round, not fixed:** `circles_page.dart` renders the "no
circles yet" empty state on a circles *load failure*, telling a user with five
circles that they have none and offering no retry (pre-existing);
`HavenEmptyStateDensity` has no test pinning its values; the placeholder host
contract over-enumerates (`relay_settings_page.dart`'s two in-`ListView` sites
are compliant but read as violations, because the real invariant is an unbounded
max, not a min-height floor); and the two sibling docs above.

---

## CI run 31555665220 — the engine dropped the first stored events of every REQ — FIXED 2026-08-12

`Rust Checks / haven-core` failed on
`a_future_dated_gift_wrap_never_pushes_the_inbox_cursor_past_the_local_clock`,
and because every E2E lane is `needs: [rust]`, **all 28 E2E jobs skipped** — the
whole delivery-verification surface going dark behind one tidy failure. It was
not caused by the commit it landed on (`2302760` is Dart-only), and it was not a
slow test. It was a **receive-path defect in the engine**.

**Root cause.** The engine `Client` was built with
`verify_subscriptions(true)`. nostr-relay-pool 0.44.3's
`Relay::subscribe_long_lived` SENDS the REQ and only THEN registers that REQ's
filter locally. An `EVENT` the relay replays inside that window finds no
registered subscription and is discarded as `SubscriptionNotFound` — **silently**:
no error reaches a caller, no notification is emitted, and nothing downstream can
distinguish "the relay had nothing" from "the pool threw away what it sent". The
matching `EOSE` is NOT subject to the check, so it still lands and still anchors
the sync cursor to the REQ's open time — *past* the events just dropped. That
generation never returns for them; only the next REQ's lookback does.

**So this was a production bug, not a test bug.** On the inbox plane the dropped
event is a gift-wrapped invitation (kind 1059) that does not arrive until the
next session. The window is a task-scheduling gap, so it widens exactly when the
device is busy and the relay answers quickly.

**Fix.** `verify_subscriptions` is off, and the same identity dimensions are
re-checked in the worker by `live_sync::supervisor::plane_wants_event`, where the
router context is registered BEFORE the REQ goes out and no such window exists —
so nothing is given up. Covered by unit tests per plane (a group bucket wants
only a 445 on a multiplexed `#h`; the inbox wants only a gift wrap on our own
`#p`; neither accepts the other's events) plus a worker-level test that an inbox
event the REQ never asked for is dropped.

**Only a guard can hold this, which is why one exists.**
`scripts/ci/check_engine_client_options.sh` (wired into `repo-guards.yml`) fails
if the option is ever re-enabled: the drop is probabilistic, so
a build with it back on still passes the suite most of the time. No test can
replace that.

**What the measurement contributed, and the wrong turn it corrected.** The
`wait_scale` doc in the test file blamed the 10 s bound — "the bound was the
problem, not the code under it" — and an earlier fix added
`HAVEN_TEST_WAIT_SCALE` for the coverage job on that basis. Instrumenting the
delivery disproved it outright:

```
DELIVERY_MS 1      delivered=true
DELIVERY_MS 120001 delivered=false      <- 120-SECOND budget
DELIVERY_MS 120000 delivered=false
DELIVERY_MS 0      delivered=true       (+7 more at 1-2 ms)
```

Delivery is **binary — ~1 ms or never**. No bound removes a dropped event. That
single measurement is what ruled out the whole "budget" family of fixes and
forced the search into the receive path; the knob is kept only for honest
instrumentation slowness, and its doc now says so.

**Reproduction, for the next one of these:** `taskset -c 0,1 <test-bin>
--test-threads=5`, ideally under competing CPU load — a few percent per run. It
needs TRUE parallelism (pinned to one core the target passes 10/10 at a steady
7.0 s), because the window is a scheduling gap rather than starvation. Ruled out
along the way: deadlock (the 120 s timer fired at `120001 ms`), a failed
subscribe (`subscribe_bucket` inspects `Output.success` and returns `Err` on
exhaustion, which panics differently), router-vs-REQ ordering, the receiver
racing the subscribe, and bus lag (`BUS_CAP` 8192 against one event).

**A workaround was drafted and discarded.** Serializing the target behind a
process-wide mutex made the symptom go away (0/30 under the pinned-and-loaded
configuration that reproduced it) — but it treats a silent receive-path drop as
harness contention, and would have left the production defect in place with the
tests green. Removed once the real cause was found. Worth recording because it
is the seductive fix: it works, it is cheap, and it is wrong.

**One trap, so it is not repeated.** An earlier attempt added
`tracing-subscriber` as a dev-dependency (**+80 lines of `Cargo.lock`** in a
crate `cargo-audit` runs over) plus two probe files, one of which did not
compile. All reverted. Instrumentation is not a reason to grow this crate's
dependency tree — every measurement above needed only `eprintln!`.

---

## CI run 31462924650 — the iOS lane's RenderFlex overflow, FIXED 2026-08-11

`E2E Core Flow (iOS)` failed 10-passed/1-failed on `A RenderFlex overflowed by
7.8 pixels on the bottom`, reported at test completion with a `DISPOSED` render
object and a `DEFUNCT` creator chain that named no source line.

**Not the commit it landed on.** The only functional change in `2e0131a` was
three localized strings on the location-settings page, which `e2e_combined.dart`
never opens. This was latent, and the trigger is structural:
`IntegrationTestWidgetsFlutterBinding.registerTestTextInput` is **false**, so
integration tests drive the REAL platform text input — focusing the member
search field raises the actual iOS keyboard, `Scaffold.resizeToAvoidBottomInset`
removes its inset, and the empty state's `Expanded` slot drops to ~108px against
116px of content. Host widget tests register the mock text input, so `viewInsets`
stays 0 and **this whole class of overflow is invisible to `flutter test`**
unless the test sets `viewInsets` itself. That is why nothing caught it.

**The defect was duplicated verbatim.** `create_circle_page.dart` and
`add_member_page.dart` each carried a byte-identical `_buildEmptyState()`, and a
shared `HavenEmptyState` already existed that neither used — and that had the
same latent bug at its five whole-body call sites, plus `HavenErrorDisplay`.

**The fix is a contract, not a wrapper.** `SliverFillRemaining(hasScrollBody:
false)` measures its child's intrinsic height, which no `LayoutBuilder` or
nested viewport can report — so a self-scrolling placeholder can never sit in a
sliver, and the first attempt at "make the widget scroll itself" broke every
host that composes it. The placeholders therefore stay plain, intrinsically
sized and `mainAxisSize: min`, and the HOST supplies the
min-height-with-unbounded-max slot (`HavenScrollFill`, or an existing
`SliverFillRemaining`). What does the work is the HOST, not `mainAxisSize`:
`RenderSliverFillRemaining` lays its child out TIGHT at
`max(viewportRemaining, maxIntrinsicHeight)`, so the flex is centred by
`mainAxisAlignment` within a height it was given, and `min` vs `max` is inert
there. It is inert in the unbounded case too — `RenderFlex` falls back to
`allocatedSize` when the main axis is unbounded. `min` is a statement of intent,
not a safety mechanism. An earlier draft of this entry called it "load-bearing
in both directions"; that was wrong, and deleting it from both widgets leaves
the whole suite green — which is the honest measure of the claim.

**A second, deeper defect surfaced and was fixed with it.** `AddMemberPage`
pinned its sharing disclosure above the CTA, so at a 2x text scale the fixed
chrome alone needed 1092px against 428px of body — the page could not lay out
**at all**, and in German it overflowed by 328px with no keyboard involved. The
body is now one `CustomScrollView` (roster or empty state, then the disclosure)
with only the CTA pinned. Owner-directed trade, taken explicitly: with a long
roster the disclosure now sits below the fold, where before it was always on
screen — but a clipped disclosure discloses nothing, so scrollable beats pinned.

**Attribution, and why this cost archaeology.**
`IntegrationTestWidgetsFlutterBinding` overrides `reportExceptionNoticed` with an
EMPTY body, commented "they will also be eventually logged again at the end of
the tests" (upstream TODO flutter#81534). True but lossy:
`FlutterErrorDetails.toString()` resolves the creator chain lazily, and by test
end the element is deactivated. Verified locally — rendering the same error at
throw time yields `The relevant error-causing widget was: Column` plus its
`file:line`; deferred, it yields the bare overflow sentence. Restoring throw-time
rendering needs a chained `FlutterError.onError` installed INSIDE each test body
(`runTest` replaces the handler, so a `setUpAll` hook is bypassed — confirmed by
observation). ~~**Open**, and the highest-value follow-up here: every future
layout failure in any E2E lane is unattributable until it lands.~~ **CLOSED by
`4daed97`**, re-verified 2026-08-17 against the pinned SDK. The seam is
`integration_test/e2e/_lib/throw_time_error_capture.dart`, and the part that
makes it un-forgettable is `test/lints/throw_time_error_logging_reachable_test.dart`
— an AST scan (not a grep) over the whole `integration_test/` tree that fails
the build if any `testWidgets` body's subtree does not reach an installer,
including through a wrapper. A convention that has to be remembered is what
produced this defect in the first place; a whole-tree gate is what stops it
recurring.

**A hazard found while re-verifying, worth recording because it looks like a
missing test and is not.** Reading a `FlutterErrorDetails` after its causing
`Element` is torn down does not merely drop the creator block: the ancestor walk
throws, and `_parseDiagnosticsNode`'s handler schedules a SECOND
`FlutterError.reportError` via `scheduleMicrotask`. Inside a live `testWidgets`
body that asynchronous second report can destabilise the FakeAsync zone badly
enough to hang the test for the full 10-minute timeout (reproduced once). The
existing test therefore uses a synthetic exception proxy rather than a real
`Element` for that half deliberately — that is the right call, not an oversight,
and it should not be "fixed" into a real-widget reproduction. The *positive*
half is now proven against a genuine `RenderFlex` overflow, with the mutation
(removing the one call site) showing the attribution disappear.

**Coverage added:** `test/widgets/common/empty_state_layout_test.dart` (7 cases
over both placeholders — keyboard, 2x, long locale, action reachable, and a
centring assertion that pins the normal case to within 1px), plus per-page
squeeze groups on both member-picker pages asserting no exception and
`ensureVisible` on the guidance. Non-vacuity checked by stashing the widget
changes: the new tests reproduce 7.8px/328px/664px overflows against the old
tree.

---

## CI run 30925179141 — five red jobs, all diagnosed and fixed 2026-08-04

The first run of the hardening work end to end. Five jobs failed; none of the
five was a false alarm and none was fixed by relaxing an assertion. Recorded
here because the shapes recur.

**1. `Coverage / Rust Coverage` — a time race in a NEW test, not a defect.**
`livesync_a_future_dated_event_cannot_push_the_cursor_past_now`
(`cursor_poisoning_e2e.rs`) asserted `cursor >= before * 1000`, where `before`
was read AFTER several seconds of MLS setup that ran between it and
`note_subscription_opened`. The live plane anchors its advance at the REQ open
time, so the cursor correctly landed a few seconds BELOW `before` — the
assertion demanded an advance PAST the window's own open time, which is exactly
the unsound claim `relay::cursor` exists to refuse. It only ever failed under
`llvm-cov`, whose instrumentation made the setup slow enough to cross a second
boundary. Replaced with the exact expected value (`cursor == opened_at * 1000`)
plus two anti-vacuity bounds, which is deterministic AND strictly stronger. The
four sibling catch-up tests use the same `before`/`after` idiom **correctly** —
there the sweep reads its own window-open time between the two — so they were
left alone.

**2. `E2E iOS Auth Tier` — one hermetic relay, two runs, one seed.** `run_tier`
uninstalled the app between the two tier runs but never reset the relay, so both
runs published a kind-30443 to the same addressable `d` slot from the same
`bobSeed`. The second run's `maintain_key_package` adopted the first run's
KeyPackage instead of publishing (`seededD`, `relaysHealed=0`) and
`SyntheticUser.bootstrap` failed closed. Failing closed was the *good* outcome:
the surviving KeyPackage's private half died with the previous run's data
container, so a Welcome sealed to it would have been undecryptable — a silent,
misattributed failure. Fixed by restarting the relay per tier, the same
discipline the workflow already applies per retry attempt, which also removes
the identical latent hazard for Alice's own KeyPackage. Held by three structural
`--self-test` fixtures (H1/H1b/H1c) that read `run_tier`'s source with comment
lines stripped, so the prose explaining the restart cannot satisfy a grep for
the restart.

**3. `E2E Core Flow (Android, live-sync)` — boot-completed is not
network-ready.** `setUpAll` died two seconds into the drive with
`SocketException: Network is unreachable, errno = 101` reaching
`10.0.2.2:7777`. `sys.boot_completed=1` is the only readiness signal the
emulator action waits for, and on a COLD boot the virtio-wifi interface has not
taken its DHCP lease by then, so the guest has no default route and `connect()`
fails instantly rather than blocking. Nothing retries an ENETUNREACH. The
sibling poll lane won the same race on the same cold boot, which is what makes
this a race and not a config error. Fixed with a guest-network gate in
`run-single-avd-scenario.sh` that polls `/proc/net/route` for a real default
route before driving — waited for, not slept through, so a warm boot pays
nothing. The predicate is pure text and unit-tested; fixture (6c) is the vacuity
case, since loopback is up from the first instant of boot and would satisfy any
naive "is there a 00000000 line" check.

*The host iptables egress guard was ruled out*: it REJECTs tcp/80 and tcp/443
with `tcp-reset` (which is ECONNREFUSED, not ENETUNREACH), never port 7777, and
ACCEPTs `-o lo` first. (2026-12-12: it now DROPs those two ports, so a connect
there waits for the caller's own timeout instead; the analysis above is of the
REJECT it had then, and the conclusion stands: it never touches 7777 or `lo`.)

*Also confirmed, and deliberately NOT changed*: the drive exited **0** while the
on-device suite failed, so the retry loop broke on `drive_rc == 0` and the
`integrationDriver` blind-spot check fired outside it. Making that check
retryable would weaken the blind-spot detection this round just installed, and
the readiness gate removes the need. Left as is, intentionally.

**4. `E2E Permission Revocation` — the bound was on the probe, not on the
loop.** ACT 2's one-shot GPS probe is bounded by `_gpsProbeTimeout` precisely
because "an unbounded probe would hang to the drive timeout with no
attribution". It timed out and reported correctly. The absence loop then called
`publishNow()` — the same platform path — **unbounded** on its first cycle, and
the drive died at the 13-minute per-test timeout having never printed
`ACT2_DONE`, so the app-side half of the proof was simply absent. Neither caller
supplied a bound: `waitUntilAsync` re-reads its deadline only BETWEEN polls, so
a poll that never returns outlives it. Fixed by bounding `publishNow` itself
(covering both acts), returning `null` rather than `0` for a wedged cycle — a
hung publisher must never read as this lane's passing condition — and gating the
new `wedged=` field in the shell oracle.

Two swallowed shell faults in the same job, both of the recurring `|| true`
shape, both fixed: **`pm clear` printed `Failed` and the lane continued.** It
exits 0 either way, so the exit-code `|| true` checked nothing; by Phase 6's own
comment that means ACT 2 ran on ACT 1's data directory while its in-memory
keyring minted a new SQLCipher passphrase. Now gated on the OUTPUT. And **Phase 6
re-applied `user-fixed` but never read it back**, unlike Phase 4 — so the one
phase that actually governs ACT 2 was the one that never confirmed the system
dialog was suppressed, leaving its stall unattributable. It now performs the
same read-back.

**5. `E2E Clock Skew` — the lane doing its job.** See the B8 owner decision
above, taken in this round.

## CI run 30964250098 — `Coverage / Flutter Coverage`, and the tooling around it 2026-08-04

**The failure.** One line:

```
BELOW   lib/src/services/
        50.99% < floor 51% (1442/2828 lines, manifest line 203).
```

Seven hundredths of a point, on a row nothing in the diff had touched.

**The cause was not coverage.** It was the pin. That row had been hand-written
as `51` against a recorded `# measured 51.06%`, where the file's own documented
rule — `floor(measured) - 2`, which `--list` implements and every other row
followed — gives **49**. A floor 0.06 points under its measurement is not a
floor, it is a tripwire: with 2828 instrumented lines in that directory, one
percentage point is 28 lines, so any unrelated change that adds a few uncovered
lines to the service layer reddens the build.

Two more rows were in the same state and had simply not gone off yet:
`src/relay/catchup.rs` at 97 against 97.14% (0.14 points; the rule gives 95) and
`geolocator_location_service.dart` at 86 against 86.72% (0.72; rule 84). Three
of fifty-four rows had drifted from the rule, and **nothing checked**. The only
thing that could observe a bad pin was a full 11-minute `llvm-cov` run, or a
5-minute `flutter test --coverage` — after the fact, in CI.

*What was built.*

* **`--lint`, a static check of the manifest against its own rule.** Every row
  must carry its `# measured N%` provenance and must be pinned no tighter than
  `floor(measured) - 2` (or exactly 100). It is a **two-sided band**, not a
  one-sided floor: `check_coverage_floors.sh:681` also fails rows pinned too
  LOOSE (5 or more points below their own provenance), so the enforced rule is
  `[measured - RATCHET_MARGIN, floor(measured) - 2]`. (CLAUDE.md's one-line
  summary says every floor "must equal `floor(measured) - 2`", which is stricter
  than what `--lint` enforces — a row one point looser still passes.) No report,
  no toolchain, ~50 ms. Also
  catches duplicate rows and rows with no recorded measurement — a floor nobody
  can re-derive is a floor nobody can review. Wired into repo-guards.yml **and**
  a new pre-commit hook, so the defect above is now caught in the diff that
  writes it. `--lint --fix` rewrites the mechanical ones.
* **`--repin`, so nobody computes a pin by hand again.** Raises floors the code
  has outgrown and refreshes their provenance, in place, preserving every
  comment, margin override and column. It is **one-directional**: a row whose
  coverage FELL is left byte-for-byte alone, because re-pinning downward is
  exactly how a measured regression gets laundered into a permitted one, and
  because rewriting the provenance alone would leave the row failing its own
  lint. Seven floors were raised in the commit that landed this; three tight
  rows were corrected downward by `--lint --fix`, and the rest held.
* **A low-headroom notice.** A row above its floor but within one point of it
  is reported (as a `::warning`, not a failure — the band exists to permit that
  state). `src/location/nostr.rs` measured exactly 50.00% against a floor of 50
  in this run and had said nothing. (Its manifest row still records the earlier
  `# measured 52.54%` — `--repin` never lowers, so a HOLD keeps its old
  provenance.)

**The second failure this run could not have caught: the instrument moves.**
The coverage jobs ran `dtolnay/rust-toolchain@stable` and `channel: stable`.
Coverage is a ratio whose denominator is *instrumented lines* — a property of
the compiler, not of the tests — so a floating toolchain silently re-measures
every path on someone else's release schedule. It already had: `stable` moving
1.92 → 1.97.1 instrumented ~400 fewer lines in haven-core and tripped seven
per-path ratchets in one run with no code change, and Flutter had moved 3.41 →
3.44.8 unnoticed. `scripts/ci/coverage_toolchain.env` now pins both, read by
coverage.yml *and* the local gate; every other workflow keeps floating, so
new-SDK breakage still surfaces — just not as a coverage number nobody changed.

**The third: the local gate was not the thing it claimed to be.**
`check_coverage.sh` said it "mirrors CI" while running four of the workflow's
seven gates. The undeclared-skip check and the rollback-path flag-off run lived
only in the workflow, so a green local run was compatible with a red CI. It also
measured Flutter from the RAW lcov where CI measured a filtered one, and
re-implemented the filter in awk — whose `/\/test\//` cannot match a
package-relative `test/foo.dart` record where lcov's `**/test/**` does, a
divergence invisible only because `flutter test --coverage` happens not to emit
test files today. It is now a **superset**: all seven gates, the filter extracted
to one script both callers invoke (`filter_lcov.sh`), the two stacks run in
parallel (slowest-of rather than sum-of), and the static gates run first and
alone so the common failure costs a second.

`VeryGoodOpenSource/very_good_coverage@v3` went with it. The workflow carried a
NOTE to replace it "before GitHub forces Node 24" — a plan that works only if
someone reads it in time — and the gate is a sum over LH/LF, four lines of awk
now shared with the local run (`check_lcov_aggregate.sh`).

**Honest about what it cannot measure.** rustc is *required* to match the pin
(rustup makes that free), so the Rust half is predictive. There is no equivalent
for Flutter, so a mismatched SDK downgrades the ratio-based verdicts to
ADVISORY, keeps the SDK-independent ones (tests green, no undeclared skips, the
flag-off run) gating, and says so in the verdict. A gate that fails on a number
it knows it cannot measure is a gate that teaches `--no-verify`.

*Verification.* 31 hermetic fixtures on the floors guard (18 existing + 13 new,
covering the tight pin, the fix's column/margin/comment preservation, the
one-directional repin, duplicate rows, missing provenance, and the CHECKED-IN
manifest against the rule), 12 on the filter, and 8 on the aggregate. The floors
and filter self-tests are wired into repo-guards (`:451`, `:462`, `:469`);
the aggregate's 8 ran only inside `scripts/ci/check_coverage.sh:155` — the local
pre-commit/pre-push gate — and nowhere in CI, even though this gate replaced
`very_good_coverage@v3` as the only thing enforcing the Flutter 50% aggregate.
**RESOLVED 2026-08-09**: wired as its own `repo-guards.yml` step.
Verified end to end against a real local run of both stacks: the Rust per-path
table reproduces CI's numbers line for line on the paths whose sources are
unchanged.

## CI run 32672237999 — a hosted runner was taken away mid-job — MITIGATED 2026-08-23, withdrawn 2026-12-26

34 of 35 jobs green; the red one never reached a verdict. `E2E Integration
Tests (Android) / e2e_integration` (job 97275651481) died nine seconds after
`Phase 4/4 — Driving test` started and 23.5 minutes into a 45-minute budget, on
the runner-shutdown line GitHub writes as it tears a machine down, followed by
`The operation was canceled.` Every later step is `cancelled` or `skipped`, and
the suite reported nothing. Ruled out: no OOM, no disk pressure (103 GB free,
30% used), no timeout, no concurrency cancellation; the lane had passed in the
four runs before it. Nothing in the repository caused it and nothing in the
repository can prevent it.

**Withdrawn 2026-12-26, owner decision D7** (docs/CI_RESTRUCTURE_PLAN.md §7):
CI re-runs nothing by itself. A job whose runner was lost stays red until a
person re-runs it. The script and workflow described below are deleted; the
rest of this entry is what they did.

What landed was `scripts/ci/rerun_runner_losses.sh` plus the
`rerun-runner-losses.yml` (deleted) `workflow_run` trigger: a failed job is re-run once,
and only when its log carries that one runner-written line anchored to the start
of a log line. Everything else — a genuine test failure, a job- or step-level
timeout, a concurrency cancel, a log that could not be fetched — stays red, and
the run summary names both sets, so a re-run is never invisible. Each failed job
is judged alone, so a run holding one real failure and one runner loss re-runs
only the second. Only attempt 1 is considered, which is what bounds this at one
re-run per run: the re-run's own completion fires `workflow_run` again.

This is deliberately not a retry, and the distinction is the whole safety
argument — see the same rule stated for the iOS lane in
`tooling/e2e/ci/ios-flake-lib.sh`. The admitted literal is defined in exactly
one file (a fixture re-derives that by scanning the tree, which is why this
entry does not quote it), and the hermetic fixtures include the six
adversarial negatives above plus an end-to-end drive of the orchestrator with
`gh` and `curl` stubbed. They run in `repo-guards.yml`, and their count is
pinned by equality in the script.

*Unproven until it fires.* A `workflow_run` event cannot be raised locally, so
the trigger wiring, the `actions: write` token and the re-run POST itself are
verified only by a dry run against this incident's real run with the mutating
call intercepted — the listing, the log fetch and the classification are proven
against live data; the POST is not.

*Widened 2026-12-12, owner decision: a second admitted class.* A host-wide
egress block (the iOS launch gate's pf block, `setup-network-guard.sh
install`) starves the runner's own job-lock renewal, and the job ends
`cancelled` in the blocked step with no verdict. This happened to 19 jobs in
the 282 CI runs created 2026-11-14 to 2026-12-09: 16 iOS launch gates, 2
Android launch gates and one E2E Core Flow (Android). The first was on
2026-11-16. Such a job is now re-run once, on structural evidence from the
attempt's job list:

* it is the attempt's only cancelled job;
* a job created before it ended finished with a result after it;
* its first cancelled step is a declared egress-blocked step;
* it ran less than its job cap minus one minute, because a job timeout also
  ends `cancelled` and its wording is not observed here;
* its annotations must be readable and carry no concurrency cancel, user
  cancel or timeout;
* its log carries no timeout line.

The trigger now also fires for runs that concluded `cancelled`, because 11 of
the 18 launch-gate cases did. No run is re-run while a newer run of the same
workflow, event and branch exists, in either class. That guard comes from
GitHub's documented re-run and concurrency semantics, not from an
observation. docs/LAUNCH_GATE.md, "When the runner loses the job inside the
egress block", holds the evidence, the scope, the residuals and what is
unproven.

As before, a `workflow_run` cannot be raised locally. The new path's
listing, annotation and log reads and its classification were run against
the real runs with every write intercepted. The POST and the `checks: read`
grant are proven only when the trigger first fires.

## CI run 34511084722 — the fresh-install relaunch race, one barrier for every Android lane — 2026-09-10

`app_test.dart` hung ten minutes to its cap and reported only `rc=124`: the
fresh install's `PACKAGE_ADDED` reached the overlay manager after MainActivity
was on screen and relaunched it under the driver (docs/E2E_TROUBLESHOOTING.md
failure mode 11). The first fix flushed the install's broadcasts in
`run-single-avd-scenario.sh` alone; the lanes with their own orchestrator kept
the race.

*What landed.* `tooling/e2e/ci/app-install-lib.sh` is now the only place an
Android lane installs the app. `install_fresh` clears any prior install,
`install_app` installs over what is there, and after any install that was fresh
(the package absent beforehand) both check that it landed and then block on
`cmd package wait-for-handler` and
`am wait-for-broadcast-barrier --flush-broadcast-loopers`, together under
`INSTALL_BARRIER_SECS` = 120 — a constant rather than an argument, so no lane
can tighten it. The handler drain was added after review: PackageManagerService
posts the `PACKAGE_ADDED` send to its handler before answering the installer,
and the loopers flag only covers that handler once it has sent a broadcast
before (android-14.0.0_r1 registers loopers lazily). A failed install, one adb
reports as a success that did not land, a device that cannot run the barrier
and a queue that does not drain each fail the lane by name. An install over an
installed package is a replace, which cannot relaunch anything, and takes no
barrier — so the barrier runs exactly where a fresh install happened.

*The lane list, verified rather than inherited.* The earlier list named seven
lanes; the pin's first run over the unchanged tree found the install sites
directly: `run-b1-fgs-publish.sh`, `run-b3-real-gps.sh`,
`run-b5-permission-revocation.sh` (twice), `run-b6-location-provider-toggle.sh`,
`run-b8-clock-skew.sh`, `run-b9-network-reconnect.sh`, `run-kp-rotation.sh` and
`run-m7-background-catchup.sh` (twice), plus the runner's own copy. Three
corrections came out of it. B5's Phase 6 reinstall is a second FRESH install
the list had missed — ACT 1's drive teardown uninstalls the package, so the
restore before ACT 2 starts from nothing. M7's C1/C2 installs are replaces over
Phase A's package, and correctly take no barrier. And B1 needed the pre-launch
barrier as well as its own: its Phase-4 barrier runs after `flutter drive` has
launched the app, for the drive's force-stop and replace broadcasts, by which
time MainActivity is already up. The independent review then found a fourth
place no install line names: `run-single-avd-scenario.sh`'s connect-flake
retry. A failed attempt's `flutter drive` teardown stops and uninstalls the app
(flutter_tools `drive_service.dart` `stop()`), so every retried attempt ran on
a fresh, unflushed and ungranted install — in all five lanes that runner
drives. The retry now restores the app through `install_app` and re-grants.

*Kept true by* two repo-guards steps. `--self-test` (its fixture count pinned by
equality as `APP_INSTALL_SELF_TEST_FIXTURES`) drives the library against a stub
`adb` and `timeout`;
`--check-installs` fails when any lane installs the app another way (R1),
redefines the library's functions (R2), or talks to adb and launches the app
with `flutter drive`, `flutter test` or `flutter run` without also installing
through it (R3) — the case where the launcher's own install would be the
unflushed fresh one. Shell is read through a small lexer that tracks `$( … )`
inside double quotes, because drive-log-lib.sh's string stripper does not and
would have read `out="$(adb -s "${d}" install -r "${a}")"` as two strings.
Mutations confirmed: re-adding a bare install to B3 or B9, removing B8's
install, or installing inline in a workflow reds the pin; making the barrier
best-effort, dropping `--flush-broadcast-loopers`, removing or tightening the
bound, barriering a replace, trusting an unchecked install, disabling R2 or R3,
or deleting a fixture reds named fixtures. The pin is lexical, and the library
lists what it cannot see. The runner's own `--self-test` reads its retry
branch the same way and fails if the restore or the re-grant is removed.

*Budgets, re-derived* at each workflow's drive step with every bounded wait
named, plus the ~3 min allowance e2e-android carries for unbounded adb work
(these lanes spent under 40 s on it in run 34511084722). Step caps now add 2
minutes for the emulator action's own setup and teardown: it measured 38-102 s
across the eight own-installer lanes over twelve runs (96 lane-runs; a third
over a minute) and 42-79 s across the single-AVD lanes, so the 1 minute
measured on run 34488512808 alone would not have held.

| Lane | bounded waits | deadline | step cap | job cap |
|---|---|---|---|---|
| `e2e-real-gps` (B3) | 933 s | ~~18m~~ **19m** | 30 | ~~60~~ **80** |
| `e2e-fgs-publish` (B1) | 1428 s | 28m | 38 | ~~70~~ **90** |
| `e2e-permission-revocation` (B5) | 2313 s | ~~34m~~ **42m** | ~~43~~ **52** | ~~85~~ **105** |
| `e2e-location-provider-toggle` (B6) | 1239 s | 24m | 34 | ~~70~~ **85** |
| `e2e-clock-skew` (B8) | 1413 s | ~~25m~~ **27m** | ~~35~~ **37** | ~~70~~ **90** |
| `e2e-network-reconnect` (B9) | 1445 s | ~~27m~~ **28m** | ~~36~~ **38** | ~~70~~ **90** |
| `e2e-kp-rotation` | 1737 s | ~~30m~~ **32m** | ~~39~~ **42** | ~~75~~ **90** |
| `e2e-background-catchup` (M7) | reaper by design | 30m | 40 | ~~60~~ **90** |
| `e2e-android` (poll) | 1904 s | ~~26m~~ **35m** | ~~35~~ **45** | ~~60~~ **120** |
| `e2e-android` (live-sync) | 2864 s | ~~45m~~ **51m** | ~~55~~ **61** | ~~90~~ **135** |
| `e2e-profile` (Android) | 1904 s | ~~26m~~ **35m** | ~~35~~ **45** | ~~60~~ **100** |

Struck values are the last commit's. The sums are the check's (next section);
the hand derivations first written for this table missed terms it found. The
egress guard's two probe waits are wall-clock loops that can each run one 1 s
tick past `PROBE_TIMEOUT`, and each probe's `nc -w 1` fallback went uncounted:
4 s on the three guarded lanes. strfry's ready loop is a wall-clock loop too,
and can start one more 1 s tick just before `READY_TIMEOUT`: 1 s on every lane
that starts strfry inside its deadline, 2 s on KeyPackage rotation, which
starts two. Every deadline covers the corrected sum.

B5's old 34m was short before any barrier: it counted 2 x 14 for the drives and
6 for everything else, omitting the relay restart, the app-op hold that can
outlive ACT 1's drive, the settle and the relay polls. M7's deadline is a reaper
sized from measurement, not a cover — its three drives alone are 31.5 minutes
at their bounds — and the barrier adds at most 120 s to it, once. The single-AVD
rows moved with the retry's restore: each of the runner's two retries can now
spend `INSTALL_BARRIER_SECS`, so its bounded terms are `DRIVE_TIMEOUT` + 1150 s,
not + 910; the multi-target lanes' per-target sums say so at their deadlines,
which stay reapers by design. Job caps were first checked against measured time
before and after the drive step (12 runs), which put e2e-android's poll and
e2e-profile's at 65. Measured time alone was the wrong rule: a job cap must clear
the sum of every step cap its job can run, plus the most its uncapped work has
taken, or a run whose every step is inside its own cap dies at the job cap. The
job caps in the table are sized that way, and the ordering guard's C6 enforces
it.

*CLOSED 2026-09-10 — two lines of prose in a file this change did not own:*
`scripts/ci/check_e2e_step_timeout_ordering.sh`'s header quoted the
arithmetic of e2e-android.yml (deleted) with superseded deadlines and a 1-minute setup term, and cited
"run-b1-fgs-publish.sh's 18m" (the default is 20m). Both passages now say what
the guard checks without restating numbers a later change would stale: the C2
note names the action's setup/teardown term as measured and unenforced, and the
scope note hands script-side defaults to check_e2e_lane_budget.sh.

*What only a real emulator run can confirm*: that the api-34 image answers
`cmd package wait-for-handler` and
`am wait-for-broadcast-barrier --flush-broadcast-loopers` with success (both
are in android-14.0.0_r1's source with no permission check, and B1's barrier,
without the flag, logs `flushed` in CI), how long they take on a freshly booted
guest, and that no lane now reds on them. The self-tests prove the library's
decisions, the retry's restore and the pin's reach; stubbed full runs of the
runner, B3 and M7 (not checked in) showed the sequences end to end. None of it
proves the device.

## E2E lane budgets, computed from the code — 2026-09-10

`check_e2e_step_timeout_ordering.sh` enforces deadline < step cap < job cap;
nothing enforced that the deadline covers the harness's own worst case. Every
false sum in the two rounds above — the poll lane's 25 min that left out the
route and Wi-Fi waits, the guard's probes, the kill-afters; B5's 34 min that
left out its tail, settle and polls — was found by a person reading the
arithmetic.

*What landed.* `scripts/ci/check_e2e_lane_budget.sh`, with
`scripts/ci/e2e_lane_budget.manifest`, wired into repo-guards.yml as the check
and its `--self-test` (case count pinned by equality). An awk analyzer reads
each script a lane's deadline runs and turns every wait it can reach into a
site; the manifest must claim each with a charge written in the script's own
`readonly` constants; the check evaluates those from their definitions and
from the env the workflow passes, sums the charges, adds the one
`UNBOUNDED_WORK_ALLOWANCE_SECS` (180 s, declared in the check, not per lane),
and requires the sum to fit the deadline — both sides of a `live_sync`
expression. What counts as a wait, what makes a claim acceptable, how reaper
and macOS lanes are declared, and what it cannot see are stated once, in the
check's header. A second reading of every reachable line (app-install-lib.sh's
lexer, with its own command recognition) must not see more waits than the
analyzer read, and the lane set must match the ordering guard's count.

*Independent reviews* shaped it. The first two found it too trusting in
ways that could pass a short lane — a loop's charge checked for naming its
bound rather than covering it, constants read without proof nothing reassigns
them, input defaults read as exact, `within` able to hide any wait, a `poll`
watching a job nobody charged. The third reproduced 30 more inputs with a
wrong verdict, none present in the tree: waits the analyzer dropped (a script
run by its path, a library sourced through a variable, a function with a
subshell body or defined inside another, EXIT traps written as strings, a
backslashed or flag-prefixed command, `adb shell sleep`, `bash <<EOF`), loops
it misread (an `||` header, a deadline variable set twice, a counter moved by
two steps or both counted and clocked, a `shift` before an alias), values it
misread (a readonly built from a mutable name, a default overridden only on a
later line, word splitting in target counts, `timeout 0`), workflow env it
dropped (an `env:` with a comment, deeper keys, job env after the steps,
`NAME<<EOF` in GITHUB_ENV, a falsy middle value in `c && '' || B`), joins it
missed (`wait %1`, a copied PID), a too-broad `--self-test` exclusion, a
retry site counted as a second drive, and a second reading that compared
lines, not counts. The same review found one in the ordering guard: its
case-sensitive match on the emulator action's owner would have dropped a lane
written `ReactiveCircus/…` (the action's own spelling) out of both guards — six
false-green classes in all, five here and one there. Each is now a rule with a
fixture; a library function calling another library's waiting function, and a
wait at a library's top level, are refused rather than modelled. The self-test's lane sums are
computed from the fixture's constants and the allowance, and its case count is
pinned by equality in the check (`LB_SELF_TEST_CASES`). Rules were
mutation-tested one at a time, each removal turning its own fixture red.

*The numbers, as computed on 2026-09-10* (bounded waits + 180 s allowance):

| Lane | bounded | worst | deadline | headroom |
|---|---|---|---|---|
| B3 real GPS | 933 s | 1113 s | 19m | 27 s |
| B1 FGS publish | 1428 s | 1608 s | 28m | 72 s |
| B5 permission revocation | 2313 s | 2493 s | 42m | 27 s |
| B6 provider toggle | 1239 s | 1419 s | 24m | 21 s |
| B8 clock skew | 1413 s | 1593 s | 27m | 27 s |
| B9 network reconnect | 1445 s | 1625 s | 28m | 55 s |
| KeyPackage rotation | 1737 s | 1917 s | 32m | 3 s |
| e2e-android poll / live-sync | 1904 / 2864 s | 2084 / 3044 s | 35m / 51m | 16 s |
| e2e-profile (Android) | 1904 s | 2084 s | 35m | 16 s |

No lane is too short; KeyPackage rotation's 3 s is the thinnest margin, and any
wait it gains will red it here. *(These are 2026-09-10's figures; the MDK v0.10.4
migration has since changed several of these lanes and the manifest — the
integration lane now runs eight targets — so read the check's own output for
today's.)* The derivations at the drive steps carry the
same numbers. The four aggregate lanes are declared `reaper` and accepted only
because what makes them so is still true: each runs several drives, counted as
unconditional drive sites per target (integration 7, relay customization 4 —
its rc-124 retry is not a target — flakiness-stress 10 at its default
iterations, M7 3), its full worst case exceeds its deadline (10351 s, 14684 s,
24310 s and 4729 s against 25m, 25m, 310m and 30m), and one drive's bound
(630 s; 1230 s for flakiness-stress) stays below it, so a per-drive timeout can
fire before the aggregate one. The six macOS retry steps are declared
`unbudgeted`, accepted only while they run on a macOS runner and their harness
launches `flutter test` with no bound of its own.

*Mutations on the real tree*, each red and each restored byte-identically
(`sha256sum -c`): B3's `DRIVE_KILL_AFTER_SECS` 30 -> 60 reds e2e-real-gps
(1143 s > 1140 s); a bare `sleep 60` in run-b8-clock-skew.sh and a `sleep 5` in
run-b9's EXIT trap each red as an unclaimed wait; e2e-kp-rotation's deadline
32m -> 31m reds (1917 s > 1860 s) while the ordering guard stays green on the
same change; strfry's ready charge without its last tick reds (the loop can
spend 61 s); run-b9's `AIRPLANE_READBACK_SECS` without `readonly` reds;
`B3_DRIVE_TIMEOUT` from an input's default reds; e2e-android's
`HAVEN_DRIVE_TIMEOUT` on a second condition reds; a flow-style `env:` stops the
check (rc 2).

*What it cannot see* is listed in the check's header (a wait behind `eval` or a
`bash -c` string, a command in a variable, `coproc`, `set -a`, multiplicities a
claim asserts, a counted loop's body paths, a `timeout` child ignoring
SIGTERM); the manifest names two more: a tag-valued `vars.STRFRY_IMAGE`
(strfry's pull inside a deadline is excluded because a digest-pinned local
image skips it) and the xtables lock (the guard's `iptables -w` waits only on
another holder, and none runs while it installs). The step cap's term for the
action's own setup and teardown is measured, not bounded, and the ordering
guard says so. The allowance is an estimate. mawk was not run locally: the awk
is written to POSIX and verified with `gawk --posix` and plain gawk, also under
a comma-decimal locale; the check logs which awk ran, so CI's first run shows
whether its awk is mawk.

*The SIGPIPE flake this work tripped over* — `run-single-avd-scenario.sh
--self-test` dying with rc 141 when its fixture 8 read a pipe with an `awk` that
`exit`ed early — is fixed there: the reader drains. None of this check's
pipelines ends in an early-exiting reader, and the ordering guard's two
(`… | grep -qv -- --self-test`, which a SIGPIPE turned into a silently skipped
workflow) now read their input to the end.

**CLOSED** (both were open when this section was written):
- `setup-network-guard.sh`'s probe wait read
  `read_dmesg | grep -aF <prefix> | grep -qaF <needle>` under `pipefail`, where
  the middle `grep` could die of SIGPIPE after the last one found the needle,
  and `start-strfry.sh`'s `docker logs … | grep -q '^strfry error'` had the
  same shape the other way. Both now search a captured string instead of a
  pipe; each script says why at the site.
- The poll cap of e2e-android.yml (deleted) was sized from measured time below its own step
  caps. Every lane's job cap now clears the sum of its step caps plus its
  measured uncapped time, derived at the job cap, and the ordering guard's C6
  fails a job that does not — or that does not declare that time.

## Power-efficiency P1 review pass, 2026-09-03 — four items carried here

Four independent reviews of `docs/POWER_EFFICIENCY_PLAN.md` §5.1 (Phase P1) as
landed. Most of what they found belongs to that plan and was corrected in it —
one live cross-packet defect, three claims that outran their evidence, one
undeclared test drop, four stale citations; §5.1's LANDED RECORD carries all of
them. Four findings are *not* P1's to fix, and are carried here instead. Three
are guard-quality gaps of the kind Workstream A exists for; the fourth is an
internal contradiction in `haven-core` that is not a shipped leak.

| # | Item | Status |
|---|---|---|
| CI-R7 | `check_android_location_power.sh` self-test fixtures assert the RETURN CODE only, never the failure message — and two of them trip the same message, so a check-numbering regression is invisible | **OPEN** |
| CI-R8 | `check_location_access_gate.sh` counts its self-test fixtures and prints the count, but never pins it by equality — a deleted fixture is invisible | **OPEN** |
| CI-R9 | The OWED per-file coverage floor for `background_deferred_send.dart` exists only as prose in `coverage_floors.txt`; `check_coverage_floors.sh` has no PENDING/OWED concept, so nothing fails if the row is never added | **OPEN** |
| SEC-F6 | `relay/manager.rs` logs relay URLs at `log::debug!` three hundred lines above a policy comment stating that neither a URL nor a reason is logged. Not a shipped leak (release caps the level at `Warn`); an internal contradiction that will mislead the next reader | **CLOSED** — fix (1) below: every relay is now logged as a per-process `log_alias` handle (Security Rule 15) |

**CI-R7 — a fixture that asserts only `rc` cannot see a check swapping places
with its neighbour.** `scripts/ci/check_android_location_power.sh`'s
`self_test()` drives its fixtures through `_record()`, which compares
`want-rc` against `got-rc` and nothing else, and through `_shell()`, which
discards the guard's output entirely (`>/dev/null 2>&1`). The sibling guard the
same packet restructured does it properly: `check_engine_client_options.sh`'s
`_fixture()` takes a `want-msg` substring as its third argument (`:563-564`) and
fails a fixture whose rc is right but whose message never appeared (`:579-580`).
The gap is not theoretical here, because two fixtures — "the release is gone
entirely" and "only a comment describes the release" — both bottom out on check
(7)'s *first* `lfail`, "(7) `_onPaused` never calls `suspendStream(`". Any
future edit that makes a check-(8) fixture trip a check-(7) message (a merged
conditional, a reordered early return, a renamed anchor) keeps every rc at 1
and the self-test stays green while the guard has stopped testing what its
labels say. *Line numbers are given by identifier rather than by number for
this file: the P1 review pass is changing it concurrently — the fixture count
moved 6 → 7 while this entry was being written — so read `SELF_TEST_FIXTURES`,
`self_test()`, `_record()` and `_shell()` in the tree.* **What it would take:**
give `_record`/`_shell` a `want-msg` parameter, capture the guard's stderr
instead of discarding it, and pin every fixture to the distinguishing fragment
of its own message — for the two that share one, pin the check NUMBER prefix at
minimum, which is what makes a renumbering visible. Roughly a 25-line change to
one file, no behaviour change, and the guard's own `--self-test` proves it.

**CI-R8 — a fixture count that is printed but never pinned is a comment.**
`scripts/ci/check_location_access_gate.sh:537` declares `checked=0`, `:557`
increments it per fixture, and `:737` prints
`OK: self-test passed (%d fixtures)`. Nothing ever compares that number to an
expected constant, so deleting a fixture — the exact edit a change that cannot
otherwise be made to pass would reach for — lowers the printed count and
returns 0. The repo already has the right shape in two places:
`check_android_location_power.sh` (`local -r SELF_TEST_FIXTURES=<n>`, checked
by equality just before its success print) and `summarize-created-at-gaps.sh`'s
own `SELF_TEST_FIXTURES`. **What it would take:** one `readonly SELF_TEST_FIXTURES=<n>`
pinned at the count that exists today, one equality check before the success
print, and the same "the count is pinned by EQUALITY, not a floor" comment the
sibling carries. Under ten lines. The only care needed is that the constant is
raised in the same commit that adds a fixture, which is what makes the pin
worth having.

**CI-R9 — an owed floor recorded as prose is a floor nothing enforces.**
`scripts/ci/coverage_floors.txt:283-292` carries a nine-line comment explaining
that `lib/src/services/background_deferred_send.dart` warrants its own row, why
it could not be pinned from the P1 run (a Flutter floor's denominator is the
SDK's instrumented-line count, and the local SDK was 3.41.0 against the pinned
3.44.8), what it measured locally (81.82 %, 18/22, which would pin at 79), and
how to add it (`--repin flutter <lcov>` from a CI artifact). All of that is
correct and none of it is enforcement: `check_coverage_floors.sh` (1173 lines)
has no notion of a pending row. `--lint` (`:596-714`) checks that every row
present obeys the pin rule; nothing checks that a row that *should* be present
is. If nobody re-pins, the comment ages into folklore and the file it names —
which carries the Rule-13 commit ladder the location plane may never take — has
no floor at all, silently, forever. **What it would take:** a `# PENDING-ROW: <stack>|<path>`
directive that `--lint` parses like any other line and fails on, with a
deliberately narrow escape (an `until=<ISO date>` field, or a required
`reason=` — the point is that it expires rather than that it is comfortable).
`--lint` already reads the manifest line by line through one parser shared with
`--list`/`--repin` (`:181`), so the directive costs one branch there, one
`problems+=()` case beside `TOO-TIGHT`/`TOO-LOOSE` (`:670`, `:683`), and two
self-test fixtures (a pending row present → red; the row added → green). It
should fail loudly rather than warn: a warning in a gate this long is a line
nobody reads.

**SEC-F6 — `manager.rs` logs relay URLs in one place and states that it does
not in another.** `haven-core/src/relay/manager.rs:444` logs
`"[RelayManager] add_relay({url}): newly_added={newly_added}"` and `:462` logs
`"[RelayManager] connected to {url}"`, both at `log::debug!`, both interpolating
the relay URL verbatim (the neighbouring error arms redact only the error text,
through `redact_hex_sequences`). The publish-harvest log further down the same
file is governed by a comment at `:785-787` that states the opposite policy in
as many words: *"Counts only: which relays a device publishes to is
itself linkable metadata and a refusal is remote prose (Rule 8), so neither a
URL nor a reason is logged here (matching the per-relay fetch probe)."*
**This is not a shipped leak.** `init_app` caps the global level by build
profile — `log::set_max_level(LevelFilter::Debug)` under `debug_assertions`,
`LevelFilter::Warn` otherwise (`haven/rust_builder/src/api.rs:81-84`) — so no
`debug!` record reaches a release device's log at all, and
`check_no_key_logging.sh` is correct not to flag it (it covers key material,
not endpoint metadata). *Both `manager.rs` and
`check_engine_client_options.sh` were being edited by the P1 review pass as this
entry was written, so every line number here is anchored to its exact log or
comment text — re-derive by grep if they have moved.* It is a documentation-accuracy and
next-reader problem: the file states a policy in one place and contradicts it
in another, and the next person to add a connection-path log has two mutually
exclusive precedents to copy. **Two candidate fixes, either of which closes it:**
(1) **redact the URL to a stable per-URL index** — assign each configured relay
a small integer at pool-construction time and log `relay #2` instead of the
host, which keeps every triage question these two lines exist to answer ("which
of the configured relays failed to connect") while making the debug log carry
no endpoint; or (2) **amend the comment to scope itself honestly** — "neither a
URL nor a reason is logged here *at INFO and above*; the connect path logs URLs
at DEBUG, which release builds do not emit" — which costs nothing and is
truthful, but leaves the two precedents side by side. (1) is the better outcome
and is a contained change; (2) is the minimum that removes the contradiction.
Whichever is chosen, the invariant should end up stated once, not twice.
*(Closed: (1) was taken, as the salted `log_alias` relay handle rather than an
index — `add_relay` and the connect path log `log_alias::relay(…)`, never the
URL.)*

### Test-matcher trap: `lessThan`/`lessThanOrEqualTo` do not order `DateTime` (recorded 2026-08-31)

`package:matcher` implements the ordering matchers with the `<` / `<=` operators,
which `DateTime` does not define (it has `isBefore`/`isAfter`/`compareTo` only).
Measured on the pinned toolchain:

| assertion | result |
|---|---|
| `expect(earlier, lessThan(later))` | **fails** |
| `expect(earlier, lessThanOrEqualTo(later))` | **fails** |
| `expect(t, lessThanOrEqualTo(t))` (equal) | **passes** |

So `lessThanOrEqualTo` on `DateTime` is *equality-only*. It never passes on
unequal values, so it cannot turn a real regression green — but under
`fake_async` or an injected frozen clock, where two timestamps are routinely
identical, it passes trivially while proving nothing about ordering. That is the
silent-weakness case, and this repo injects clocks nearly everywhere.

Use `isBefore` / `isAfter`, or compare `.difference(...)` (a `Duration`, which
does define the operators). Swept 2026-08-31: every ordering assertion in
`haven/test` is on `int` or `Duration` — none is on `DateTime` — so nothing is
weak today. Found while writing the P2a-1 interval sweeps, where an assertion
was silently weak until it was switched to `isAfter`.

## Power-efficiency P2a review pass, 2026-09-04 — two items carried here

Two independent reviews of `docs/POWER_EFFICIENCY_PLAN.md` §5.2 (Phase P2a) as
landed. Most of what they found belongs to that plan and was corrected in it —
one live BLOCKER (the watchdog's early returns latched the in-flight slot, so
background sharing published once per backgrounding and then stopped), a missing
current-consent gate on the standing registration, a wake lock released out from
under the teardown drain, an unpinned `onEngineCreate`, three oracles that could
not fail, and three internal contradictions; §5.2's REVIEW ROUND record carries
all of them. Two findings are *not* P2a's to fix, and are carried here instead; both are
bounds that the plan states more confidently than the code earns. A third
(CI-R19) was added on 2026-09-04 when the B1 lane fix pass landed step (8) and
moved the lane's timeouts out from under a citation elsewhere.

| # | Item | Status |
|---|---|---|
| CI-R17 | `kMinFixRequestInterval` (31 s) sits below AOSP's `NO_FIX_TIMEOUT` (60 s), so at the floor the framework arms no give-up alarm and an indoor search is bounded only by Haven's ≤ 72 s watchdog re-aim. D3 (vii)'s "≈ 60 s per interval" residual is optimistic there, and the floor is reachable in ordinary operation | **OPEN** |
| CI-R18 | `PublishWakeLock` is a Kotlin `object` holding one process-wide, non-reference-counted lock, while the plugin destroys and recreates the task engine with the dying isolate's teardown drain still running — so that drain's `release()` can drop the new cycle's hold | **OPEN** |
| CI-R19 | `check_e2e_step_timeout_ordering.sh:73` cites B1's per-drive default as 18 m; it is 20 m after the forced-idle phase landed. Comment-only — the guard is GREEN either way, because it deliberately reads workflow-declared values and not script defaults | **CLOSED 2026-09-10** (see its section) |

**CI-R17 — the floor is under the timeout, and the plan's own §2.2 says what
that costs.** `kMinFixRequestInterval` is 31 s (declared in
`haven/lib/src/constants/location.dart`, cited by symbol under CI-R22's rule
because the line this row used to name has since drifted into the
`kStationaryConfirmMaxAge` region), derived from
`LocationProviderManager.MIN_REQUEST_DELAY_MS` + 1 s — the S+ threshold above
which a request is duty-cycled at all. §2.2 of the plan records the *other*
AOSP threshold on the same request: a request `>= NO_FIX_TIMEOUT` (60 s,
`GnssLocationProvider.java:223`) arms a give-up alarm, and only without HAL
`CAPABILITY_SCHEDULING`. Below 60 s no give-up alarm is armed at all, so on a
non-scheduling HAL the chip runs at 1 Hz until a fix arrives — the framework
never ends the search. What ends it instead is Haven's own `onRepeatEvent` at
`kBackgroundRepeatInterval` (72 s), whose re-aim replaces the registration. So
for the duration of a floored interval the request runs CONTINUOUSLY for up to
`kBackgroundRepeatInterval` (72 s), rather than the "≈ 60 s per 72–168 s
interval" D3 (vii) states, and D3 (vii) has been qualified accordingly. That is
a **100 % duty by definition** of the platform's sub-threshold behaviour — the
same figure `kMinFixRequestInterval`'s own doc states definitionally ("runs the
request CONTINUOUSLY at HIGH_ACCURACY — the 100 % GNSS duty cycle") — and **not**
an E-A1 duty input, i.e. not an estimate of anything. Phrased that way from
2026-09-09 so it cannot be read as a model-E output; `scripts/ci/check_estimate_integrity.sh`
treats a percentage beside a unit of time as an energy claim needing attribution,
and a definitional statement is what earns the exemption rather than a tag.

**It is reachable in ordinary operation, which is why it is a backlog item and
not a footnote.** There were TWO routes to it; this row originally named only
the multi-circle one below. The second was a single-circle defect, found and
CLOSED on 2026-09-10 (CI run 34511084722): for a circle already OVERDUE the
planner took its past due-time as the planned publish, aiming the next fix early
by the overdue amount — about 25 s, clamped up to the 31 s floor — so a circle
published 4 s later sat on a request well under the 62 s the P2a contract
requires. `background_location_task.dart` now never plans a publish before the
instant it plans it, and two host tests pin that. The multi-circle route
remains, and is what keeps this row OPEN. It binds when
`earliestDue - now <= kMinFixRequestInterval + kBackgroundFixLeadTime` = 41 s,
and a sibling due within `kBackgroundFixHorizon` (30 s) is published by the same
cycle rather than waited for — so the band that actually produces a 31 s request
is a sibling due 31–41 s out. Against a per-circle interval drawn uniformly from
[72, 168] s that is an 11 s band in a 96 s span, i.e. **≈ 11 % of cycles at two
circles**, rising with circle count. (Stated as the arithmetic of independent
uniform draws, which is the model `per_circle_due_tracker.dart` implements; it
is not a measurement, and no measurement is available — see the hardware
constraint in §2.5 of the plan.) **What it would take:** the honest options are
(1) *measure* — an Android handset under `POWER_MEASUREMENT.md` §5, which is the
same un-park condition P2b waits on, so this rides along rather than needing its
own campaign; (2) *raise the floor on the no-fix path only* — give
`nextFixRequestInterval` one more input (did the previous cycle consume a
delivery?) and floor a no-delivery re-aim at `NO_FIX_TIMEOUT + 1 s` so the
framework's give-up alarm is armed exactly when the search is the thing being
bounded, which the pure function can carry and the existing exhaustive sweep in
`background_fix_request_test.dart` can pin; or (3) *accept and document*, which
is what has been done to D3 (vii) as an interim. Option (2) is not free of the
argument that put the floor at 31 s: D3 (iii) rejected a 62 s floor precisely
because it starves a sibling due 31–71 s later by up to 41 s, so any raise has
to be conditional on "no delivery arrived", never unconditional, and the gap
proof has to be re-derived over the conditional.

**CI-R18 — a process singleton against an engine lifecycle that overlaps.**
`haven/android/app/src/main/kotlin/com/oblivioustech/haven/PublishWakeLock.kt:34`
declares `object PublishWakeLock`, with one `lock` field for the whole process,
created `setReferenceCounted(false)` (`:98`) and released unconditionally at
`:106`. That is correct for one isolate. It is not correct across two, and the
plugin creates two: `flutter_foreground_task-9.2.0`'s
`ForegroundService.createForegroundTask()`
(`android/src/main/kotlin/com/pravera/flutter_foreground_task/service/ForegroundService.kt:461`)
calls `destroyForegroundTask()` (`:477`) and then **immediately** constructs a
new `ForegroundTask` with a new `FlutterEngine`, while
`ForegroundTask.destroy()` (`ForegroundTask.kt:155`) hands Dart's `onDestroy`
off through `backgroundChannel.invokeMethod(ACTION_TASK_DESTROY, …) { flutterEngine.destroy() }`
— asynchronously — and returns. The old isolate's bounded teardown drain
(`background_location_task.dart` `onDestroy` → `_drainAndTearDown`) is therefore
still running, under the lock, when the new engine's first cycle can already
have acquired it. The old isolate's `finally` then calls `release()` on the same
process-wide lock and the new cycle continues with no CPU hold.

**Reachable from three places**, all in the plugin's `when (action)` block
(`ForegroundService.kt:153`): `API_START`, `API_RESTART`, and the OS's
`RESTART`/`REBOOT`. Haven reaches the restart through
`requestSessionHandover`'s `restartService` (`mls_session_handover.dart:221` →
`service_providers.dart:162` → `BackgroundLocationManager.startService`), whose
`isRunningService` guard is not a defence here: the flag can already read false
while the dying isolate is inside its drain. **A Dart depth counter does not
cover it** — the two counters would live in two isolates, each correct about
itself. Today the consequence is bounded, because P2a keeps the plugin's
permanent `PARTIAL_WAKE_LOCK` and that is what actually holds the AP; it becomes
a silent stall rather than a lost hold in P2b, which removes exactly that lock.
**What it would take:** key the native state per engine. `onEngineCreate` already
receives the `FlutterEngine`, so the smallest correct shape is a per-engine
handler instance owning its own `WakeLock`, installed on that engine's channel,
instead of `setMethodCallHandler(this)` on the singleton — a release can then
only ever touch the lock its own isolate took, and an engine that dies without
releasing is still covered by `MAX_TIMEOUT_MS`. Two follow-through details: the
`attach(context)` `PowerManager` can stay on the singleton (it is stateless), and
B1's `dumpsys power` oracle must be re-checked against the transient state where
two `Haven:publish` rows exist, since it asserts an `ACQ=` age per row rather
than a count. A guard fixture that reds a `lock` field on the `object` itself is
what keeps the shape from coming back.

### CI-R19 — a stale harness-default citation in `check_e2e_step_timeout_ordering.sh` (recorded 2026-09-04) — CLOSED 2026-09-10

*Closed by the durable version below:* the comment no longer cites script
defaults by value at all, and `scripts/ci/check_e2e_lane_budget.sh` now reads
every script's `*_DRIVE_TIMEOUT:-` default (and every other wait constant) from
its definition as a term of the lane's worst case, so a changed default changes
a verdict rather than a comment. Original entry:

`scripts/ci/check_e2e_step_timeout_ordering.sh:73` names B1's per-drive default
as `run-b1-fgs-publish.sh's 18m`. It is **20 m**
(`tooling/e2e/ci/run-b1-fgs-publish.sh:1938`, `DRIVE_TIMEOUT="${B1_DRIVE_TIMEOUT:-20m}"`),
raised by the B1 lane fix pass together with the forced-idle phase (drive target
10→14 m, drive 18→20 m, deadline 25→28 m, step 35→38 m).

**The guard is GREEN either way, and that is the point of the entry rather than
an excuse for it.** The citation sits in the guard's "Scope and boundaries"
comment, which exists to say that harness-script defaults are deliberately NOT
parsed — C4 checks a value only where a workflow declares it, so coupling the
guard to script internals would rot on the first refactor. Verified: the guard
passes on the current tree (37 emulator/simulator steps, 19 drives, `inner <
step < job` in all of them), and the workflow-declared values it does read
(`e2e-fgs-publish.yml` (deleted): 20 m drive, 28 m deadline, 38 m step) are the new ones
and are consistent. So this is a documentation-accuracy defect in a comment, not
a gate failure — but it is the kind that teaches the next reader a wrong number
about a lane whose bounds were just re-derived, which is exactly what §73's
paragraph is there to prevent.

**What it would take:** one word. Change `18m` to `20m` on that line. The
durable version costs a little more and is worth considering while the line is
open: the comment cites three script defaults by value
(`run-integration-tests.sh`'s 10 m, this one, `run-single-avd-scenario.sh`'s
20 m), and nothing keeps any of the three honest. Either drop the values and
name only the scripts — the paragraph's argument does not need them — or, if
they earn their place as orientation, add a one-line reader that greps each
named script for its `*_DRIVE_TIMEOUT:-` default and reds a mismatch, which
turns three decorative numbers into three pins.

## Power-efficiency P3 doc/manifest pass, 2026-09-04 — four items carried here

Found while writing WP3-6 (the docs + privacy-manifest packet of
`docs/POWER_EFFICIENCY_PLAN.md` §5.3) against the code the earlier P3 packets
landed. Neither is a live user-visible defect and neither blocks P3; both are
the shape this backlog exists for — something that reads as proved and is not.

| # | Item | Status |
|---|---|---|
| CI-R20 | `IosLocationStreamStatus.alwaysConfirmed` is parsed from a key the native stream handler never emits, so it is `false` forever — dead, and misleading to the next reader, with a green test that appears to cover it | **FIXED 2026-09-04** |
| CI-R21 | `docs/POWER_EFFICIENCY_PLAN.md` §5.3's traffic-shape claim ("a re-sent stationary fix serialises to the same length as a fresh one at the same coordinate") has no test: the Rust `resent_fix_payload_has_identical_shape` the plan specifies was never written, so `INV-L-IOS-PUBLISH-INPUT-BEST-PROFILE-ONLY` cannot and does not cite it | **OPEN** |
| CI-R23 | `locationSettingsIosCatchUp` ships in 13 locales, is pinned by two copy-tie tests, and renders NOWHERE — the settings page deliberately drops it, and no other widget picks it up | **FIXED 2026-09-04** |
| CI-R22 | Line citations into `docs/M7_BACKGROUND_SHARING.md` and `docs/BACKGROUND_SHARING_FAILURE_ANALYSIS.md` no longer land on what they name — both files grow with every phase. Five `M7:<line>` and about a dozen `FA:<line>` refs survive in `POWER_EFFICIENCY_PLAN.md`'s P0/P1/P2a/P4 change lists, plus one in a Dart test comment | **OPEN** (cosmetic) |

**CI-R20 — a field that can only ever answer one way.**
`HavenLocationStreamHandler.status()`
(`haven/ios/Runner/HavenLocationStreamHandler.swift:271-281`) returns exactly six
keys: `running`, `allowsBackgroundLocationUpdates`,
`showsBackgroundLocationIndicator`, `profile`, `authorization`, `backgrounded`.
It does **not** return `alwaysConfirmed` — that predicate is owned by
`HavenBackgroundSessionHandler`, which exports it on its own channel
(`HavenBackgroundSessionHandler.swift:270`), and which is what the lanes and the
settings copy actually read. But the Dart side of the *stream* channel declared
the field and parsed it anyway — constructor, declaration, the
`IosLocationStreamStatus.unknown` reading, and
`alwaysConfirmed: _boolOr(raw['alwaysConfirmed'], fallback: false)` in
`status()` (`haven/lib/src/services/ios_location_source.dart`, then at :149,
:186, :160 and :499). Because the key is never sent, the fallback was the only
branch that ever ran: the field was `false` on every real device, in every
tier, forever.

What made it worth an entry rather than a shrug was the test.
`haven/test/services/ios_location_source_test.dart` (then at :846, 'status
parses the native map') fed a fake map that DID contain `'alwaysConfirmed':
true` and asserted the parse returned `true` — so the reader saw a covered
field, the coverage report agreed, and nothing anywhere failed. That is
precisely the "passes, executes nowhere" shape §"Cross-cutting note" describes.
It was also a trap with a direction: a reader who reached for the field on the
stream status — it was right there, and named the same as the predicate the
policy turns on — silently got `false`, i.e. the bar posture, for a
confirmed-Always user.

**FIXED 2026-09-04 — option (a): one predicate, one carrier.** The field, its
`unknown` reading, its constructor parameter and its parse line are gone from
`IosLocationStreamStatus`, as are the two test constructions that only existed
to satisfy the required parameter
(`haven/test/mocks/fake_ios_location_source.dart`,
`haven/test/services/geolocator_location_service_test.dart`). No Dart or Swift
reader was lost with it: the only production read of a stream-status field is
`(await _iosSource.status()).backgrounded`
(`haven/lib/src/services/geolocator_location_service.dart:921`), the sentence
selector reads `IosBackgroundSessionStatus.alwaysConfirmed`, and the field was
never logged, serialised or asserted outside the vacuous test. The Swift side
was NOT touched — emitting the key would have created the second carrier this
entry argues against. The class doc now records why the predicate is absent, so
the next reader reaching for it finds the reason instead of the field.

The vacuous test kept its real half and lost its fabricated one: `'status
parses the native map'` now feeds exactly the six keys the handler emits, and a
second posture (`'status reads every key from its own key'` — When-In-Use,
background sharing off, so `allowsBackgroundLocationUpdates` is false while
`showsBackgroundLocationIndicator` is true) gives every key a value pair no
other key shares. Three of the six flags share a `false` fallback, which one
posture alone cannot separate: with two, a parse that drops a key or reads a
neighbour's reddens at least one. The fail-closed tests gained the two branches
nothing pinned — `running`'s fallback (the missing-key map now carries a single
correctly-typed `authorization`, which both proves the map was read and leaves
`running` absent) and `authorization`'s `'unknown'` fallback under a
wrong-typed value.

Verified by mutation, not by inspection: eleven single-edit mutations of the
parse — dropping a key, reading a neighbour's key, and flipping each fallback,
for all six fields — were applied one at a time and each reddened at least one
test (43 pass in the file, 1244 in `test/services/`, analyzer clean).

*Related, and deliberately NOT a defect:* the settings page's indicator sentence
is selected from `IosBackgroundSessionStatus.alwaysConfirmed`
(`haven/lib/src/providers/service_providers.dart:166-173`), never from the stream
handler's resolved `showsBackgroundLocationIndicator`. That is the safe
direction and must stay: the stream status degrades to
`IosLocationStreamStatus.unknown` on an unreadable channel, whose
`showsBackgroundLocationIndicator` is `false`, so a selector keyed on it would
show the *arrow* sentence to a user who is looking at a *bar*. The session
status degrades to `alwaysConfirmed: false`, which selects the bar sentence — an
over-warning, which is the harmless direction.
`haven/test/lints/ios_indicator_copy_accuracy_test.dart` pins the selector
against `backgroundActivitySessionHeld`; keying it on the stream handler's flag
is now structurally impossible, because CI-R20's fix left no such flag to key
on.

**CI-R21 — an unproven claim in a plan that is otherwise pinned.**
`docs/POWER_EFFICIENCY_PLAN.md` §5.3's "Traffic-shape proof (no ratchet)" block
specifies a Rust test, `resent_fix_payload_has_identical_shape`, asserting
`serde_json::to_vec(resent).len() == serde_json::to_vec(fresh_same_coordinate).len()`
for a `LocationMessage`, with the honest residual that length varies with the
coordinate VALUE in every version, so the claim is "a re-send adds no signal",
never "no signal in size". Grepped 2026-09-04: no such test exists anywhere in
`haven-core`, and no Dart test asserts the equivalent. The rest of the block is
sound without it — the profile switch is a property write that publishes nothing
and opens no socket, and the publish instants come from three unchanged drivers
— so this is a missing *pin*, not a wrong claim. The manifest entry P3 added
(`INV-L-IOS-PUBLISH-INPUT-BEST-PROFILE-ONLY`) therefore does not state the
equal-length property at all and cites no such test, rather than citing one that
does not exist.

**What it would take:** write the test in `haven-core/src/location/types.rs`'s
test module (where `LocationMessage`'s serialisation already lives), then add
both the sentence and the citation to the invariant in the same commit. Roughly
fifteen lines; the reason it is carried here rather than done in WP3-6 is that
that packet owns `docs/**` only.

**CI-R22 — line citations into a file that keeps growing.** WP3-6 converted every
`M7:<line>` reference in the parts of the plan it owns into a stable descriptor
(a section, or a changelog entry named by its date), because M7 gained ~150 lines
in P3 alone and every numeric reference into it had already rotted. Five remain,
all inside earlier phases' change lists, and all verified wrong on 2026-09-04:
`M7:1209-1254` (§5.1), `M7:57-61` and the `§D Android (:212-228)` pair (§5.2),
`M7:764` and `M7:433-441` (§3 D3/D4). `M7:3-8` is the one that still lands
(`liveSyncEnabled` is named on line 7), though its siblings `:332-336` and `:462`
in the same row do not. The same applies to `FA:<line>` refs, which WP3-6 also
converted where it owned the sentence and left elsewhere — and to one outside the
plan entirely: `haven/test/services/geolocator_location_service_test.dart:1774`
opens with "The FA:218-222 hole", whose bullet is still there and is now marked
CLOSED, but no longer at those lines. That one is in `haven/**` and outside this
packet's ownership.

**What it would take:** the same conversion, five times — name the section or the
dated changelog entry instead of the line. Not done here because those rows are
historical records of what an earlier phase edited, and re-deriving "where §D sat
when P2a was written" is not a meaningful answer; the honest fix is to stop
citing lines into this file at all. The general rule worth adopting: a citation
into a living document names a heading, never a line.

**CI-R23 — a sentence translated into thirteen languages that no user can
read.** P3 split the iOS reliability card and moved the catch-up sentence out of
`locationSettingsIosGuidance` into its own key so it could render last. It then
turned out that the card renders only under `IosAuthStatus.always`, where the
sentence's inducement ("grant Always so Haven can catch up after iOS closes the
app") is addressed to nobody — every reader of the card already holds Always —
so `location_settings_page.dart:335-343` deliberately does not compose it in, and
argues the point well. The cohort the inducement IS for reads it from
`locationSettingsIosLimitedNote` instead, which does render. What is left is a
key that exists in `app_en.arb` plus twelve translations, is asserted by
`haven/test/lints/ios_indicator_copy_accuracy_test.dart` and
`haven/test/l10n/location_settings_copy_accuracy_test.dart`, and is cited by
`INV-L-IOS-WAKES-RECEIVE-ONLY` as an assertion key — a promise with proofs, a
translation round, and no surface.

The citation is deliberate and should stay: the sentence is the cleanest
statement of the receive-only claim, and binding it now means a future widget
that renders it inherits the invariant instead of re-deriving it. But a string
nobody sees is not a disclosure, and the manifest must not be read as though it
were. **What it would take:** either render it where it is true and useful (the
honest candidate is under a confirmed Always, restated as a fact rather than an
inducement — "Haven can catch up on your circles after iOS closes the app" —
which would also give the card its third sentence back), or delete it across
thirteen locales with its tests and its manifest citation. Do not leave it in
this state indefinitely; that is how the 85 `privacy*` keys got where they were.

**FIXED 2026-09-04 — deleted, not re-rendered.** The owner took the second
option. The key and its `@description` are gone from `app_en.arb` and from the
twelve translations, the generated `app_localizations*.dart` are regenerated in
step, and `INV-L-IOS-WAKES-RECEIVE-ONLY` now cites `locationSettingsIosLimitedNote`
alone as its assertion key. No coverage moved with it: the note renders under
While-In-Use — the one cohort the advice was ever addressed to — and states the
same limit more completely ("Choose 'Always' … so Haven can also catch up …
after iOS closes the app. Your own sharing resumes when you reopen Haven"),
while the invariant's disclosure key `locationSettingsIntro` renders in every
state and says the receive-only half outright ("background wake-ups only fetch
your circles' locations, they never send yours"). The two `non_arb_claims`
carriers are untouched.

The ratchet needed no `ratchet_override`, and adding one would have reddened the
gate as stale: `enumerate_weakenings` filters dropped assertion keys through
`still_in_arb`, so a key deleted from the ARB is never enumerated — the same
path the 2026-08-29 `privacy*` removal took, and what the function's own header
describes. Confirmed empirically against `HEAD` before staging: green with no
override.

Of the three test files that pinned the key, two kept every guarantee they
still had. `test/l10n/location_settings_copy_accuracy_test.dart` kept its
termination-claim case with the note half only (renamed to *'the While-In-Use
note keeps the termination claim'*, and the manifest citation renamed with it),
so all thirteen locales are still asserted to name "Always" and to say the app
is closed. `test/lints/ios_indicator_copy_accuracy_test.dart` lost only the
byte-identity pin on the deleted sentence; every vocabulary, battery-promise,
pause/timer and breadcrumb scan still covers the four surviving keys.
`test/pages/settings/location_settings_page_test.dart` lost case 25, which
asserted the card never composes the catch-up sentence — its subject no longer
exists, and the promise it guarded is held more strongly by cases 19 and 20,
which assert the composed paragraph by EQUALITY in both indicator states and
therefore fail on ANY third sentence, inducement or not. That reasoning was
moved into the group header so the next reader does not re-derive it.

**Superseded 2026-11-26 (owner-directed, OD-R1).** `INV-L-IOS-WAKES-RECEIVE-ONLY`
is deleted, under a `ratchet_override` naming exactly
`INV-L-IOS-WAKES-RECEIVE-ONLY.deleted`, because an iOS location relaunch under
Always with the current background disclosure now resumes the user's own
sharing. Its assertion keys (`locationDisclosureBackgroundIos`,
`locationSettingsIosLimitedNote`), its disclosure (`locationSettingsIntro`) and
its Info.plist claim moved whole to
`INV-L-IOS-RELAUNCH-RESUMES-ONLY-UNDER-ALWAYS-AND-CURRENT-CONSENT`, beside a new
cross-platform `INV-L-RESUME-NEEDS-CURRENT-DISCLOSURE`. The note's localized pin
is renamed *'the While-In-Use note says what 'Always' resumes and what it
needs'*: every locale must still name "Always" and say Haven is closed, and now
must also name its unit for metres and must no longer carry its words for the
retired "catch up on your circles" clause, so a translation left on the old
note is red. The consent/intro tie in
`test/lints/background_claim_accuracy_test.dart` now compares the resume claim
(Always, movement, not guaranteed, the first unlock, the While-Using limit) over
the intro's iPhone sentences, and its self-tests catch the old receive-only
sentences as now false.

## Owner decisions from the CI-harness hardening round — 2026-09-22

The round (commits 548d4f5 and 12fce46 plus the follow-up staged the same day)
closed with eight decisions handed to the owner. Five were implemented at once:
the CLAUDE.md sentence for the iOS background-publish lane's toggle-off proof;
the Security Rule 13 clause that an `Err` from `confirm_published` is not a
publish failure; `distributionSha256Sum` for gradle-8.14-all in
`gradle-wrapper.properties` (checked against both `services.gradle.org`'s
`.sha256` and the human-facing gradle.org/release-checksums page); the log
scanner's rule for a relay host that `dart:io` spells as `https://` when a
WebSocket dial fails; and the future-dated location timestamp (a peer with a
fast clock could pin its marker). The three below are deferred or declined, each
with the reasoning so it can be picked up cold.

### DEFERRED · Send-path eviction with live sync off

**What.** An eviction (a peer's SelfRemove commit) that the engine surfaces
during one of this device's own sends is recorded as owed
(`owe_removal_publish`) and only a foreground live-sync burst redeems it
(`redeem_removal_deferrals`, `live_sync/session.rs`). A build with
`HAVEN_LIVE_SYNC=false` has neither the redeemer nor the reporter, so the
commit stays staged, unpublished and unreported until the next foreground
live-sync open. Recorded as an accepted residual in `haven-core/SECURITY.md`
("Publish resolution: what the engine replays, and what Haven owes it").

**Why deferred.** Closing it means `encrypt_location` returning
`Vec<CommitToPublishFfi>` alongside the ciphertext — an FFI shape change with
bridge regeneration and a Dart caller on every send plane (foreground, FGS,
deferred send). Live sync defaults ON, so today's exposure is the flag-off
rollback path only.

**When.** After Soak Phase 2 starts, as its own change: the soak rig is the
right place to prove the flag-off plane redeems within one send.

### DEFERRED · Gradle dependency verification

**What.** `haven/android/gradle/verification-metadata.xml` does not exist, so
Gradle checks no checksum or signature on anything it resolves. That is why
`release-build.yml` declares `HAVEN_GRADLE_DEPS-EXEMPT` and builds online,
from no set: the offline lanes' `gradle-deps` artifact (android-gradle-deps.yml)
would be an unverified input to the signed artifact. The distribution half is
now pinned (`distributionSha256Sum`).

**How.** `./gradlew --write-verification-metadata sha256 help` from
`haven/android`, commit the file, and keep it maintained on every dependency
bump (a stale file fails the build, by design). Then revisit the release
exemption in `scripts/ci/check_gradle_build_hardened.sh` (C5, G6).

**When.** A quiet week; it is a maintenance commitment, not a one-off.

### DECLINED · Release build through the retry wrapper

`scripts/build_release.sh` calls `flutter build` directly, so a Maven 429 in a
release run fails with no in-job retry (the only retry on that path is the
widened in-Gradle window from `haven/android/gradle.properties`). Left as is:
releases are rare, a re-run costs one cold build, and routing the signed path
through `scripts/ci/build_apk_with_retry.sh` adds a moving part to the artifact
users install. Revisit only if a release run actually hits a 429.

### DECLINED · Gradle cache on the flakiness-stress lane

`e2e-flakiness-stress.yml` (deleted) declares a C1 exemption: its job cap is already
GitHub's 360-minute ceiling with 0.8 min of headroom, less than a restore
step's 2-minute cap, so a cache would take minutes from the stress loop — the
one lane whose purpose is repetition. It keeps the classified retry and the
gradle.properties window. If the ceiling ever binds, shorten the loop rather
than remove the exemption silently.

### DEFERRED · `--segments` on the remaining multi-target lanes

`run-integration-tests.sh` and `run-relay-customization.sh` declare
`--segments drive=<targets>` on their aggregate gate. `run-m7-background-catchup.sh`
and `run-b5-permission-revocation.sh` do not, because their per-target
transcripts are written directly into `LOG_DIR` by the redirect that follows the
counter, so a count there cannot fail for the reason it would claim. Revisit
only if either lane starts staging transcripts outside `LOG_DIR`.

### DEFERRED · Sub-second `updated_at` and a round-tripping mock store

Two small items the freshness-rank review (2026-09-22) recorded rather than
fixed. The `last_known_locations` receipt instant is stored at whole seconds,
so a future-dated fix and an honest one admitted in the same second tie on
rank and the tie-break hands it to the higher sender timestamp; the latency
bound in `haven-core/SECURITY.md` already contains this and a millisecond
column would not shorten it, so there is nothing to do unless that bound is
ever tightened. `MockCircleService.snapshotLastKnownForCircle` serves an
override or nothing, never the rows the mock's own upsert kept, so the
cross-layer tests seed both sides by hand; letting the snapshot fall back to
`lastKnownRows` would state the store/cache agreement property once. Neither
blocks anything.

### DEFERRED · The cold Android build is the Rust cross-compile, not the dependency fetch

The Gradle dependency cache landed in 12fce46 on the premise that a cold
`assembleDebug` (455-946 s) versus a warm one (29-48 s) was POM traffic. The
first cached runs (nightly 35813757227, cache HIT in all three Android jobs)
disproved the attribution while confirming the purpose: zero 429s, and a first
build of 429-638 s anyway. Decomposition of the 429 s integration build, from
the job's timestamps: Gradle configuration and the CMake install 03:20:02 to
03:22:18; cargokit `rust_lib_haven` for `x86_64-linux-android` 03:22:19 to
03:23:52; `i686-linux-android` toolchain install and build 03:23:52 to
03:25:17; a second `x86_64-linux-android` build 03:25:17 onwards; then the
Kotlin compile and packaging to 03:26:24. Every later build in the same job is
33-61 s because Gradle's build cache and the Rust target directory are warm.

Two leads, both unmeasured beyond that log: every E2E lane pins
`--target-platform android-x64`, so the i686 build (and the second x86_64
one) may be avoidable — read why cargokit builds three times under that flag
before touching anything; and `Swatinem/rust-cache` covers `haven-core` and
`tooling/logscan` workspaces only, not the directory cargokit builds into, so
the Rust cross-compile is repeated on every runner. Either could take several
minutes off every Android lane. Neither is a correctness issue.

## The iOS launch gate cancelled mid-drive by the runner itself — MITIGATED 2026-12-12

7 of about 55 iOS launch-gate runs ended in the drive step with "The operation
was canceled." alone: no shutdown line, no annotation, no workflow cancel, and
the Verdict step's "the runner recorded no verdict". All seven ran runner
2.338.2. The cause, read from the actions/runner source and an upstream
reproduction, is the runner's own: its Listener cancels the job when a
run-service lease renewal fails after a good one (a null dereference in the
retry, actions/runner#4635, fixes #4671 and #4806 unmerged) or when its broker
poll fails ten times running. The gate's host-wide pf block refused the
Listener's new TCP 443 connections, so a renewal that needed one gave up 20–60
s later. That chain is inferred for these seven runs, not observed in them.

What landed: the three rules drop instead of refusing, which costs the renewal
about 320 s of unbroken block and the broker path close to an hour (each of
its ten errors is a five-attempt retry), against a 4–8 min passing drive, and exempts nothing (`docs/LAUNCH_GATE.md` "Offline"); and
the step "Read the runner's cancel cause", which runs
`tooling/e2e/ci/runner-cancel-cause.sh` over the Listener's own diagnostic log
and prints one fixed line: whether it holds a lease renewal failure, a message
loop shutdown, and a retried run-service request (a near-miss witness: a
renewal that met the block and outlasted it leaves one, though so does a
job-message fetch retried at the start). A residual cancel is no longer
anonymous. The rules are pinned by `run-launch-gate-ios.sh --self-test`, the
reader by `runner-cancel-cause.sh --self-test` (both in repo-guards).

Open:

- **Accept on CI.** One gate run must show every leg reaching its usual
  terminal screen in its usual time with the probe failing at both ends, and
  the cause step finding the Listener's log (any reading but `not found`).
  After that, 23 runs in a row with no isolated cancel would be under 5% likely
  at the old 13% rate; a cancel for which the cause step reads `not seen` on
  both paths points to another cause.
- **Sunset.** Revert to `block return` once hosted runners ship a release with
  the #4635 fix.
- **Android.** Landed on top of this change: the next entry.

## The Android guarded lanes cancelled mid-drive by the runner itself — MITIGATED 2026-12-12

4 of 485 jobs under `setup-network-guard.sh` (e2e-android poll and live-sync,
e2e-profile, its photo UI job, e2e-location-provider-toggle, the Android launch
gate's api-34 and api-35 jobs) were cancelled in the guarded step with "The
operation was canceled." alone: jobs 150796829068, 146339239054, 146290201975
and 146192849652, all on runner 2.338.2, 65–101 s after the guard went live,
with "Report egress observations" and "Remove network egress guard" succeeding
afterwards. The launch gate's api-34 job had 3 of 68, api-35 none of 68. Per
blocked minute that is about 0.23 %, ten times below iOS. The trigger is the
iOS one: the guard REJECTed TCP 80/443 with a reset for every process on the
host, the runner's Listener included. A renewal path cancel comes 20–60 s after
the first refused renewal, itself 0–60 s after whatever made the renewal need a
new connection, so under REJECT every block was exposed but its last 20–60 s.
The broker path is excluded: each of its ten errors is a five-attempt retry of
20–60 s under REJECT, plus at least 195 s of the loop's own back-off, so it
needs 395 s or more. A REJECT also reset a live Listener connection on any
INVALID-state packet, which falls past the ESTABLISHED accept to the 443 rule;
a DROP lets TCP recover, so the fix does not depend on which trigger it was.
The chain is inferred, not observed: no job log was read (Rule 15).

What landed (owner decisions 2026-12-12):

- TCP 80/443 are dropped, for v4 and v6, with nothing exempted. A dropped SYN
  hangs each attempt 60 s or more (the upstream report's measurement; on Linux
  the runner's source gives 100 s: its HttpClient `SendTimeout`, no retry
  inside the handler, and the kernel gives a SYN up only at ~127 s). A renewal
  then abandons the job only after about 320 s of unbroken block at that
  floor, 483–523 s by the source; the broker path needs ten times that. The
  longest green block measured is 437 s (api-35), so 4.1 % of blocked time is
  exposed at the floor and none by the source. Renewals pause for the block
  plus up to 60 s, at most about 550 s against a lease of about 10 min, a
  margin of about 50 s; what the server does when a lease lapses is not in the
  runner's source.
- `install` reads the verdict back (`verify_verdict`): exactly one DROP of TCP
  80 and one of 443, below both LOG rules, and no other DROP or any REJECT, in
  every family it installed, or rc 3.
- `teardown` runs `tooling/e2e/ci/runner-cancel-cause.sh` after removing both
  chains, bounded at 10 s and its status ignored, so every guarded job's
  existing `if: always()` teardown prints the reading. No workflow wiring or
  cap changed.
- Nothing on the lanes depends on a fast refusal: the app's relay connect is
  bounded at 5 s and Blossom's by `BLOSSOM_TIMEOUT`, the launch-gate guest is
  in airplane mode, the e2e guests are settled (`captive_portal_mode` 0), and
  no budgeted wait is a TCP 80/443 connect. One failure only gets slower: a tag
  in `vars.STRFRY_IMAGE` pulled inside the toggle lane's block hangs to
  docker's own timeout instead of failing at once, still a recorded gap.
- Each retransmitted SYN is a NEW flow again and logs its own EXT line, so a
  TCP 80/443 row's count in the egress summary may grow; destinations and
  marks do not change.

Pinned by `setup-network-guard.sh --self-test` (repo-guards): the whole rule
set in order through a recording `ipt_cmd`, the read-back on dumps as
iptables prints them (with or without `-m tcp`; a REJECT, a missing port, a
DROP above the LOG rules, an extra REJECT or DROP and a duplicate each
refused), `install` against a stubbed iptables (a REJECT read back in either
family is rc 3; an IPv6 chain that never installed is not read back), and the
teardown: the guard gone before the reader runs, and the step still rc 0 with
the guard removed when the reader fails, hangs past its bound or is missing.

Open:

- **Accept on CI, before merge.** One branch run of all seven jobs must show:
  the install's `G1 ok` line, so v4 and every installed v6 chain read back as
  DROP on the runner's iptables-nft; every lane at its main-branch verdict;
  every guarded step inside its green range (e2e poll 4.3–5.5 min, live-sync
  5.6–7.4, toggle 1.7–2.5, profile 2.5–3.5, profile UI 2.1–3.5, launch gate
  api-34 5.3–6.7, api-35 5.9–8.0), which is what would show `flutter drive`,
  the emulator's own threads or a root daemon waiting on a dropped connect
  where it used to fail fast; no new lost-communication or shutdown
  annotation; the egress summaries' marks unchanged (counts may grow); and on
  every job the teardown's `runner diag:` line reading anything but `not
  found`, which is also the first proof that the reader finds the Listener on
  a hosted Linux runner.
- **After merge, a sanity check, not the proof.** Zero cancels classified as
  a lease renewal failure or a message loop shutdown in a guarded step over
  541 guarded jobs (about 7 days at about 77 a day): against 4 in 485, zero
  in N has a two-sample p of (485 / (485 + N))^4, at most 0.05 from 541 on
  (832 if the two cancels at 02:32Z were one trigger; for api-34 alone, 3 in
  68, from 117). The proof is the source bound, the branch run and the reader
  classifying any residual. A cancel whose line says `seen` re-opens this
  (the fallback, exempting the runner's own cgroup with `-m cgroup --path`,
  is not proposed now); `not found` counts against the fix until explained;
  `not seen` on both cancel paths points to another cause. `run-service
  request retry seen` on green jobs with no cancel is DROP absorbing the
  trigger (a job-message fetch retried at the job's start leaves the same
  line).
- **Sunset.** Revert to `REJECT --reject-with tcp-reset` once hosted runners
  ship a release with the #4635 fix (watch #4671 and #4806). Re-measure if any
  lane's green block passes about 5 min: the floor bound starts to bite at
  320 s, and the lease margin is about 50 s at today's longest block.
