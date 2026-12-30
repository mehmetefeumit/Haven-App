# Launch responsiveness: findings and proposal

> **Pin note (2026-12-30).** This is a dated record. Haven now pins MDK v0.24.0 and drives MDK's own
> session runtime: what is true today is in `CLAUDE.md`, `haven-core/SECURITY.md` and
> `docs/MDK_UPSTREAM_TRACKER.md`; names and line numbers below are those of the day each entry was
> written.

Status: implemented in part; section 12 records what was built, what was
not, and where the build departs from the proposal. Sections 1 to 11 are
the investigation at commit `f2f84bd` and the proposal as reviewed, left as
written: their line numbers and "today" describe that commit, not the
current tree.

How to read the evidence:

- Nothing in this document was measured on a device. Every duration is a
  constant read from the code.
- VERIFIED means the author read it in the source at the cited line.
- REVIEWED means an independent reviewer read it and the author spot-checked
  the citation but did not re-derive the whole argument.
- INFERRED means reasoned, not read.

The first draft was checked by three independent reviewers (security and
protocol, Flutter and UX, Rust and platform). They found two items that
would have broken an existing guarantee, three that would have made launch
worse than today in some case, and several factual errors. All are corrected
here; section 10 is the record.

## 1. Summary

Opening Haven is slow for three structural reasons, and one of them is a bug.

