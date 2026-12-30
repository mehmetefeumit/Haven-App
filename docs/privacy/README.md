# The privacy-invariant manifest — contract

`docs/privacy/privacy_invariants.json` is the join table between **what Haven
tells the user**, **the code that makes it true**, and **the test or guard that
fails when it stops being true**. `scripts/ci/check_privacy_invariants.sh`
enforces it in the toolchain-free `repo-guards` job.

This document is the authoritative description of the contract. The schema is
the file; this is the argument for it.

## The explanatory Privacy page was removed (owner directive, 2026-08-29)

Settings → Privacy, its topic pages, and all 85 `privacy*` ARB strings in 13
locales were deleted. Keeping that prose true had become the single largest
maintenance cost in the repository, and an explanation the app cannot keep
accurate is worse than none. A different way to inform the user may be built
later; nothing here reserves this one.

What that changes, precisely:

* **No `privacy*` ARB key exists.** Rule 12 still classifies every user-visible
  claim, but the claim surface is now the consent dialog, the settings pages,
  the notifications and the banners — the strings that carry a promise *while
  the user acts*, not a page that explains the system.
* **An invariant or accepted deviation may carry ZERO disclosure keys.** That is
  a permitted, non-weakening state: the disclosure column shrank because the
  surface was deleted, not because a promise was withdrawn. Every invariant's
  `tests`, `guards` and `symbols` citations still bind, and the ratchet still
  fails on a dropped disclosure key **that still exists**.
* **No open "write this disclosure" decision survives.** Where a residual below
  says a behaviour is disclosed nowhere, that is now a statement of fact about
  the manifest, not a task. A behaviour that needs a user-visible warning gets
  one at the surface where the user acts.
* **Every mention of a `privacy*` key or of the Privacy page in the rest of this
  document is historical** — the record of what the audits found while the page
  existed. Do not treat any of it as an obligation to check or update.

## Why it exists

Workstream F audited every user-facing privacy claim in the app and corrected
the ones that had gone false. It also recorded why that was not enough:

> nothing stops a NEW claim from being written tomorrow with no invariant behind
> it.

Before this manifest, `haven/test/pages/settings/privacy_page_test.dart`
rendered the privacy copy and asserted that the strings *appeared* — never that
they were *true*. All 86 `privacy*` keys could drift from behaviour with fully
green CI. Separately, six times during the CI audit, code was found that looked
complete, passed review, and executed nowhere — `check_no_tile_cache_secrets.sh`
was written, passing, and wired into no workflow for months.

The manifest closes both: a claim with no proof fails, and a cited guard that is
no longer wired fails.

## The three claim kinds, and why the split carries the weight

* **`assertion_arb_keys`** — the string PROMISES something checkable. A test or
  guard must exist that fails when the promise breaks. This is enforced: an
  assertion whose invariant cites neither a test nor a guard is a hard failure.
* **`disclosure_arb_keys`** — the string WARNS the user about something Haven
  does, or cannot prevent. Deleting it hides a real cost. Disclosures are
  **non-removable**: the ratchet rejects a diff that drops one.
* **`attributed_arb_keys`** — the string reports a THIRD PARTY's claim that
  Haven cannot enforce, and must never be collapsed into an unattributed
  assertion. Exactly one ARB key is attributed: `locationDisclosureHow`, the
  Play consent dialog's Stadia Maps policy sentence. It was a `non_arb_claims`
  entry with `kind: "attributed"` until OD-P3-g localized that dialog, and the
  label exists on both sides of the ARB boundary because it has lived on both.
  The other one — the VPN paragraph — went with the Privacy page on 2026-08-29.
  The invariant carrying it also carries an
  `attribution` block with a provenance date, because an attributed claim's
  truth is "they said this, on this date", and that is what must be
  re-checkable.

**The load-bearing rule is E3's:** an invariant whose `status` is
`accepted_deviation` MUST carry zero assertion keys. You may not promise what
you have accepted deviating from. The second half of that rule — *and at least
one disclosure*, so that no deviation is recorded which the user was never told
about — was dropped on 2026-08-29 when the surface that carried every
deviation's disclosure was deleted; 9 of the accepted-deviation invariants now
carry none. What that rule bought is not recoverable by CI while there is no
explanation surface: the honest statement is that these costs are recorded here
and in `SECURITY.md`, and are not told to the user. Restoring the requirement is
the first thing to do if an explanation surface returns.

