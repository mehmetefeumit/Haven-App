# Launch responsiveness: findings and proposal

Status: PROPOSAL, not implemented. Investigated at commit `f2f84bd`.
Nothing in this document was measured on a device. Every duration below is a
constant read from the code, and every claim marked VERIFIED was read in the
source at the cited line. Claims marked INFERRED are reasoned, not read.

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
label it honestly, then refine it as fresh data arrives. Nothing proposed
weakens encryption, relay verification, ingest ordering, the single-session
rule, log anonymity or the no-Google-services policy. Where a change would
touch a recorded owner decision, it is listed in section 6 as a decision for
the owner and is not assumed.

## 2. What a user waits for today

Cold launch of an onboarded user, in the order the user experiences it.

| # | What is on screen | What it is waiting for | Bound in code |
|---|---|---|---|
| 1 | OS launch screen | About twelve steps awaited one after another before `runApp` (`haven/lib/main.dart:119-265`) | none stated |
| 2 | Full-screen "Initializing…" | One FFI round trip, `HavenCore.newInstance()` (`pages/map/map_page.dart:247-258`, `:624-626`) | none stated |
| 3 | Map dimmed behind a scrim with a spinner, camera on London | A new best-accuracy own fix (`map_page.dart:73-78`, `:664-699`; `services/geolocator_location_service.dart:1033-1036`) | 30 s (`constants/location.dart:494`) |
| 4 | Spinner in the circle selector | Keyring reads, circle store open, MLS session open | none stated |
| 4a | (Android, service holds the session) same spinner, or an empty list | Stop the service, poll for the slot, restart the service, open again (`services/mls_session_handover.dart:213-284`) | 250 ms poll, 20 s ceiling |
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

**F2. A refresh of that false `[]` shows no loading. VERIFIED code; Riverpod
semantics as documented for 2.6.1.** `ref.invalidate` is a refresh, and
`AsyncValue.when` keeps previous data during a refresh by default. That
default is correct. The defect is that the previous data is the false `[]`,
so the UI looks finished throughout the wait.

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

**F5. The list of names waits for the whole MLS open, although it does not
need it. VERIFIED.** Which circles appear is decided entirely by the circle
store: a circle row plus a membership row with a visible status
(`circle/manager.rs:1015-1052`, `:1100-1106`). The MLS session only adds each
row's members and health state. The circle store is a separate SQLCipher
file opened before the session (`circle/manager.rs:307-312`), and Rule 14's
guard is keyed on the MLS database path only. Both isolates already open
the circle store today.

### 3.2 Own position

**F6. The map is hidden until a fresh own fix exists. VERIFIED.** The scrim
covers the whole viewport and blocks taps (`map_page.dart:664-699`). Tiles
and peer markers are behind it.

**F7. The first fix is always a new best-accuracy request, and the cached
position is only a failure fallback. VERIFIED.** `getCurrentLocation` issues
a one-shot at best accuracy with a 30 s limit
(`geolocator_location_service.dart:922-931`, `:1033-1036`) and reads the
last-known position only after that throws (`:1037-1047`). On Android the
vendored plugin answers a one-shot with the first new delivery and never
consults a cached location
(`third_party/geolocator_android/.../MethodCallHandlerImpl.java:232-251`).
With best accuracy it uses one provider: the platform `fused` provider on
API 31+, otherwise GPS (`.../location/LocationManagerClient.java:78-97`).

**F8. iOS discards the cached first delivery. VERIFIED code.** The native
handler tags any fix older than the session start as non-Best
(`haven/ios/Runner/HavenLocationStreamHandler.swift:326-336`) and Dart
forwards only Best (`services/ios_location_source.dart:585`). That rule
exists to keep publishing safe, but the map has no other input.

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
the create and accept flows set it. With no selection the peer provider
returns nothing (`providers/location_sharing_provider.dart:33-38`).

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
`haven/rust_builder/src/api.rs:1254-1261` (`#[frb(sync)]`), `api.rs:1558`
and `circle/manager.rs:305`. Each pass attempts every file removal and every
keyring deletion with no early exit (`haven-core/src/storage_reset.rs:94-139`).