1. **Haven fetches, then shows.** Data the phone already holds (the circle
   list and each peer's last position in the encrypted store, and the
   operating system's cached position) is hidden until something slow
   finishes: a fresh GPS fix, the MLS session open, or on Android taking the
   session back from the background service.
2. **"Unknown" is rendered as "empty".** When the circle list cannot be read
   yet, the app reports an empty list as if it were the answer. This is the
   "dropdown shows no circles, then they appear" symptom.
3. **Independent work runs one step after another**, before the first frame
   and inside the open.

On top of those, Android has a cost iOS does not: the UI and the background
service each open their own MLS session and must hand one exclusive slot
back and forth.

The proposal is to render what the device already knows immediately and
label it honestly, then refine it as fresh data arrives.

What the proposal does not do: it does not weaken encryption, relay
verification, ingest ordering, the single-session rule, log anonymity or the
no-Google-services policy. Two items in the first draft would have (keeping
a circle list across a logout, and subscribing a circle before all its
relays are connected); review caught both and they are redrawn in W1 and
W6.1. Where a change touches a recorded owner decision or an enforced
privacy invariant, it is listed in section 6 as a decision for the owner and
is not assumed.

## 2. What a user waits for today

Cold launch of an onboarded user, in the order the user experiences it.

| # | What is on screen | What it is waiting for | Bound in code |
|---|---|---|---|
| 0 | OS launch screen | Process start: the Rust library is loaded on the main thread in `Application.onCreate` (`haven/android/app/src/main/kotlin/io/crates/keyring/Keyring.kt:8`), then the Flutter engine starts | none stated |
| 1 | OS launch screen | About twelve steps awaited one after another before `runApp` (`haven/lib/main.dart:119-265`) | none stated |
| 2 | Full-screen "Initializing…" | One FFI round trip, `HavenCore.newInstance()` (`pages/map/map_page.dart:247-258`, `:624-626`) | none stated |
| 3 | Map dimmed behind a scrim with a spinner, camera on London | A new best-accuracy own fix (`map_page.dart:73-78`, `:664-699`; `services/geolocator_location_service.dart:1033-1036`) | 30 s (`constants/location.dart:494`) |
| 4 | Spinner in the circle selector | Keyring reads, circle store open, MLS session open | none stated |
| 4a | (Android, background service alive and holding the session) same spinner, or an empty list | Stop the service, poll for the slot, restart the service, open again (`services/mls_session_handover.dart:213-284`) | 250 ms poll, 20 s ceiling |
| 5 | "Select a circle" and no peer markers | A tap. Nothing is selected at launch (`providers/circles_provider.dart:130`) | unbounded |
| 6 | Peer markers for the chosen circle | One stored-fix read, then one profile read per member in series (`providers/location_sharing_provider.dart:143-169`) | none stated |
| 7 | Live peer positions | Engine start: connect wait on both relay pools, subscribe, first end-of-stored-events | 5 s connect wait (`relay/live_sync/config.rs:176`) |

Rows 3 and 5 mean that peer positions already stored on the phone cannot be
seen until the user's own GPS fix lands *and* the user taps a circle.

## 3. Findings

Paths are relative to the repository root unless they start with `pages/`,
`providers/`, `services/`, `widgets/` or `constants/`, which are under
`haven/lib/src/`. Rust paths starting with `circle/`, `nostr/`, `relay/` or
`location/` are under `haven-core/src/`.

### 3.1 Circle list (the reported dropdown symptom)

**F1. A failed read is delivered as an empty list. VERIFIED. All platforms.**
`circlesProvider` catches every failure and returns `[]` as data, then
re-reads when the session next opens (`providers/circles_provider.dart:38-50`).
The selector takes its `data` branch and builds zero rows
(`widgets/circles/circle_selector.dart:91-96`); the sheet shows the "no
circles" empty state (`widgets/circles/circles_bottom_sheet.dart:712-734`).
The dropdown can only be opened in the `data` state, because loading and
error replace the whole trigger (`circle_selector.dart:97-117`), so an
openable dropdown with no rows means the value was this false `[]`.
The code already documents the hazard: "swallows EVERY failure to `[]` and
caches it as a SUCCESSFUL answer" (`pages/map_shell.dart:2226-2230`).

The same `[]` is also relied on for something correct: after a logout the
wiped service fails every read on purpose, and the failed read's `[]` is
what clears the previous identity's circles from the screen
(`providers/identity_provider.dart:539-549`, `:611-615`). Any fix must keep
that (see W1).

**F2. A refresh of that false `[]` shows no loading. VERIFIED, including
the Riverpod 2.6.1 source.** `ref.invalidate` is a refresh, and
`AsyncValue.when` keeps previous data during a refresh by default
(`riverpod/lib/src/common.dart:718-743`). That default is correct. The
defect is that the previous data is the false `[]`, so the UI looks finished
throughout the wait. The false `[]` also clears the selected circle and
every peer marker, because the selected circle is looked up in the list.

**F3. The collapsed selector cannot tell "unknown" from "none selected".
VERIFIED.** It shows the same "Select a circle" placeholder whenever no
circle is selected (`circle_selector.dart:495-515`).

**F4. Android: the UI must evict the background service to open the session.
VERIFIED mechanism and constants.** Exactly one live MLS session is allowed
per database (Security Rule 14), enforced by a process-wide registry that
refuses a second open (`nostr/mls/storage.rs:52`, `:226-253`). The UI
isolate and the foreground-service isolate each build their own manager. At
pause the UI releases its session to the service
(`services/nostr_circle_service.dart:343-363`). When told the UI is back, the
service only cancels its location request and keeps its session
(`services/background_location_task.dart:1172-1185`); it releases the session
only in `onDestroy`, after draining in-flight work (`:1078`, `:1094-1108`,
`:1141-1146`). So the UI's first open fails and recovers by stopping the
whole service, polling every 250 ms up to 20 s, restarting the service, and
opening again from scratch (`nostr_circle_service.dart:436-451`;
`mls_session_handover.dart:110-115`, `:244-281`). Several outcomes of that
recovery end in F1's false `[]`; a test pins one of them as known behaviour
(`haven/test/providers/circles_provider_session_open_test.dart:115-145`).

A cold UI start in a process the service has kept alive is the worst case:
the "UI is back" signal is sent only from the resume handler
(`map_shell.dart:3176`; the only other sender is the pause, `:2735`), and a
mount only writes the foreground stamp
(`pages/foreground_start_up_gate.dart:142-147`). So at a cold launch the
service is not even told.

**F5. The list of names waits for the whole MLS open, although the names do
not need it. VERIFIED, with a limit.** Which circles appear is decided by
the circle store: a circle row plus a membership row with a visible status
(`circle/manager.rs:1015-1052`, `:1100-1106`). The store is a separate
SQLCipher file opened before the session (`circle/manager.rs:307-311`), and
Rule 14's guard is keyed on the MLS database path only.

The limit: whether a circle is removed, disbanded, quarantined or
unrecoverable is known only to the session. The stored membership status has
three values, pending, accepted and declined (REVIEWED,
`circle/types.rs:197-235`). So the store can say which circles to list, but
not whether each one is healthy. Today a second isolate's connection to this
store is short-lived (a refused open opens and drops it); a design that
reads the list early holds one for longer.

### 3.2 Own position

**F6. The map is hidden until a fresh own fix exists, and again if that fix
fails. VERIFIED.** The scrim covers the whole viewport and blocks taps
(`map_page.dart:664-699`). Tiles and peer markers are behind it. When the
one-shot fails with no fix, or the disclosure is declined, a full-viewport
error takes its place (`map_page.dart:86-90`, `:705-720`).

**F7. On a cold start the first fix is a new best-accuracy request, and the
operating system's cached position is only a failure fallback. VERIFIED.**
With no stream fix yet, `getCurrentLocation` issues a one-shot at best
accuracy with a 30 s limit (`geolocator_location_service.dart:922-931`,
`:1033-1036`) and reads the last-known position only after that throws
(`:1037-1047`). On Android the vendored plugin answers a one-shot with the
first new delivery and consults no cached location itself
(`third_party/geolocator_android/.../MethodCallHandlerImpl.java:232-251`).
With best accuracy it uses one provider: the platform `fused` provider on
API 31+, otherwise GPS (`.../location/LocationManagerClient.java:78-97`).

**F8. iOS discards the cached first delivery. VERIFIED.** The native handler
tags a fix as Best only when Best accuracy is requested and the fix is not
older than the last switch to Best
(`haven/ios/Runner/HavenLocationStreamHandler.swift:329`). Everything else,
which includes both the cached delivery at session start and every genuine
100 m-tier fix, carries the other tag, and Dart forwards only Best
(`services/ios_location_source.dart:585`). The rule exists to keep
publishing safe and is an enforced privacy invariant
(`INV-L-IOS-PUBLISH-INPUT-BEST-PROFILE-ONLY`,
`docs/privacy/privacy_invariants.json:1055`), but the map has no other
input.

**F9. Own position is never stored, by stated design. VERIFIED.** "Haven
never persists an own-location" (`map_page.dart:52`, `:171-174`). The camera
position is not stored either.

**F10. Cold start starts the position stream twice for background-sharing
users. VERIFIED code path; impact INFERRED.** The provider starts at `false`
until its stored value loads
(`providers/background_location_provider.dart:89-90`;
`providers/location_provider.dart:94-96`), which tears the stream down and
starts it again.

### 3.3 Peer positions

**F11. No circle is selected at launch. VERIFIED.** The selection is held in
memory only and starts as `null` (`circles_provider.dart:130`); only taps and
the create and accept flows set it, and tapping the selected circle
deselects it (`circle_selector.dart:322-323`). With no selection the peer
provider returns nothing (`providers/location_sharing_provider.dart:33-38`).

**F12. Stored peer positions older than about 45 minutes are not drawn.
VERIFIED.** Every read drops entries older than their expiry plus 30 minutes
(`services/location_sharing_service.dart:289`, `:649-658`, `:1298-1305`),
while the encrypted store keeps a row for 24 hours
(`location/types.rs:27`). The marker code states the consequence
(`widgets/map/member_marker.dart:76-79`).

**F13. Marker names are resolved one member at a time. VERIFIED.**
(`location_sharing_provider.dart:143-169`.) A one-call batch read exists.
The loop runs again on every incoming position.

**F14. One unreachable relay delays every circle's first subscription by the
full connect wait. VERIFIED, including the dependency.** Haven joins the wait
on the group pool and the inbox pool (`relay/live_sync/session.rs:1798-1805`).
In the pinned `nostr-relay-pool` 0.44.3 the pool wait joins over every relay,
and each relay's wait continues through a failed attempt until it connects or
the 5 s limit passes (`src/pool/mod.rs:441-453`, `src/relay/mod.rs:306-338`;
crate checksum matches `haven-core/Cargo.lock`).

The wait is not only a delay; it also protects ordering. A relay that is
still connecting when a circle's request is issued has the request queued by
the pool, and Haven then leaves that relay out of the request's coverage:
what it later sends is taken in as it arrives, not held and ordered
(`relay/live_sync/session.rs:806-842`). A commit taken in before its
proposal is dropped for good by MDK (Rule 12, tracker
`T-COMMIT-BEFORE-PROPOSAL`). The 5 s wait is what keeps that case rare.

**F15. Replayed invitations share one handler queue with positions.
VERIFIED structure; size not determined.**
(`services/nostr_subscription_service.dart:355-364`.) The inbox
subscription replays up to 7 days on each engine start, and Android starts
the engine at every return to the foreground (`map_shell.dart:448-451`).

### 3.4 Before the first frame

**F16. About twelve awaits run in series before `runApp`. VERIFIED.**
(`main.dart:119-265`.) Several are independent of each other. There is no
network and no artificial delay in this stretch.

**F17. The identity probe is unused for an onboarded user. VERIFIED.** It
reads the secret from secure storage (`main.dart:176`, `:358`) and its result
matters only when neither onboarding flag was ever written (`main.dart:392`).
The same key is read again after the first frame.

**F18. A one-time storage reset runs in full three times per launch, once
synchronously on the UI thread. VERIFIED.** Call sites:
`haven/rust_builder/src/api.rs:1254-1261` (`#[frb(sync)]`), `api.rs:1557`
and `circle/manager.rs:305`. Each pass attempts every file removal and every
keyring deletion with no early exit (`haven-core/src/storage_reset.rs:94-139`).
On Android a keyring deletion of an absent entry reports success (REVIEWED,
`android-native-keyring-store` 0.5.0 `src/credential.rs:244-254`), so every
pass also counts as "removed something" and logs its line.

**F19. The Android service and its second Flutter engine start right after
the first frame. VERIFIED wiring; CPU contention INFERRED.**

### 3.5 The open itself (Rust)

**F20. The MLS database runs key derivation twice per successful open.
VERIFIED against the pinned sources.** Haven passes a bare 64-character hex
string (`nostr/mls/storage.rs:1436-1437`). SQLCipher skips derivation only
for a value wrapped as `x'…'` (pinned `sqlcipher/sqlite3.c:112635-112639`),
so it runs PBKDF2 at 256,000 iterations (`sqlite3.c:110888`), once per
connection, and the open creates two connections
(`nostr/mls/manager.rs:1365-1367`, `:1427`). A refused open costs none: the
single-session guard is taken before the first keyed connection
(`manager.rs:1356`). This is a recorded decision, "F5"
(`haven-core/SECURITY.md:3315-3320`). The circle store and tile cache
already use raw keys (`circle/storage.rs:559-561`).

**F21. Every circle is hydrated inside the open. VERIFIED.** The pinned MDK
offers a deferred mode that Haven does not use
(`cgka-session/src/lib.rs:109-120`, `:393-396`). Cost grows with circles and
members.

**F22. The open-time sweep reads every retained message row of every circle.
VERIFIED structure; row counts not determined.**
(`nostr/mls/manager.rs:1453`.)

**F23. Listing circles takes the session lock one plus five times per
circle. VERIFIED structure; latency effect INFERRED.**
(`circle/manager.rs:1015-1052`.)

**F24. Startup tile eviction can block the first tile reads. VERIFIED locks.**
Eviction holds the write connection for a whole transaction, and a tile read
needs that connection whenever the tile was last touched more than an hour
ago.

### 3.6 Measurement

**F25. Nothing measures launch. VERIFIED by search.** No startup timeline,
no budget, no benchmark. MDK's own `open_timings()` is never read. Row 0 of
the table (native work before `main()`) is outside anything a Dart-side
timer could see.

## 4. What is inherent and stays

These are not defects and the proposal does not touch them.

- The MLS session must be open to send or receive, and only one may be live
  per database (Rule 14).
- A stored batch is held until the first relay's end-of-stored-events so
  proposals are applied before commits, and a relay must be connected when
  it is asked for its replay to be held that way (Rule 12).
- A peer's current position exists on relays for 228 s after they publish,
  and peers publish every 72 to 168 s. A peer who is not sharing has no
  current position anywhere; their stored last position is the only thing
  the phone can show.
- With background sharing off, nothing receives while the app is closed.
- After a reboot the operating system's position cache can be empty, and a
  first satellite fix takes time.
- The Rust library must be loaded at process start.

## 5. Proposal

Grouped by outcome. Each item names the facility it relies on and the
conditions it must meet. The conditions come from the reviews and are part
of the proposal, not optional notes.

### W0. Measure first

Add a startup timeline (`dart:developer` `Timeline`, a no-op in release and
not a log), read MDK's `open_timings()`, and capture
`flutter run --profile --trace-startup` plus Android `reportFullyDrawn` on a
real device, measured from process start so row 0 is counted. Without this,
items in W4 and W5 cannot be ranked. W1 to W3 do not depend on it: they are
structural.

Conditions (Rule 15): timeline labels are fixed literals, never built from
data; `open_timings` carries an exact count of quarantined groups, which
must be bucketed or dropped before it reaches any sink.

### W1. Never show a false "no circles" (fixes the dropdown symptom)

1. `circlesProvider` distinguishes three outcomes instead of two:
   - a successful read: the list;
   - **no identity, or the service is wiped** (logout, deleted identity):
     the true empty list as data, exactly as today;
   - **a transient failure** (session busy, handover in progress, keyring
     not readable yet): the provider throws, with the existing re-read at
     the next session open.
   Facility, read in the Riverpod 2.6.1 source: an error that follows data
   keeps the previous value (`common.dart:527-539`); `when(skipError: true)`
   then renders that value (`common.dart:718-743`). So the selector and the
   sheet take `skipError: true`, and `selectedCircleProvider` moves from
   `whenOrNull(data:)`, which yields nothing on such an error, to
   `valueOrNull`.
2. A first load that fails shows the error branches that already exist
   (`circleSelectorLoadError`, `circlesLoadError`), never the "no circles"
   empty state and never raw error text. No new copy is needed. Riverpod
   keeps the error branch on screen through the automatic re-read, so it
   does not flicker to a spinner.
3. Update every consumer. `.future` never yields the previous value: every
   awaiter sees the throw even while the widgets still show the old list.
   Sites whose behaviour changes and what each needs:
   - `map_shell.dart:1773` (live-sync install). Today it receives `[]`,
     installs its listener, and the real roster arrives through it. A throw
     would skip the listener and leave live receive off until the heal's
     back-off (90 to 150 s, doubling). Install the listener before
     awaiting, or re-trigger the install on the provider's first data.
     **Without this, W1 would make peer positions arrive later than
     today.**
   - `services/subscription_service.dart:420-427`. The snapshot and the
     direct read share one `try`; a snapshot throw would skip the direct
     read and drop a live event. Catch the snapshot separately.
   - `providers/member_removal_provider.dart:104`. The re-read after an
     applied removal must not turn the outcome into "failed".
   - `providers/member_directory_provider.dart:32`. Its doc promises it
     never resolves to an error; map the throw to its read-failed value.
   - `map_shell.dart:2075` (burst start). A throw becomes a counted open
     failure where today a burst runs over no circles. Decide and test it.
   - No change needed: `map_shell.dart:1488`;
     `member_profile_refresh_provider.dart:287`;
     `sharing_health_provider.dart:1322`;
     `location_publish_scheduler_provider.dart:404`. Comments that describe
     the `[]` behaviour are updated
     (`location_publish_scheduler_provider.dart:330-357`;
     `diagnostic_report_provider.dart:493-496`).
4. Keep `_invalidateHandoffWindowPoison`. It is the only circle re-read on
   the resume path, and it also retries relay-list providers that cached a
   real error (`map_shell.dart:2240-2243`). Remove only the comments and
   ordering argument that rely on the 500 ms debounce outrunning an empty
   snapshot; the debounce stays as coalescing.

A side benefit: today a failed refresh also clears the selection and removes
every peer marker, because the list becomes `[]`. After W1 both stay.

Conditions:

- **A kept previous list must never span an identity change.** One provider
  container lives across logout and login, and in Riverpod only a
  successful read clears a previous value (`common.dart:349-355`). Today
  the wiped service's failed read becomes `[]`, and that is the only thing
  that scrubs the list. If that read threw instead, a deleted identity's
  circle names would stay on screen and could appear under the next
  identity. The wiped or no-identity case must therefore end in data
  `const []`, detected by a typed exception or a service getter (Rule 8:
  never by inspecting an error string).
- New tests: after logout, and after login as another identity whose first
  read fails, no reader sees the previous identity's circles, including
  when nothing was listening at logout. The existing test's stand-in
  service returns `[]` where the real one throws
  (`haven/test/providers/identity_provider_test.dart:2901-2922`), so it
  cannot see this failure and must be strengthened.
- Tests that pin the defect are replaced by tests of the new promise, not
  loosened: `test/providers/circles_provider_test.dart:59-106` (keep "an
  `Error` is contained, not only an `Exception`");
  `test/widgets/circles/circle_selector_test.dart:376-397`;
  `test/widgets/circles/circles_bottom_sheet_test.dart:318-354`. In
  `circles_provider_session_open_test.dart:115-213` only the observation of
  the failed state changes; every open and read count stays.
- No extra session opens; type-only logs; no cache outside the encrypted
  store.

Two other designs were considered and rejected. "Stay loading until the
read succeeds" spins for ever on a permanent failure and hangs awaiters
that have no timeout. A typed result wrapper changes about 60 call sites
for no added correctness.

### W2. Show the map and what the phone already knows, at once

1. **Stop covering the map while the own fix is pending or has failed.**
   Replace the full-viewport scrim with a small non-blocking "locating"
   indicator, and demote the full-viewport error
   (`map_page.dart:86-90`, `:705-720`) to a non-blocking banner with retry.
   Both must change together: with only the scrim removed, a user who has
   been panning the map for 30 s would have the error drop over it, hiding
   the peers and taking the gesture in flight. Keep the disclosure gate and
   the blocked-access rules. The indicator stays a live-region text status
   reusing the existing `mapGettingLocation` copy, does not block taps, and
   is not shown before the disclosure is accepted.
2. **Seed the own marker from the operating system's cache, for display
   only.**
   Android: `LocationManager.getLastKnownLocation` across enabled providers,
   exposed as geolocator's `getLastKnownPosition` with
   `forceAndroidLocationManager: true`. `getCurrentLocation` already uses
   that call twice, as an access probe that discards the coordinate
   (`geolocator_location_service.dart:903-915`) and as the one-shot's
   failure fallback (`:1037-1047`).
   iOS: needs owner decision D7, because it changes the text of an enforced
   privacy invariant.
   The seed is drawn as provisional (accuracy ring and age) and is replaced
   by the first fresh fix. It writes nothing to disk and makes no network
   request.
3. **Never open on London.** Centre on the seed; without one, frame the
   selected circle's stored peer positions (flutter_map
   `MapController.fitCamera` with `CameraFit`); without those, a neutral
   wide view with the locating indicator. This also stops the tile requests
   for London that every cold start makes today under the scrim
   (`map_page.dart:750-802`).
4. **Restore the circle selection at launch** (owner decision D1).
5. **Read marker names in one call** (F13). `getCachedMemberProfiles`
   (`services/nostr_profile_service.dart:363-401`) is one hop, never
   touches the network and never throws. The first draft also proposed
   drawing markers before names; with the batch read that second phase is
   unnecessary complexity and is dropped.
6. **Decide how long a stored peer position stays visible** (owner decision
   D2).
7. **Remove the full-screen "Initializing…" wait** (row 2). `MapPage` awaits
   `HavenCore.newInstance()` only to call a pass-through that builds a
   location message (`haven-core/src/api.rs:86-88`). Dropping or injecting
   that dependency removes the wait and also makes `MapPage` testable in a
   widget test, which the tests in W7 need.

Conditions for item 2 (the seed must be impossible to publish):

- Read only after the location disclosure is accepted and permission is
  already granted; the read never prompts. Widen
  `scripts/ci/check_location_access_gate.sh` and
  `INV-L-ACCESS-GATE-PRECEDES-FIX` to cover it.
- Read through the plain wrapper, never through `getCurrentLocation` or the
  access probe: an empty cache after a reboot must not be taken as "access
  lost" (`geolocator_location_service.dart:913`).
- The seed has its own state field. It is not the page's fix field and does
  not go through `_updateLocationFromPosition`, which writes the shared
  position provider and uses up the one-time "centre on user"
  (`map_page.dart:318-350`).
- It is never assigned to the stream cache or the outer stream (`:989-995`,
  `:1173`), never delivered through `locationStreamProvider` (which drives
  the motion trigger, `map_shell.dart:2321-2365`), and never passed through
  `_getLocation`'s success branch, which kicks the publisher
  (`map_page.dart:408-419`).
- Both access-loss paths clear it (`map_page.dart:562-568`;
  `providers/location_access_provider.dart:648-655`), and
  `showOwnLocationMarker` hides it like any own marker.
- State an age bound for drawing the marker. The Android answer has no age
  limit.
- The provisional marker needs new screen-reader copy (approximate, with
  its age) and a cue that is not colour alone, in all 13 locales with the
  per-language review CLAUDE.md requires.
- The test of the promise is "the seed read never enters the publish path",
  which is checkable, rather than "a provisional position is never
  published", which is not.

Condition for item 3 (the Responsiveness pillar): an automatic camera move
happens only while the camera is exactly where the page last put it. Today
the first-fix centre is unconditional (`map_page.dart:346-349`,
`:357-360`), and an automatic move during a user's tap-to-focus glide
cancels the glide (`utils/map_focus.dart:100-108`). Required test: start a
drag or a focus glide, deliver the seed, the fresh fix and the peer fit,
and assert the camera is where the user put it.

### W3. Android: stop paying for the session handover on every open

1. **The service gives the session back when the UI asks.**
   - The UI sends a yield request both on resume (the existing signal) and,
     for a cold launch, from the open path before it falls back to stopping
     the service. It is sent only after an *awaited* foreground stamp; the
     mount stamp is not awaited today, and without it the service's
     ownership gate can still read "service owns".
   - On the request the service finishes what is in flight, in the order
     `onDestroy` uses: the bounded location drain, then the wait for
     non-location drives (a commit or a Welcome must not be cut off), then
     it drops its sharing and circle services and disposes the manager. It
     does not use the one-way shutdown latches `onDestroy` uses, because
     the service lives on.
   - It re-reads the ownership stamp at the moment of dispose. A pause can
     land while the cycle is finishing, and disposing then would leave the
     owning service without a session until the next watchdog tick.
   - The "idle" flag flips only after the dispose.
   - No new re-open path: the service's publish cycle already re-opens on
     every cycle it owns, and its three openers all refuse while the stamp
     is fresh (REVIEWED, `background_location_task.dart:626-631`,
     `:678-711`, `:1732-1765`).
   - The stop-and-poll handover stays as the fallback, so the worst case is
     the yield wait's bound plus today's 20 s.
2. **Wait for the release by notification, not a 250 ms poll.** A static
   `tokio::sync::Notify` signalled in the guard's `Drop` after the removal
   (`nostr/mls/storage.rs:256-263`). The waiter registers before it
   re-checks, so a release between the check and the wait is not missed
   (the pattern is already used at `relay/live_sync/session.rs:2019-2027`,
   REVIEWED). It is exposed as an `async` FFI function with the timed wait
   in `haven-core`, because a plain FFI function would hold a bridge worker
   thread for the whole wait. It fails closed if the database path cannot
   be canonicalised. This wait, not the "idle" flag, is what the UI waits
   on in item 1.
3. **Two-phase open, so the list does not wait for the MLS session** (F5).
   - Phase one: a small store reader that opens only the circle store. It
     needs the keyring and the store's key, not the identity secret. It
     serves circle rows, membership and the stored selection.
   - Phase two: the full manager, built over the *same* store handle, so
     the isolate still has one connection. The session open and the four
     open-time sweeps stay here; phase one writes nothing.
   - Rule 14 is untouched: no second MLS session exists at any point.
   Conditions:
   - The storage reset still runs before the store opens, and the store
     before the session.
   - **Every phase-one failure is "unknown, retry", never an empty list.**
     The store uses a 2 s busy timeout, and a keyed read that fails for any
     reason, a busy store included, returns an error (`CircleStorage::new`).
   - **Phase-one rows carry an explicit "not yet known" health state.** The
     Dart `Circle` defaults to "live" (`services/circle_service.dart:299`),
     and the publish filter, the sheet and the attention badge would treat
     a removed or disbanded circle as healthy
     (`providers/location_publish_scheduler_provider.dart:156-164`;
     `circles_bottom_sheet.dart:786`;
     `providers/circle_attention_provider.dart:56`). Nothing may be
     published for a circle whose state is not yet known.
   - Phase-one rows carry no roster, so they must not reach the stored
     position read, whose filter is the roster
     (`location_sharing_service.dart:479-555`). Peer positions appear in
     phase two. Serving them earlier would first need a removal to delete
     the removed member's stored rows in Rust when the commit is applied;
     today that deletion is called only from Dart.
4. **Start early, opportunistically.** Phase one can start before the first
   frame: it needs no identity secret and no lifecycle state. An early
   *full* open is different. It needs the identity secret and, on Android,
   an open that runs before the foreground stamp and the yield request
   either fails at once (the app does not yet read as foregrounded) or
   stops and restarts the service, which then retakes the session because
   the stamp is not fresh, so the open is paid twice. So an early full open
   is allowed only under all of these:
   - after the foreground stamp is written, and only when the app reads as
     resumed (iOS runs `main()` in background launches);
   - it never triggers the stop-and-restart handover;
   - it calls the container's one `circleServiceProvider` instance
     directly, not `circlesProvider` (which would cache the failure) and
     never a throwaway service;
   - it is skipped while a pending wipe has not completed;
   - its failure is ignored and latches nothing, so the normal path runs
     exactly as today.
   Note that W4.2 removes the pre-frame identity read that an early full
   open would need, so those two savings do not add up; phase one is the
   cheaper thing to start early.

### W4. Shorten the stretch before the first frame

1. Await independent steps together (Dart 3 record `.wait`), keeping: the
   log silencer first; `RustLib.init` before any FFI call; the wipe retry
   before the reset; the reset before any store opens; the circle-scoped
   preference clear right after the reset; the plaintext tile-cache removal
   before the tile cache opens; the catch-up mirror write awaited before
   `runApp`; and per-step error handling (a record `.wait` throws one
   combined error). The gain is unproven until W0: several of these awaits
   are cached reads that cost almost nothing.
2. Skip the identity probe unless both onboarding flags are absent. The five
   tests in `haven/test/main_onboarding_migration_test.dart` keep their
   promises, plus a new one: the probe is not called when a flag is stored.
3. Give the storage reset a process-wide latch, keyed by data directory, and
   move the first call off the UI thread (drop `#[frb(sync)]` and await it).
   The latch skips only the deletions. It is set only after a pass with no
   failed removal, never on the early return that follows a failed marker
   write (`storage_reset.rs:108-115`), and the function still computes its
   answer fresh on every call, because the acknowledgement it reports can
   change within a process. Three full passes become one.
4. Schedule tile eviction after the first paint, and make the tile read's
   access-time bump non-blocking. Conditions: eviction must still run in a
   process that never paints (an iOS location relaunch), because this call
   enforces the 7-day retention; and
   `haven/test/lints/tile_eviction_wiring_test.dart` pins the call's
   arguments in `main.dart`, so the call stays there or the test is
   re-pinned to the new site, never loosened.
5. Remove the cold-start double stream start (F10) on Android, seeding the
   provider with the reconciled value (enabled *and* background disclosure
   accepted) and keeping its fail-closed behaviour. Not on iOS as a simple
   seed: there the provider must finish arming the native session before it
   reports "on" (`providers/background_location_provider.dart:176-181`), so
   iOS keeps today's order or holds the first stream start until the value
   has loaded. Either way, no background capability exists before consent
   is read.
6. Android Baseline Profile (`androidx.profileinstaller`, an AndroidX
   library with no Google Play services) once W0 shows where ART time goes.
   It does not affect row 0.

Several source-shape tests and CI guards read `main.dart` (for example
`test/lints/release_error_redaction_test.dart`,
`scripts/ci/check_m7_native_wake_guards.sh`); any reordering must keep each
of them true.

### W5. Make the open cheaper (each needs security review)

1. One session-lock hold for the whole circle list (F23), following the
   existing one-hold read pattern (`nostr/mls/manager.rs:4225-4233`,
   REVIEWED).
2. The MLS key derivation (owner decision D4).
3. Ask MDK upstream for the accessors that would remove the second
   connection (tracker `T-SECOND-HANDLE`).

Deferred hydration (F21) is not a work item; see owner decision D8.

### W6. Faster fresh data

1. **Stop one relay from delaying circles it does not serve** (F14), in two
   parts that change no request's coverage:
   - wait on the inbox pool separately from the group pool, so a slow inbox
     relay no longer delays circle subscriptions;
   - wait per circle bucket on that bucket's own relays (a per-relay wait
     exists in the pinned pool), still capped by the 5 s limit.
   A circle whose own relays are all connected is then subscribed at once.
   A circle with a dead relay of its own still waits the full 5 s; removing
   that is the redesign listed in section 7.
   Conditions: the shutdown check, the open-time drain and the supervisor
   spawn still happen once, before any request; the lifecycle lock is held
   for the whole start as today; bound only the wait, never the subscribe
   call (a previous regression is recorded at
   `relay/live_sync/config.rs:160-176`).