Each declared deviation mirrors a section of some document in this repository,
and rule 15 checks that the citation resolves — but **not that the document is
`SECURITY.md`**, and three of them are not. Fourteen are: P1–P7 (profile-plane
relay separation), M5 (self-update disabled), RC1 (relay-session correlation),
`PUB-COALESCE` (one coalesced publish burst per interval, owner decision OD3),
and the ones added after review found them unregistered — `IOS-KEYCHAIN`,
`CONV-BUFFER`, `TTL-FINGERPRINT` and `LEAVE-GHOST`. `R10` (the owner-directed
public-profile reversal) sources to `CLAUDE.md#privacy-model`, because the
direction came from the owner rather than from a threat-model argument;
`KP-SLOT-WIDTH` sources to `MARMOT_PROTOCOL_KNOWLEDGE.md`, because what it
deviates from is a transport binding rather than a Haven decision; and
`IOS-BACKUP` sources to `docs/MEMBER_PICKER_PLAN.md`, because the acceptance is
an owner decision recorded in that plan. Do not read
"declared deviation" as "argued in `SECURITY.md`" — check the `source`. Both the
membership and the 14/3 split above are a snapshot, not a fact to maintain: this
register grows every time somebody reads a design document against the manifest,
which is the point of it.
`jq -r '.accepted_deviations[] | "\(.id) -> \(.source)"' docs/privacy/privacy_invariants.json`
is the answer that cannot go stale.

**Several of them carry no invariant, and that is a finding, not an omission.**
An `accepted_deviation` invariant requires a disclosure, so a deviation the user
is never told about cannot be filed as one without inventing a disclosure —
which is the failure mode this workstream exists to prevent. Each of these costs
the user something and none of them is disclosed anywhere:

* `P4` — a Haven save can drop kind-0 fields another client set on non-pool
  relays.
* `IOS-KEYCHAIN` — a still-powered-on iPhone unlocked once since boot can have
  the OS surrender the SQLCipher key *while locked*.
* `TTL-FINGERPRINT` — the constant 228 s kind-445 expiration is a discriminator
  visible to any relay or member, and the send-side bound widened it: Haven now
  stamps 228 s in circles it did not create, where it used to stamp nothing, so
  inside such a circle the constant separates the Haven member's location
  updates from everyone else's traffic on the same `#h`. It cannot be changed
  for circles that already exist.
* `CONV-BUFFER` — a circle member can grow the engine's convergence buffer
  without a bound Haven can impose.
* `KP-SLOT-WIDTH` — **the invitability half is now CLOSED**: a one-time,
  crash-safe retirement moves a pre-fix install off its 32-hex (malformed)
  kind-30443 slot onto a binding-shaped one, publishing the replacement first
  and retracting the orphaned coordinate only once a relay has acked it. What
  the record still accepts is the historical residue: a NIP-09 deletion is a
  request relays *SHOULD* honour, so a relay that ignores it — or that was
  unreachable while the migration ran — can keep the old coordinate publicly
  readable, and no client can force its removal. That residue is an era marker
  (which build of Haven first published the account), never key material. It
  stays in this list rather than under an invariant because it discloses nothing
  to the user: after the migration the slot width is the same on every install,
  so there is no user-visible consequence left to warn about.