**F19. The Android service and its second Flutter engine start right after
the first frame. VERIFIED wiring; CPU contention INFERRED.**

### 3.5 The open itself (Rust)

**F20. The MLS database runs key derivation twice per open. VERIFIED against
the pinned sources.** Haven passes a bare 64-character hex string
(`nostr/mls/storage.rs:1436-1437`). SQLCipher skips derivation only for a
value wrapped as `x'…'` (pinned `sqlcipher/sqlite3.c:112635-112639`), so it
runs PBKDF2 at 256,000 iterations (`sqlite3.c:110888`), once per connection,
and the open creates two connections (`nostr/mls/manager.rs:1365-1367`,
`:1427`). This is a recorded decision, "F5" (`haven-core/SECURITY.md:3315-3320`).
The circle store and tile cache already use raw keys
(`circle/storage.rs:559-561`).

**F21. Every circle is hydrated inside the open. VERIFIED.** The pinned MDK
offers a deferred mode that Haven does not use
(`cgka-session/src/lib.rs:109-120`, `:393-396`). Cost grows with circles and
members.

**F22. The open-time sweep reads every retained message row of every circle.
VERIFIED structure; row counts not determined.**
(`nostr/mls/manager.rs:1454`.)

**F23. Listing circles takes the session lock one plus five times per
circle. VERIFIED structure; latency effect INFERRED.**
(`circle/manager.rs:1015-1052`.)

**F24. Startup tile eviction can block the first tile reads. VERIFIED locks.**
Eviction holds the write connection for a whole transaction, and a tile read
needs that connection whenever the tile was last touched more than an hour
ago.

### 3.6 Measurement

**F25. Nothing measures launch. VERIFIED by search.** No startup timeline,
no budget, no benchmark. MDK's own `open_timings()` is never read.

## 4. What is inherent and stays

These are not defects and the proposal does not touch them.

- The MLS session must be open to send or receive, and only one may be live
  per database (Rule 14).
- A stored batch is released at the first relay's end-of-stored-events so
  proposals are applied before commits (Rule 12).
- A peer's current position exists on relays for 228 s after they publish,
  and peers publish every 72 to 168 s. A peer who is not sharing has no
  current position anywhere; their stored last position is the only thing
  the phone can show.
- With background sharing off, nothing receives while the app is closed.
- After a reboot the operating system's position cache can be empty, and a
  first satellite fix takes time.

## 5. Proposal

Grouped by outcome. Each item names the facility it relies on and the
invariant it must keep.

### W0. Measure first

Add a startup timeline (`dart:developer` `Timeline`, a no-op in release and
not a log), read MDK's `open_timings()` into bucketed values only (Rule 15),
and capture `flutter run --profile --trace-startup` plus Android
`reportFullyDrawn` on a real device. Without this, items in W4 and W5 cannot
be ranked. W1 to W3 do not depend on it: they are structural.

### W1. Never show a false "no circles" (fixes the dropdown symptom)

1. `circlesProvider` stops returning `[]` on failure. A failed read becomes
   an error state, and the existing re-read at the next session open stays.
   Facility: Riverpod 2.6.1 keeps the previous value on an error that
   follows data; widgets render with `AsyncValue.when(skipError: true, …)`
   and `selectedCircleProvider` reads `valueOrNull`.
2. A first load that cannot open yet shows loading or an honest "cannot read
   your circles yet" state, never the "no circles" empty state.
3. Audit every `circlesProvider.future` awaiter, which today receives `[]`
   and would receive an error: `map_shell.dart:1488`, `:1773`, `:2075`;
   `service_providers.dart:601`; `member_profile_refresh_provider.dart:287`;
   `member_removal_provider.dart:104`; `sharing_health_provider.dart:1322`;
   `member_directory_provider.dart:32`;
   `location_publish_scheduler_provider.dart:404`.
4. Delete the workarounds that exist only because of the false `[]`
   (`_invalidateHandoffWindowPoison` and the re-subscriber's reliance on its
   500 ms debounce to outrun an empty snapshot).

Must keep: no extra session opens; type-only logs; no cache outside the
encrypted store. Existing tests that assert the empty list on failure pin the
defect and are replaced by tests of the new promise, not loosened.

### W2. Show the map and what the phone already knows, at once