2. Keep replayed invitations from delaying positions (F15), preserving
   per-circle event order and the per-event "identity ended" snapshot.
3. A faster first fresh own fix on Android (owner decision D5).

### W7. Hold the result with tests

Each promise gets a test that fails when it breaks, with injected clocks and
completers and no sleeps:

- A circle that exists is never rendered as "no circles" while a load or
  refresh is in flight or has failed for a transient reason.
- A failed refresh keeps the selected circle and its peer markers.
- After the identity is deleted, and after another identity's first read
  fails, the circle list holds nothing of the old identity.
- A first read that fails and then succeeds still starts live receive, with
  no back-off wait in between.
- With a stored peer position and an own fix that never completes, fails or
  is declined, the map is uncovered and the peer marker is drawn.
- The seed read never enters the publish path, the stream cache or the
  motion trigger.
- A drag or focus glide in flight is not moved by the seed, the fresh fix or
  the peer fit.
- With the service holding the session, the UI opens without stopping it.
- Nothing is published for a circle whose health state is not yet known.
- With an inbox relay that never connects, a circle whose own relays are
  connected receives its subscription before the connect wait expires
  (paused tokio time).
- The reset performs its deletions once per process, and still reports a
  changed acknowledgement.

## 6. Decisions for the owner

Each has more than one defensible answer. The recommendation is mine; the
choice is the owner's.