* `LEAVE-GHOST` — **the sharpest of them, because the copy asserts the opposite
  of the residual.** In the conjunction of a leaver crashing mid-leave, its
  `SelfRemove` being deferred or losing the order race, and it never re-opening
  the app, no removal commit is ever produced and a stale roster ghost stays
  authorized until an admin removes it by hand — with no admin-visible signal
  that one is owed. `privacyEncryptionWhenSomeoneLeaves` states the bounded form
  ("usually within a few minutes, longer for anyone who was offline at the
  time"). It carries no invariant here because filing one would require a
  disclosure that does not exist; it sits under `INV-E-REMOVAL-ADVANCES-EPOCH`,
  which is `ratcheted` for exactly this reason. **Open owner decision.**

Recover the current set with:

```
jq -r '(.accepted_deviations | map(.id))
       - ([.invariants[] | select(.status=="accepted_deviation") | .accepted_deviation_id] | unique)
       | .[]' docs/privacy/privacy_invariants.json
```

`P4`, `IOS-KEYCHAIN` and `LEAVE-GHOST` are open owner decisions, listed under
"Known gaps" below; the rest are recorded as accepted in
the document their `source` names, where the acceptance is argued. Note that the
gate cannot detect an *unregistered*
deviation: rule 9 checks only that cited ids resolve. Keeping this register
complete is a human duty.

**A key may appear under more than one invariant, and usually must.** Roughly
two dozen strings promise and warn in the same paragraph — several
`@description`s say verbatim *"Do not merge the sentences back together"*. A
one-label-per-key design would silently drop the disclosure half of the most
important ones. `privacyRelaysDetailProfileLookups` is the extreme case: one
assertion (the at-most-two-relays bound) and three disclosures (P1's birthday
collisions, P2's publish fan-out, P5's durable per-relay record), because its own
`@description` names all three deviations by id. The only forbidden overlap is a
key appearing in both a claim list and `non_claim_arb_keys`.

Three strings are **platform-asymmetric** — one Android invariant and one iOS
invariant in a single sentence (`privacyWhatOthersSeeScreenshots`,
`privacyWhatOthersSeeCannotPause`, and the iOS Always-location prompt). Each
carries a note that a prior flattened version was false in the dangerous
direction. Each platform gets its own invariant. The Location settings intro
used to be a fourth; since 2026-11-26 it is split instead, a common
`locationSettingsIntro` followed by only the reader's own platform's sentences
(`locationSettingsIntroAndroid` or `locationSettingsIntroIos`), so neither
reader has to skip the other phone's claims.

Since the owner's 2026-11-26 decisions (OD-R1/R2/R3) the location strings carry
a resume claim that is conditional on each platform, and the conditions are the
invariants. On iPhone, sharing starts again by itself after
Haven is closed only under 'Always', with the current background disclosure
accepted, and when iOS starts Haven in the background — after movement, or at
a background app refresh with no movement at all (owner decision D4,
2026-11-28) — never under 'While Using the App'
(`INV-L-IOS-RELAUNCH-RESUMES-ONLY-UNDER-ALWAYS-AND-CURRENT-CONSENT`, which
replaced the deleted `INV-L-IOS-WAKES-RECEIVE-ONLY` under a stated
`ratchet_override`). On Android, sharing resumes by itself after a restart or
an update only when Haven may use location all the time (Android 11+; on
Android 10 or older whenever it may use location at all), and otherwise Haven shows one
notification to tap to resume; force-stopped, it stays stopped until opened
(`INV-L-ANDROID-REBOOT-RESURRECTS-PUBLISHING`). One cross-platform invariant,
`INV-L-RESUME-NEEDS-CURRENT-DISCLOSURE`, holds both: no sharing resumes without
the user opening Haven unless the current background disclosure was accepted.

## Claims live outside the ARB, and those are the ones that matter most

Workstream F's sharpest finding was that a claim register scoped to the
localization files cannot see the claims a user is most likely to believe.
`non_arb_claims[]` carries seven such strings — five stating a fact, two
warning — and they are not one screen but three: the four iOS `Info.plist`
usage descriptions, the Android foreground-service notification's channel
description and body, and one relay-storage error string. **The iOS permission
prompt and the Play consent dialog are the two screens where the user is
actively deciding whether to trust the app.**

Nine more of those strings used to be the consent dialog's — hard-coded English
`LocationDisclosureStrings` constants, so twelve locales were asked to consent
in a language they may not read. OD-P3-g moved that copy into the ARB as the
`locationDisclosure*` group: nine keys, re-listed on the same eleven invariants
that carried the constants, six of them claims and three declared to make none.
Rule 12 enumerates the dialog's RENDER SITE in their place — it may declare no
hard-coded copy, and every localization key it renders must be classified — so
the iOS prompt is the one carrier left that is both unlocalized and enumerated,
and a new usage description or a new consent sentence still cannot land
unclassified. The remaining carriers are classified but not enumerated; see
"What the gate cannot prove".

`non_arb_claims[].kind` also admits `"none"`, with a mandatory reason, for a
genuinely claim-free string. `"none"` never satisfies a disclosure requirement
and never counts toward the ratchet — otherwise it would be a laundering route
for exactly what E3 forbids. The consent dialog's three claim-free strings (its
heading and two button labels) kept that judgement across the move: they are
`non_claim_arb_keys` entries now, with the same reasons.

## The diagnostic report is data, not copy (owner-directed 2026-11-28)