1. **Stop gating the map on the own fix.** Replace the full-viewport scrim
   with a small non-blocking "locating" indicator. Keep the disclosure gate,
   the blocked-access rules and the accessibility live region.
2. **Seed the own marker from the operating system's cache, for display
   only.** Android: `LocationManager.getLastKnownLocation` across enabled
   providers, already exposed as geolocator's `getLastKnownPosition` with
   `forceAndroidLocationManager: true` and already called on the publish
   path. iOS: surface the cached delivery that already crosses the channel
   on a separate display-only output, or read `CLLocationManager.location`.
   The seed is read after the access gate, is drawn as provisional (accuracy
   ring and age), and is replaced by the first fresh fix. It writes nothing
   to disk, makes no network request and must never reach the publish path,
   the motion trigger or the stream cache.
3. **Never open on London.** Centre on the seed; without one, frame the
   selected circle's stored peer positions (flutter_map
   `MapController.fitCamera` with `CameraFit`); without those, a neutral
   wide view with the locating indicator. An automatic camera move yields to
   any user gesture.
4. **Restore the circle selection at launch** (owner decision D1).
5. **Draw markers before names, and read names in one call** (F13).
6. **Decide how long a stored peer position stays visible** (owner decision
   D2).

### W3. Android: stop paying for the session handover on every open

1. **The service gives the session back when the UI returns.** On the
   resume signal, once its in-flight cycle ends, the service disposes its
   manager. The UI's open then succeeds on the first attempt, with no
   service stop and restart. The existing stop-and-poll handover stays as
   the fallback for a service that started before any UI existed.
2. **Wait for the release by notification, not a 250 ms poll**
   (`tokio::sync::Notify` on the registry behind a bounded FFI wait; the
   20 s ceiling stays).
3. **Two-phase open, so the list does not wait for the MLS session** (F5).
   Open the circle store first and serve circle rows, membership and the
   stored selection from it; then open the session and add members and
   health state. On Android the list then appears even while the session is
   being handed back. Rule 14 is untouched: no second MLS session exists.
   Stored peer positions are served in phase one only after removal of a
   member deletes that member's stored rows in Rust at the point the commit
   is applied; today a stored row can outlive a removal until a roster
   reconcile, and the roster filter needs the session
   (`location_sharing_service.dart:513-518`).
4. **Start the open before the first frame**, after the pending-wipe retry
   and storage reset that must precede any open, for an onboarded user in
   the foreground.

### W4. Shorten the stretch before the first frame

1. Await independent steps together (Dart 3 record `.wait`), keeping the
   log silencer first, the wipe retry before the reset, and the reset before
   any store opens.
2. Skip the identity probe unless both onboarding flags are absent.
3. Give the storage reset a process-wide latch, set only when a pass had no
   failed removal, and move the first call off the UI thread. Three full
   passes become one.
4. Run tile eviction after the first paint and make the tile read's
   access-time bump non-blocking.
5. Remove the cold-start double stream start (F10).
6. Android Baseline Profile (`androidx.profileinstaller`, an AndroidX
   library with no Google Play services) once W0 shows where ART time goes.

### W5. Make the open cheaper (each needs security review)

1. One session-lock hold for the whole circle list (F23).
2. Deferred hydration with MDK's `SessionConfig::defer_group_hydration()`,
   hydrating the selected circle first. MDK's documentation advises hosts
   without a background pipeline to keep the default, and the "cleared
   commit is retired before the first engine call" ordering (Rule 13.5) must
   be re-proved. Adopt only if W0 shows hydration dominates.
3. The MLS key derivation (owner decision D4).
4. Ask MDK upstream for the accessors that would remove the second
   connection (tracker `T-SECOND-HANDLE`).

### W6. Faster fresh data

1. Do not hold circle subscriptions on the inbox pool or on the slowest
   relay (F14). Rule 12 already records a relay that was not connected when
   it took the request as owing its history, and re-issues to it alone when
   it reconnects. Bound only the wait, never the subscribe call (a previous
   regression is recorded at `relay/live_sync/config.rs:160-176`).
2. Keep replayed invitations from delaying positions (F15), preserving
   per-circle event order.