**D1. Restore a circle at launch?**
For: without it, stored peer positions cannot be seen until a tap, which
contradicts "ready when opened". Against: with several circles an
automatically chosen one may surprise; remembering the last-viewed circle is
a new stored fact; and selecting a circle starts a map-tile prefetch around
its members (`map_page.dart:576-600`), so together with W2.3 every launch
would request map tiles around peers' last positions from the tile provider
automatically, where today that follows a tap. If adopted: the selection
belongs only in the encrypted circle store, never in SharedPreferences, and
is deleted with the circle's row. A `user_settings` table exists in Rust
but has no bridge accessor, so this needs a new purpose-specific FFI pair.
The stored value needs three states (never chosen, explicitly none, a
circle), because the user can deselect; "select the only circle" applies
only when nothing was ever chosen; and the restore runs again for each
identity. Recommendation: restore the last selection, and select the only
circle when there is exactly one.

**D2. How long is a stored peer position visible?**
Today about 45 minutes, although the store keeps 24 hours. For a longer
window: "where were they last" is the only information available for a peer
who stopped sharing, and the data is already on the phone. Against: an old
marker can be read as current; and a member an admin has removed would keep
seeing the others' last positions for up to a day instead of about 45
minutes, because the display gate checks membership status only. If
adopted, decide whether a circle that is not live draws stored positions at
all. The age wording must change: three strings are minutes-only today
(`haven/lib/l10n/app_en.arb:2672` and two more), in 13 locales. And the
same 45-minute constant is the stated bound on how long decrypted peer
coordinates stay in memory (`services/location_sharing_service.dart:289`,
`:649-658`), so a longer window changes that statement and
`haven/test/services/location_eviction_ttl_test.dart`. Recommendation: show for the full
retention in live circles only, with an unmistakable age and a distinct
stale style; the 24 h retention and purge do not change.