Settings → Diagnostic report shows a report the user may paste into a public
issue tracker. Its body is fixed English tokens, deliberately not ARB strings:
it states state, not claims, so nothing in rule 12 classifies it. What does hold
it is `INV-K-DIAGNOSTIC-REPORT-CARRIES-NO-IDENTIFIER-AND-IS-NEVER-SENT`, which
carries the page's one promise (`diagnosticReportPrivacy`) and cites the tests
that plant an identifier in every input the assembler reads, hold the text to a
vocabulary written out by hand in
`haven/test/helpers/diagnostic_report_vocabulary.dart`, pin that Copy puts
exactly the shown text on the clipboard, and hold the page and assembler to
imports and calls that cannot send it. A new report field needs a token there
first, or those tests fail.

## `non_claim_arb_keys`, and the strings that are correct by omission

Every `privacy*` key must be classified: claimed by an invariant, or listed here
with a reason. The map shape makes the reason mandatory.

Three entries carry `forbidden_additions` — strings that are honest only because
of what they do **not** say, each with an `@description` naming the exact
forbidden clause. `relaySettingsKeyPackageInfoWhat` must stay silent about the
public profile; `locationSettingsToggleSubtitle` must never say "when the app is
closed"; `avatarPickerPhotoRemoved` must never read as a deletion promise, which
it is not (no Blossom DELETE exists). The gate asserts the ARB value does not
contain a forbidden addition.

## The ratchet, and what CI genuinely cannot do

Checked against a baseline the caller names. `repo-guards.yml` passes
`--baseline-ref`: on a pull request the base-branch commit the change is built
on (`pull_request.base.sha`), and on a push the branch's PREVIOUS tip
(`github.event.before`) — so a push ratchets against what that same branch was a
moment earlier, which on a direct push to `main` is the one path with no branch
protection in front of it. Where the event carries no base commit at all — a tag
build, the first push of a new branch, a manual run — every rule still runs and
**the ratchet is skipped entirely**, announced rather than silent.

Invoked with **no** flags the script falls back to `origin/main` — the live tip
of the default branch, which is right for a local check and wrong for anything
built on a commit that is not main's tip, since every invariant added to main
since then reads as `.deleted`. Two callers, two behaviours, and it is worth
knowing which is which: `repo-guards.yml` always names the ref; the weekly
`privacy-manifest-author.yml` deliberately does not, and validates its proposal
against that `origin/main` default, which is correct there only because its
branch is cut from that same tip seconds earlier.

A **weakening** is a deleted invariant, a status
moving down `enforced` > `ratcheted` > `accepted_deviation`, a dropped
disclosure, or an assertion losing its last proof. Each weakening fails unless
its exact item id is listed in `ratchet_override`, whose reason must be
substantive — and, symmetrically, an override naming something that is *not*
actually weakened also fails, so stale allowances cannot accumulate.

**Be clear about what this buys.** CI cannot judge whether a downgrade is
*justified*. It can only force it to be named in the diff, where review sees it.
That is a visibility mechanism, not a correctness one, and the script says so.

## At an MDK bump

Rule 13 fails until `pinned_dependencies.mdk_rev` names the revision
`haven-core/Cargo.toml` pins. Change it only with these five steps, each read from
the pinned source and never from the manifest as it stands:

1. Set `pinned_dependencies.mdk_rev` to the new revision.
2. Re-read the kind constants of every MDK crate Haven builds, and say for each
   kind whether Haven sends it, reads it or never meets it, and what holds it
   off. In `transport-nostr-peeler/src/lib.rs`: 445, 1059, 444, 442 and 1159. In
   `transport-nostr-adapter/src/`: 30443, 5, 10002 and 10050. In `cgka-engine`:
   450 (the leaf proof's signing template) and the kinds Haven has no use for,
   459 to 461 (private KeyPackages) and 462 and 463 (a replacement group's
   KeyPackages). In `cgka-traits`: 490 (the newer identity proof), and the kinds
   of the events carried inside a group message, 5, 7, 9, 1009, 1200, 1210,
   1984, 1985 and 4891 (`app_event.rs`), none of which Haven builds; it reads the
   content of no inner kind but its own location update
   (`inner_location_content`). In `marmot-pairing`, which
   comes in with the adapter: 452 to 456 (device pairing), which Haven never
   calls. What holds 442, 462, 463 and 490 off is that every open keeps MDK's
   post-quantum hold and turns both of its upgrade tiers off
   (`haven-core/src/nostr/mls/open.rs`); 459 to 461 and 1159 are driven only by
   `marmot-app`, which Haven does not depend on. A kind the peeler can build or
   read gets an entry in the manifest even when Haven never sends it. For a kind declared
   "never sent", follow every caller of its constructor; one a shipped build can
   reach goes to the owner before anything is printed.
3. Run the gate and declare each undeclared token with its kind and what the site
   does with it: sends, signs, compares, or test support only.
4. Correct every note and statement that names code the bump removed. A symbol is
   pointed at whatever carries the promise now, never at the nearest name.
5. Repeat all of it at the next bump, a point release included.

## What the gate cannot prove

Stated plainly, because a guard that overclaims is worse than one that does not
exist:

* **Event-kind enumeration is necessary but not sufficient.** Kinds 445, 1059
  and the 444 rumor are built out-of-tree in the rev-pinned
  `transport-nostr-peeler`; a kind-5 retraction names no kind where Haven builds
  it (`EventDeletionRequest::new`); some sites compute the kind at runtime. So
  the gate keys on construction-shaped
  **tokens** rather than numbers, and pins `pinned_dependencies.mdk_rev` against
  `haven-core/Cargo.toml` — that pin is the only mechanism that can force a
  re-derivation when an MDK bump introduces a kind (the steps are under "At an
  MDK bump" above). The authoritative
  closed-world check remains the send-side wire journal
  (`tooling/e2e/ci/check-wire-journal.sh` + `tooling/e2e/wire_allowlist.json`),
  which observes what actually left the device.
* **"Cited test is not tautological" is only partly decidable.** The gate proves
  a cited test exists, is not `#[ignore]`d / `skip:`ped / declared in
  `expected_test_skips.txt` / `markTestSkipped` (that last one matters: the
  integration surface is outside the skip guard entirely, because
  `integrationDriver()` records success for a body that skipped), and contains
  at least one assertion. It cannot tell you the assertion is *strong*.
* **A guard cited as proof must be wired as an ENFORCING run.** Several guards
  appear in `repo-guards.yml` only as `--self-test`: some because their real run
  needs a toolchain that job deliberately does not have (it reads `cargo test` /
  `flutter test` output, or an lcov report), and two — the advisory review's
  finding-anchor verifier and the manifest author's diff bound — because their
  subject is another workflow's behaviour, so they enforce nowhere at all. A
  self-test proves the guard's fixtures pass and says nothing about the
  repository, so a citation satisfied only by a self-test fails unless the
  manifest names the enforcing workflow with the `#workflow=` suffix — and one
  with no enforcing run anywhere is not proof of anything and must not be cited.
  For an Android lane that workflow is the lanes' template, read as `lane.sh
  render` fills it in for each row: at least one row must run the script.
  No count is written here: it was "four" for as long as it took to add two more.
* **Native configuration is guard-pinned, not test-pinned.** The Swift and
  Kotlin that carry the background-location and presence promises —
  `HavenLocationStreamHandler.swift`, `HavenBackgroundSessionHandler.swift`,
  `PublishWakeLock.kt` and the manifest entries beside them — have no unit-test
  surface in this repository at all: `haven/ios/RunnerTests/RunnerTests.swift`
  is still the Flutter template's empty `testExample`, nothing in
  `.github/workflows/` runs `xcodebuild test`, and there is no `test` or
  `androidTest` source set under `haven/android`. So every native value an
  invariant names — `allowsBackgroundLocationUpdates`, the two admissible
  `desiredAccuracy` tiers, `kCLDistanceFilterNone`,
  `pausesLocationUpdatesAutomatically = false`, the acquire-and-release policy
  of the publish wake lock — is held by a REGEX over the source text
  (`check_ios_background_publish.sh`'s `check_native_stream_handler`,
  `check_android_location_power.sh`, `check_m7_native_wake_guards.sh` check 10)
  plus the fact that it compiles. The Dart tests cited on those same invariants
  exercise the Dart half of the channel — which arguments are sent, under which
  gate — never the `CLLocationManager` or the `PowerManager` object. Two
  consequences, and they are the ones to hold in mind when reading a native
  citation as proof: a guard reds on a deleted or reshaped **token**, not on
  wrong behaviour, so a value that is written but never reaches the OS — set on
  a second manager instance, or silently clamped by the platform — passes every
  rule here. (Where that gap was closed, it was closed by adding another token:
  the P2a review found the publish wake lock silently deletable — drop the
  `onEngineCreate` wiring and every `acquire` becomes a swallowed
  `MissingPluginException` — and the answer was a guard pinning that wiring **by
  name**, with fixtures, not a test of the behaviour.) And the only runtime reads of these values anywhere are the
  simulator/emulator lanes — `e2e-ios-background-publish`'s bounded poll of the
  live `manager.desiredAccuracy` from the backgrounded process, and the
  `dumpsys location` / `dumpsys power` samplers in the FGS lane — which observe
  what the OS was handed on a virtual device, and are not rules this gate
  evaluates: the manifest cites no `haven/integration_test/` target at all, so a
  lane's observation is evidence a reviewer has to go and read.
* **"You cannot silently delete a privacy warning" is key-level, and English
  only.** `enumerate_weakenings` compares the manifest's key LISTS; it never
  reads an ARB value, and every rule that reads one reads `app_en.arb` alone.
  Gut a disclosure sentence down to an empty promise while keeping its key and
  nothing here fails — not in English, and not in any of the other twelve
  languages, which the gate does not open. What the ratchet holds is that the
  KEY cannot vanish; that the string behind it still warns is a review duty.
* **Rule 12's carrier enumeration is narrower than the manifest's own
  content.** It enumerates one non-ARB carrier — the iOS `NS*UsageDescription`
  keys — plus the consent dialog's render site, while the manifest already
  classifies three claims from files nothing enumerates:
  `background_location_manager.dart`'s `channelDescription` and
  `notificationText` (the Android foreground-service notification, which is what
  a user sees the whole time background sharing is on) and
  `nostr_relay_preferences_service.dart`'s `_mapStorageError`. A new claim added
  in any of those lands unclassified with this gate green.
* **Rule 12's ARB sweep is opt-in by naming convention, and that is the widest
  hole in the completeness half.** The sweep greps `^privacy`, which is 86 of the
  ARB's 535 keys, while 47 of the 133 keys the manifest classifies do not start
  with `privacy` — `onboardingValueProp*`,
  `mapLocationSharingStopped*`, `locationSettingsIos*`, `clockSkewBody*`,
  `qrCodeExplainer*`, `identityAdvancedDeleteBody` and the rest. Those 47 are
  classified because somebody chose to classify them; nothing forces the next
  one. Concretely: add `onboardingWeNeverSeeYourLocation` = *"We never see your
  location. Ever."* and every rule stays green, because it is outside the
  prefix the sweep looks at. Onboarding is where a user forms their threat
  model, so the unswept third is not the harmless third. Rule 12's coverage is
  bidirectional and genuinely strong **within** `^privacy`; outside it, adding a
  claim to the manifest is a human act.
* **The release gate takes main's ratchet.** `release-build.yml` runs no guard
  itself: it requires the `repo-guards` job of ci.yml's push run for the tagged
  commit to have passed (`scripts/ci/check_ci_verdict.sh`), and on a push the
  step ratchets against `event.before`, the previous tip of main. A tag or a
  `workflow_dispatch` run carries neither that nor a `pull_request.base.sha`,
  so a guard run there could only take the `--no-ratchet` branch. The ratchet
  compares one push with the tip before it: a weakening that landed in an
  earlier push whose run went red is the baseline every later push is compared
  with.
* **The pre-commit hook does not run this gate.** `scripts/ci/run_source_guards.sh`
  runs the guard registry's `--fast` rows, and `scripts/ci/guards.manifest`
  marks this gate `network`, so it is excluded along with the self-tests. That
  is deliberate — the ratchet needs a baseline fetch, which is not a
  pre-commit-shaped operation — but it means the headline
  gate is first evaluated in CI. Run `scripts/ci/check_privacy_invariants.sh`
  by hand after touching privacy copy or the manifest.
* **The weekly Manifest Author's pull request gets no CI.** It is opened with
  `GITHUB_TOKEN`, and GitHub deliberately does not trigger `on: pull_request`
  workflows for such a PR — so nothing in `ci.yml` runs on it. The
  in-workflow `check_privacy_invariants.sh` call inside
  `privacy-manifest-author.yml` is the only gate that proposal ever faces, and
  it inherits every limitation on this list. Treat the draft PR as unverified by
  CI, not as CI-approved; a human marking it ready for review is what puts it in
  front of the real pipeline.
* **A refused model request fails the Manifest Author in seconds.**
  Every scheduled run from 2026-08-18 failed at *Author manifest updates* in
  about two seconds — one turn, zero cost, `is_error: true` — the shape of an
  API request refused before any work, most likely the
  `CLAUDE_CODE_OAUTH_TOKEN` credential (a lapsed plan or usage limit looks the
  same); the action's log does not say which, and `show_full_output` stays off
  in a public repository. The next step, *Report why the model run failed*
  (`scripts/ci/report_manifest_author_failure.sh`), prints the final result's
  reason alone, as one escaped line with request ids redacted, so dispatch the
  workflow (`gh workflow run privacy-manifest-author.yml`) and read that line
  first. If it names the credential, the fix is an owner action: run
  `claude setup-token` signed in with the subscription account, store the token
  with `gh secret set CLAUDE_CODE_OAUTH_TOKEN`, then dispatch again. The same
  secret feeds `claude.yml`, `claude-code-review.yml`, `l10n-ai-review.yml` and
  `privacy-invariants-ai-review.yml`; the last two run the action
  `continue-on-error`, so the same refusal leaves their jobs green.
* **A claim can be laundered out of coverage without moving any number.**
  `enumerate_weakenings` enumerates deleted invariants, status downgrades,
  dropped *disclosures* and assertions that lost their last proof — it does
  **not** enumerate a dropped `assertion_arb_keys` entry. So moving a key out of
  an invariant and into `non_claim_arb_keys` with a plausible reason passes
  every rule, ratchets silently, and does not move rule 12's ARB count, because
  `non_claim` keys count toward it too. The README closes this route for
  `non_arb_claims` `kind:"none"` (which never satisfies a disclosure and never
  counts toward the ratchet) and leaves the ARB-side twin open.
  **`non_claim_arb_keys` is the escape hatch, and every entry in it is a review
  decision that CI records but does not check.**

## Adding an invariant

1. Write `statement` in checkable terms — what code change would falsify it, not
   a restatement of the copy.
2. Classify every claim key as assertion, disclosure or attributed. If the
   paragraph does two things, list it under both invariants.
3. Cite `symbols`, `tests` and `guards` that you have **verified exist**. Grep
   before you cite. A manifest full of dead citations is worse than no manifest.
4. Set `status` honestly. `enforced` only where a cited test or guard actually
   fails when the claim breaks. If the claim is true but unproven, use
   `ratcheted` with a `residual` saying exactly what is not held — never invent
   a test name to make an entry look complete.
5. Run `scripts/ci/check_privacy_invariants.sh`.

## Known gaps and owner decisions

Recorded here rather than papered over:

* **P4 is declared with no invariant.** No user-facing string discloses that a
  Haven profile save can drop kind-0 fields another Nostr client set on relays
  outside the pool. Filing an invariant would require inventing a disclosure
  that does not exist. Owner decision: disclose it, or record P4 as a
  data-fidelity deviation outside this manifest's scope.
* **`IOS-KEYCHAIN` is declared with no invariant, and it is the one with a
  security consequence.** The iOS SQLCipher keys use
  `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`, which is what permits
  locked-device background location sharing. The owner-approved cost, stated in
  `SECURITY.md` and nowhere the user can see it: a still-powered-on device that
  has been unlocked at least once since boot can have the OS surrender the DB
  key *while locked*. Only a device powered off and not yet unlocked keeps it
  sealed. Owner decision: disclose, or record that this is out of the privacy
  copy's scope.
* **`LEAVE-GHOST` is declared with no invariant, and the copy currently asserts
  the bounded form its record forbids.** `privacyEncryptionWhenSomeoneLeaves`
  tells the user a departing member stops being able to read anything new "once
  the rest of the circle has caught up, usually within a few minutes, longer for
  anyone who was offline at the time". The deviation's `forbidden_claim` is
  exactly that: copy must not state that leaving always re-keys the circle
  within a bounded time, because the corroboration gate deliberately keeps no
  admin-side record of a departing member's intent, so the crashed-leaver case
  needs a manual admin removal that nothing signals is owed. This is the one
  entry on this page where a registered deviation and a shipped sentence
  contradict each other; it is held as `ratcheted` under
  `INV-E-REMOVAL-ADVANCES-EPOCH` rather than filed as an accepted deviation,
  because filing it would require inventing a disclosure. Owner decision: add
  the residual to the copy (a 13-locale round), or re-scope the sentence to the
  converged case.
* **`KP-SLOT-WIDTH` was a spec violation and is now fixed — RESOLVED.** A
  pre-fix install published a 32-hex kind-30443 `d`; the Nostr transport binding
  requires exactly one 64-character lowercase hex value decoding to 32 bytes and
  states that a required singleton tag with a wrong value makes the event
  malformed, and `foundation/key-packages.md` requires an inviter to reject
  malformed candidates before selecting one — so a conformant peer could not
  invite those accounts. Slot retirement now ships: the tracked package is
  re-published into a fresh binding-shaped slot, and only after a relay acks it
  are tracking moved and the orphaned coordinate retracted by a NIP-09 kind-5
  naming `30443:<pubkey>:<old d>`; a sentinel makes it once-only and latches
  only on completion. Moving the SAME package (rather than minting a new one)
  is what keeps a lenient peer that still selects the orphan from being
  stranded, and an in-flight Welcome against the old coordinate decryptable.
  The record survives only for the residue nothing can remove: a relay that
  ignores the deletion request can keep serving the old coordinate. See
  `MARMOT_PROTOCOL_KNOWLEDGE.md#the-d-slot-id-is-shape-normative`.
* **`INV-W-445-EXPIRATION-SCOPE` now holds for every circle, and what is left is
  other members' traffic.** The 0x8005 retention component is still supplied at
  exactly one site (`CreateGroupRequest`), with no validation on
  `accept_welcome` and no `UpdateAppComponents` path that adds it to a group
  lacking it — but this device's own application 445s are stamped regardless,
  by the installed `RetentionBoundPeeler`, and the group's declaration IS read
  back (`GroupReads::group_message_retention_secs`, which the invariant
  cites as a symbol). The residue is that in a circle created by a client that
  declared nothing, *other* members' location 445s carry no expiration, so the
  circle's `#h` stream is mixed. What is genuinely unproven is the other
  direction: the bound supplies the tag every presence-check looks for, so
  nothing on the wire still fails when `create_group` stops declaring 0x8005 —
  and that component is what governs every other member's client. Two host
  tests hold it instead; the invariant's residual names them and names the
  wire-level check that would close it.
* **`privacyWhatOthersSeeDetailExpiry`'s discriminator sentence is now scoped,
  and what is left is that the residue is disclosed nowhere.** The sentence used
  to say, of any 445, that one without an expiration "is visibly a membership
  change". That was wrong in a mixed circle rather than merely narrow: in a
  circle created without 0x8005 the un-stamped class also contains **another
  member's location updates**, so the sentence pointed a relay at the wrong
  conclusion about a real position report. It now reads "Among the messages your
  phone sends … a membership or settings change", which fixes both halves — the
  scope, and the class, which is every group-control message (joins and
  removals, but also an admin handoff or a change to the circle's relays; the
  discriminator's own proof, `expiration_separates_location_from_control_…`,
  publishes a relay-set commit, not a membership one). The 13-locale round
  landed with it. Still open: nothing in the app tells the user that in such a
  circle another member's location updates may sit on a relay indefinitely and
  read as group control. Owner decision: disclose that residue too, or accept
  that the scoped sentence is where the disclosure stops.
* **`onboardingValueProp2Title` / `…Summary` overclaim.** "No one can shut it
  down" / "It runs on a relay network you choose" is backable on the location
  plane and false app-wide: the map has exactly one provider by CI
  enforcement, the eight profile relays cannot be removed by the user
  (`usable_profile_relays()` re-unions the pool), and the Blossom host is a
  single hardcoded server (*2026-11-16:* a built-in list of three, tried in
  order — `blossom.primal.net`, then `blossom.divine.video`, then
  `blossom.ditto.pub` — still chosen by Haven, not the user;
  `docs/BLOSSOM_SERVER_VETTING.md`). The app's own privacy copy
  (`privacyRelaysDetailIndexers`, `privacyPublicProfileDetailKindZero`)
  contradicts the onboarding claim, and onboarding is where a user forms their
  threat model. Recorded as `ratcheted` with the three exceptions named. Owner
  decision: scope the copy to the location plane, or withdraw the claim.
  *2026-10-31:* withdrawn. With the relay-plane segregation Haven picks a new
  circle's relays from its location pool, so the claim stopped being backable
  on the location plane too; `onboardingValueProp2Summary` now reads "No
  central server. It runs on independent relays." (`INV-O-NO-FIRST-PARTY-SERVER`).
* **`relay_settings_page.dart` shows raw English error text** from
  `_mapStorageError` while the add-relay sheet localizes the same three errors
  correctly. A UI defect, not a copy defect.