3. A faster first fresh own fix on Android by asking a coarse and a precise
   provider together (owner decision D5).

### W7. Hold the result with tests

Each promise gets a test that fails when it breaks, with injected clocks and
completers and no sleeps:

- A circle that exists is never rendered as "no circles" while a load or
  refresh is in flight or has failed.
- With a stored peer position and an own fix that never completes, the map
  is uncovered and the peer marker is drawn.
- A provisional own position is never published and never satisfies the
  freshness check.
- With the service holding the session, the UI opens without stopping it.
- With one relay that never connects, a healthy relay receives the circle
  subscription before the connect wait expires (paused tokio time).
- The reset performs its deletions once per process.

## 6. Decisions for the owner

Each has more than one defensible answer. The recommendation is mine; the
choice is the owner's.

**D1. Restore a circle at launch?**
For: without it, stored peer positions cannot be seen until a tap, which
contradicts "ready when opened". Against: with several circles an
automatically chosen one may surprise, and remembering the last-viewed
circle is a new stored fact. If adopted it belongs only in the encrypted
circle store (a `user_settings` table exists), never in SharedPreferences.
Recommendation: restore the last selection, and select the only circle when
there is exactly one.

**D2. How long is a stored peer position visible?**
Today about 45 minutes, although the store keeps 24 hours. For a longer
window: "where were they last" is the only information available for a peer
who stopped sharing, and the data is already on the phone. Against: an old
marker can be read as current. Recommendation: show for the full retention
with an unmistakable age (hours as well as minutes) and a distinct stale
style; the 24 h retention and purge do not change.

**D3. Store the user's own last position?**
For: an instant own marker even when the system cache is empty. Against: it
reverses a stated design choice and puts a coordinate at rest.
Recommendation: no. The system cache (W2.2) gives most of the benefit with
nothing new at rest.

**D4. MLS database key derivation.**
For keeping it: it is a recorded defense-in-depth decision, it follows
MDK's default path, and changing it means a re-key of the most critical
store. For removing it: the key is 32 random bytes, so derivation adds no
resistance to guessing, and it costs two derivations per open, paid again on
every Android return to the foreground until W3 lands. Recommendation:
measure in W0 first; decide with the security reviewer if it is material.

**D5. Use a coarse provider for a fast first fix on Android?**
For: a network-based position usually arrives far sooner than a satellite
fix. Against: on many phones the network provider is implemented by a
Google component and can send nearby Wi-Fi and cell identifiers to Google
when the user's system setting allows it; Haven would be asking for that
lookup. The same question already applies to the `fused` provider Haven
uses on API 31+. Recommendation: decide explicitly; W2.2's cache read gives
a fast first marker without it.

**D6. One shared session for both Android isolates?**
For: it removes the handover entirely and is literally one session.
Against: two Dart drivers on one engine, and the foreground and background
lifecycle claims would need redesign. Recommendation: do W3 first and
revisit only if the handover still shows up in measurements.

## 7. Considered and not recommended

- Any plaintext cache of circle names, group ids or positions.
- Pre-warming a Flutter engine in `Application.onCreate`: it would run the
  UI's start-up in processes started for the boot receiver or the worker.
- Releasing stored events before end-of-stored-events (Rule 12).
- Lengthening the 228 s expiry or asking relays to keep positions longer.
- A background receive for users who turned background sharing off.
- Weakening any SQLCipher setting on the MLS store.
- Google Play services location.

## 8. Suggested order

1. W0, W1, W2.1 to W2.3, W2.5, W4.1 to W4.5. No owner decision needed.
2. D1 and D2, then W2.4 and W2.6.
3. W3.1, W3.2, W3.4, then W3.3.
4. W6.1, W6.2, then W5 as measurement justifies.

## 9. Not determined

- Any real duration, and therefore the relative size of W4 and W5 items.
- Which path produces the empty list on the reporting device. A debug
  build's `Failed to load circles` and `open blocked; handover=` lines would
  say.
- Whether the lifecycle already reads `resumed` at the first build on a cold
  Android start.
- How `geolocator_apple` treats a cached position in its one-shot (its
  native source was not available).
- Steady-state message-row counts per circle (the size of F22).
- How many invitations a real account's inbox replays per start (F15).