**D3. Store the user's own last position?**
For: an instant own marker even when the system cache is empty. Against: it
reverses a stated design choice and puts a coordinate at rest.
Recommendation: no. The system cache (W2.2) gives most of the benefit with
nothing new at rest. The security reviewer agreed.

**D4. MLS database key derivation.**
The facts: the key is 32 random bytes held in the keyring. Stretching a
uniformly random 256-bit key adds no resistance to guessing; the page HMAC
key is derived from the encryption key either way, and the per-database
salt is still used (REVIEWED by the security reviewer). The cost is two
derivations per successful open, and on Android each isolate opens again on
its side of every pause and resume. W3 does not reduce that; only D6 would.
The pinned MDK has no preference for a passphrase: its own rule reads
"Accept raw SQLCipher keys only"
(`mdk/crates/storage-sqlite/AGENTS.md:39`).

- Keep as is. For: it is a recorded defence-in-depth decision; it would
  still matter if the keyring value were ever less than fully random; no
  migration touches the most critical store.
- Re-key the database to a raw key. For: removes the cost at the root.
  Against: MDK exposes no re-key call, so Haven would issue `PRAGMA rekey`
  on its own connection under the Rule 14 guard; `sqlite3_rekey_v2` returns
  success even when its page loop failed and rolled back (REVIEWED,
  `sqlite3.c:114510-114597`), so the migration must prove itself by
  reopening with the new key; its crash behaviour on this database was not
  established.
- Cache the derived key. Compute the same derivation once in Rust, keep the
  result in the keyring, and pass it in raw-key form. The file does not
  change and the original value still opens it. INFERRED and untested.

Recommendation: leave it until W0 measures it on a low-end phone. If it is
material, prefer the derived-key cache over a re-key, with a security
review. Section 7's "no weakening of SQLCipher settings on the MLS store"
stands either way: none of these options lowers the cipher, the page HMAC
or the key's strength.

**D5. A second, coarse provider for a fast first fix on Android?**
For: a network-based position usually arrives far sooner than a satellite
fix. Against, privacy: on many phones the network provider is implemented by
a Google component and can send nearby Wi-Fi and cell identifiers to Google
when the user's system setting allows it; Haven would be asking for that
lookup. The same question already applies to the `fused` provider Haven
uses on API 31+ (INFERRED from Android's behaviour, not read). Against,
engineering: there is no Dart-only route. Asking two providers needs native
code: either a fifth edit to the vendored plugin, against its "nothing else
differs" and "re-apply the four edits" policy
(`third_party/geolocator_android/HAVEN_PATCH.md:30`, `:42`), or a
Haven-owned Kotlin channel, which changes CLAUDE.md's "one-shots stay on
geolocator". And on API 31+ Haven already uses `fused` at high accuracy, so
the gain there is unproven; the clear case is older phones, where GPS alone
is chosen. If adopted, state whether a network fix may be published or is
display-only. Recommendation: not now. W2.2's cache read gives a fast first
marker without any of this; revisit with W0's numbers.

**D6. One shared session for both Android isolates?**
For: it removes the handover and the repeated open entirely, and is
literally one session. Against: two Dart drivers on one engine, and the
foreground and background lifecycle claims would need redesign.
Recommendation: do W3 first and revisit only if the handover or D4's cost
still shows up in measurements.

**D7. iOS: let the cached position reach the map, for display only?**
For: it is the iOS half of W2.2; without it an iPhone shows no own marker
until a fresh Best fix. Against: the enforced invariant
`INV-L-IOS-PUBLISH-INPUT-BEST-PROFILE-ONLY` says today that only a Best fix
"is emitted to Dart … or returned as last-known". A display-only output
makes that literal text false, so the invariant must be reworded to "only a
Best fix ever becomes a published coordinate" and proved by a new test. The
non-Best tag also covers genuine 100 m-tier fixes, so a display output must
filter on the fix's own time and accuracy, which are already on the wire.
The existing CI guard would pass a second output under another name
(REVIEWED), so the guard needs a new check as well. The display output must
never be added to the publish stream or to the native "last Best fix".
Recommendation: adopt, with the invariant reworded, the test and the guard
in the same change.

**D8. Deferred hydration of circles at open?**
For: the open would no longer grow with the number of circles (F21).
Against: the open-time passes assume every group is hydrated. The pass that
retires a commit cleared at open skips unhydrated groups, which breaks Rule
13.5 if groups are promoted later; the fanout settle and stranded-commit
scans read every group; Rule 5's orphan forget uses the groups present at
open; and the circle list would turn an unhydrated roster into an empty one
(REVIEWED, `nostr/mls/manager.rs:1453-1495`; `circle/manager.rs:1060-1062`).
MDK's own documentation advises hosts without a background pipeline to keep
the default. Recommendation: no, unless W0 shows hydration dominates the
open, and then as its own design with a security review.

## 7. Considered and not recommended

- Subscribing a circle as soon as its first relay connects. As drafted it
  would have left every slower relay out of ordered replay on every start
  (F14), so commits could arrive before their proposals and be dropped for
  good. It could be made safe only by a new design in which each late relay
  is issued its request singly when it connects, with its replay held, and
  with "at least one relay connected, or the full wait" kept, because a
  bucket whose relays are all still connecting fails the start after three
  attempts. That is a protocol-level change with its own security review,
  not a launch optimisation.
- Any plaintext cache of circle names, group ids or positions.
- Pre-warming a Flutter engine in `Application.onCreate`: it would run the
  UI's start-up in processes started for the boot receiver or the worker.
- Releasing stored events before end-of-stored-events (Rule 12).
- Lengthening the 228 s expiry or asking relays to keep positions longer.
- A background receive for users who turned background sharing off.
- Weakening any SQLCipher setting on the MLS store.
- A persisted "reset already done" marker: it would save more than W4.3's
  in-process latch but adds a durable fact whose failure mode is skipping
  the reset for ever.
- Google Play services location.

## 8. Suggested order

1. W0, W1, W2.1, W2.2 (Android), W2.3, W2.5, W2.7, W4.1 to W4.5. No owner
   decision needed. W1 alone removes the reported dropdown symptom.
2. D1, D2 and D7, then W2.4, W2.6 and W2.2 (iOS).
3. W3.2, then W3.1, then W3.3 and W3.4.
4. W6.1, W6.2, W5.1; then D4, D5, D6 and D8 as measurement justifies.

Rough size, from the platform review: W3.2, W4.3, W4.4 and W5.1 are small;
W3.1, W6.1 and W2.2 (iOS) are medium; W3.3 is large (a new FFI type and
constructor). Not costed: the translation work for the provisional marker
(W2.2) and for D2, each across 13 locales with the per-language review.

## 9. Not determined

- Any real duration, and therefore the relative size of W4 and W5 items.
- Which path produces the empty list on the reporting device. A debug
  build's `Failed to load circles` and `open blocked; handover=` lines would
  say.
- Whether the lifecycle already reads `resumed` before `runApp` or at the
  first build on a cold Android start. W3.1 and W3.4 are written to hold
  either way. The most likely path for the reported symptom (a first read
  before the app reads as resumed, answered "backgrounded", then re-read at
  resume) is INFERRED for the same reason.
- Whether the encrypted tile cache answers today's London tile requests
  without the network.
- Whether Android delivers a cached location on a fresh registration (bears
  on F7; the plugin code consults none).
- Whether the platform's enabled-provider list includes the passive
  provider, and which component implements `fused` and `network` on a given
  phone (D5).
- How `geolocator_apple` treats a cached position in its one-shot (its
  native source was not available).
- Crash safety of `PRAGMA rekey` on this database (D4), and whether the
  derived-key cache opens the file as reasoned.
- Steady-state message-row counts per circle (the size of F22).
- How many invitations a real account's inbox replays per start, and how
  much W6.2 can gain if both paths take the same Rust session lock (F15).

## 10. Review record

Three independent reviews of the first draft. What they changed:

| Reviewer | Finding | Where it landed |
|---|---|---|
| Security | Keeping the previous circle list on error would keep a deleted identity's circles on screen | W1 conditions, F1 |
| Security, Rust | Subscribing at the first connected relay breaks proposal-before-commit ordering | W6.1 narrowed, F14, section 7 |
| Security | Key derivation is paid per successful open, not per refused one; W3 does not reduce it | F20, D4 |
| Security, Rust | A relay still connecting is left out of ordered replay and is not re-asked | F14 |
| Security | Circle health is known only to the session | F5, W3.3 conditions |
| Security | The iOS non-Best tag also covers genuine 100 m fixes | F8, D7 |
| Rust | A cold launch sends the service no "UI is back" signal | F4, W3.1 |
| Rust | The two-phase open needs a separate store reader, not an optional session | W3.3 |
| Rust | The iOS display output changes an enforced invariant's text | D7 |
| Rust | MDK does not prefer a passphrase | D4 |
| Rust | Native work before `main()` was uncounted | row 0, W0 |
| Security | Deferred hydration breaks Rule 13.5 as drafted | D8 |
| Flutter | A full-viewport error would drop over the uncovered map after 30 s | F6, W2.1 |
| Flutter | A thrown first read would leave live receive off for minutes | W1 item 3 |
| Flutter | An open started before the foreground stamp fails or is paid twice | W3.4 |
| Flutter | `_invalidateHandoffWindowPoison` is still needed | W1 item 4 |
| Flutter | The identity test's stand-in cannot see the logout leak | W1 conditions |
| Flutter | The automatic centre must yield to a gesture in flight | W2 condition for item 3 |
| Flutter | "Initializing…" had a row but no work item | W2.7 |
| Flutter | Removing the double stream start is wrong on iOS as a simple seed | W4.5 |
| Flutter | "Markers before names" is unnecessary once names are batched | W2.5 |

The Riverpod behaviour W1 relies on was confirmed in the 2.6.1 package
source, whose checksum matches `haven/pubspec.lock`. Items the security
reviewer judged safe as drafted: W2.3, W2.5, W3.2, W4.2, W4.4 and W5.1.

## 11. Seen while investigating, outside this proposal

One existing behaviour is worth the owner's attention on its own. On
Android, when a fresh fix cannot be had, `getCurrentLocation` returns the
system's last-known position with no age limit, by a documented choice
(`services/geolocator_location_service.dart:1037-1047`, `:1279-1282`). The
foreground publisher takes its coordinate from that same call and carries
only latitude and longitude onward
(`providers/location_publish_scheduler_provider.dart:584-590`), so an old
position can be published as the current one. VERIFIED as far as those two
sites; whether anything later bounds it was not traced. This proposal does
not change it, and W2.2 must not widen it.

## 12. Implementation record

What follows was built from this proposal. **Nothing here ran on a device or
an emulator, and no launch time was measured**: every gain is the removal of
a wait read in the code, not a measured saving. Each item was implemented by
one agent and checked by an independent reviewer; the reviewers' findings
that changed the work are noted where they apply.

Owner decisions taken: **D1** yes (restore the last-selected circle); **D2**
keep today's visibility window; **D7** no (the iOS cached fix is not read
for display). D3, D4, D5, D6 and D8 were not asked and nothing was built for
them.

### 12.1 Status of each item

| Item | Status | Where |
|---|---|---|
| W0 timeline marks | Built | `haven/lib/src/utils/startup_timeline.dart`, `haven-core/src/nostr/mls/open_timings.rs` |
| W0 device capture | **Not done** | needs a device |
| W1 (all four parts) | Built | `providers/circles_provider.dart` and the consumers W1.3 names |
| W2.1 scrim and error | Built | `pages/map/map_page.dart` |
| W2.2 cached position | Built, Android only (D7) | `GeolocatorLocationService.lastKnownPositionForDisplay` |
| W2.3 opening view | Built | `pages/map/map_page.dart` |
| W2.4 restore selection | Built (D1) | `haven-core/src/circle/storage_selection.rs`, `CircleSelectionController` |
| W2.5 names in one read | Built | `_withEffectiveNames` |
| W2.6 visibility window | No change (D2) | |
| W2.7 "Initializing…" | Built | `MapPage.displayPoint` |
| W3.1 hand-back on request | Built | `services/mls_session_handover.dart`, `background_location_task.dart` |
| W3.2 release by notification | Built | `wait_for_session_release` |
| W3.3 list before the session | **Built differently** | 12.2 |
| W3.4 early open | **Not built** | 12.2 |
| W4.1 awaits together | **Not built** | 12.2 |
| W4.2 identity probe | Built | `loadInitialOnboardingFlags` |
| W4.3 reset latch | Built | `storage_reset.rs` |
| W4.4 tile eviction and bump | Built | `utils/after_first_frame.dart`, the tile cache's read |
| W4.5 one stream start | Built, Android only | `providers/background_location_provider.dart` |
| W4.6 Baseline Profile | **Not done** | needs a device to record the profile |
| W5.1 one lock hold | Built | `SessionManager::read_groups` |
| W5.2 key derivation | Not asked (D4) | |
| W5.3 upstream request | **Not done** | an ask of another project is the owner's to send |
| W6.1 connect wait | Built, with a fix found in review | 12.3 |
| W6.2 invitations | Built | 12.4 |
| W6.3 first fix on Android | Not asked (D5) | |
| W7 tests | Built with each item | |

### 12.2 Where the build departs from the proposal

- **W2.6 / D2.** There is no single "45 minutes" constant. A stored position
  is fresh for 15 minutes in Rust (`LOCATION_FRESHNESS_TTL_SECS`) and stays
  on the map for a further 30 in Dart
  (`LocationSharingService.defaultCacheEvictionGrace`). Both are unchanged.
- **W2.2.** The cached position is held to that same 30-minute grace for the
  camera as well as the marker. The first build drew the marker only inside
  the window but centred on a cached position of any age; the camera is
  what asks the tile provider for tiles, so an old position would have told
  that provider about a place Haven would otherwise never have asked about
  (Rule 10). An over-age position is now dropped where it is read. The
  accepted residual is recorded on `INV-L-ACCESS-GATE-PRECEDES-FIX`: a
  cached position inside the window centres the map, so the tile provider
  can receive requests for where the phone was up to 30 minutes ago.
- **W2.7.** Section 5 calls the bridge call a pass-through. It is not: the
  Rust constructor replaces a non-finite or out-of-range coordinate with
  0.0. The rule is kept in Dart as `MapPage.displayPoint`.
- **W3.3.** Not a two-phase open over one store handle. It is a read-only
  preview of circle **names** (`haven-core/src/circle/names_preview.rs`): a
  connection of its own, opened read-only and closed before the call
  returns, that carries no id, roster or health, so nothing that publishes
  or reads a position can be built on it. Consequences:
  - the store gained a schema stamp (`PRAGMA user_version`, written last
    and only ever raised), and the preview reads only a store stamped with
    this build's value, so **the first launch after the upgrade previews
    nothing** until the store's next full open;
  - a store beside a hot rollback journal reads as unknown, and the journal
    is left for the opener;
  - only the selector shows the names, as rows that say "Still loading…"
    and cannot be chosen. The circles sheet keeps its spinner;
  - on Android the keyring store's own read can create its Keystore
    wrapping key when that is missing, as the opener's read does. The
    preview creates no keyring entry and no database key.
  Invariants: `INV-D-CIRCLE-NAMES-PREVIEW-WRITES-NOTHING`,
  `INV-D-CIRCLE-NAMES-PREVIEW-SHOWN-ONLY-AS-NAMES`.
- **W3.4.** No early full open. `initialize()` cannot open without reaching
  the stop-and-restart handover, and a second open path was ruled out. The
  preview is the part that starts early.
- **W3.1.** No new signal: the service answers the existing resumed signal.
  The UI waits `sessionYieldTimeout` (5 s) for the release and only then
  stops the service and waits `handoverTimeout` (20 s), so the worst case
  is 25 s where it was 20. The launch gate's apply bound moved from 40 s to
  45 s with it, and the budget headroom is now 1 s on both of its lanes
  (API 34 and API 35). A cycle
  that outlasts the service's drain bound keeps its manager, and that
  resume falls back to the stop. Invariant:
  `INV-K-ANDROID-SESSION-GIVEN-BACK-ONLY-BY-RELEASE-TO-A-FOREGROUND-IN-FRONT`.
- **W4.1.** Not built. Its gain is unproven without W0's device capture
  (several of those awaits are cached reads), and it reorders the one
  sequence several guards and source-shape tests pin. Reordering it for an
  unmeasured gain was not judged worth the risk.
- **W4.4.** The eviction runs after the first frame or when 5 s pass with
  none (`kFirstFrameFallback`), so a process that never paints still
  enforces the retention.
- **W0.** The proposal's "a no-op in release" for `dart:developer`
  `Timeline` was not verified. The marks are fixed string literals with no
  arguments either way (`INV-K-SESSION-OPEN-TIMINGS-ARE-BUCKETS-ONLY`,
  `INV-K-SESSION-OPEN-TIMINGS-REACH-ONLY-THE-TRACE-TIMELINE`); MDK's exact
  count of quarantined groups is dropped, not bucketed.
- **D1.** The selection is three states (never chosen, the choice of no
  circle, a circle) in a one-row table of the encrypted circle store, and a
  trigger deletes it with its circle's row
  (`INV-D-CIRCLE-SELECTION-ENDS-WITH-ITS-CIRCLE`). With nothing ever chosen
  and exactly one circle, that circle is selected and not written back.
  The owner-accepted consequence stands, narrowed after review: a restored
  selection starts the tile prefetch around that circle's members without a
  tap at a launch in which the app is in front, or the moment a process
  started in the background is brought to the front, and never while nobody
  is looking. The first build also did it in a process iOS had relaunched
  for a location event; the map page now holds the framing and the prefetch
  back until the lifecycle reads `resumed`. In a build with
  `HAVEN_LIVE_SYNC=false` a restored selection also makes
  `memberLocationsProvider` issue that circle's relay fetch at launch and on
  its 30 s timer without a tap; the default build reads the cache only.

### 12.3 W6.1: a defect the first build introduced, and its fix

The first build issued each REQ when that REQ's own relays were up. A
circle's REQ could then end, and move the circle's cursor, while the start
was still waiting on another REQ's relay; the follow that ends the start
then added the relays the circle had left within the day from that moved
cursor, so what had been sent to those relays alone while the device was
away was never asked for (Rule 12). The independent review found it. A
start now lists each id on every relay it stands on, current and prior,
before it issues anything, so the circle's first REQ covers both from the
cursor the start began with.

Two things follow and are recorded:

- A circle with a dead relay among those it left within the day waits the
  full 5 s for its own REQ, as a circle with a dead current relay does.
- When a start cannot read a circle's prior routings and the follow can,
  the follow adds them from the cursor as it stands by then
  (`haven-core/SECURITY.md`, accepted residual).

Finding F14 and row 7 of section 2 describe the wait on both pools, and F10
a toggle that starts at false; both are true of `f2f84bd` only.

### 12.4 W6.2: what was built and what was seen

Gift wraps run on a handler chain of their own, so a replay of invitations
no longer stands ahead of positions. F15's "seven days" is the replay with
no inbox cursor; with one it is four.

Seen while building it and **not changed**: every replayed wrap still
crosses the bridge, with the identity secret, before Rust can say it was
handled before, and a wrap that is not a resolved invitation is unwrapped
again at every replay. Recognising a handled wrap before the bridge call,
and keeping a record of the wraps that are not invitations, would remove
that work. Both change the Rust intake and are possible follow-ups, not
designed here.

### 12.5 Not verified

- Any behaviour on a device: the hand-back, the cached position, the
  restored selection and the preview are proved by unit and widget tests
  over injected clocks and fakes, and by Rust integration tests, not by a
  run of the app.
- Any launch time, before or after.
- Everything in section 9 is still not determined.
