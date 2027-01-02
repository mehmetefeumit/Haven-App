# Security Policy

## Supported Versions

| Version | Supported          |
| ------- | ------------------ |
| 0.1.x   | :white_check_mark: |

## Reporting a Vulnerability

If you discover a security vulnerability, please report it privately by emailing the maintainers. Do not open a public issue.

## Known Vulnerabilities

`scripts/ci/dependency_audit.py` (`audit.yml`) treats every RustSec
vulnerability and informational warning (unmaintained, unsound, notice), every
yanked crate, every pub advisory and every vendored package behind upstream as
a finding (owner decision D1, `docs/CI_RESTRUCTURE_PLAN.md` §8.5). A pull
request or push fails only on a finding it brings; the daily run
(`audit-daily.yml`) files one issue per finding in what is merged, and the
release gate refuses to release while any finding stands. The open issues
labelled `dependency-audit` list every finding that stands; this file records
the advisories below. The only exceptions are the reviewed ignores in
`haven-core/.cargo/audit.toml`, each justified there with a `# review-by:` date
at most 90 days out, named in CLAUDE.md's "Audit exceptions" line and kept as an
open issue (owner ruling 2026-12-20); one past its date, or an ignored advisory
`cargo update` would clear from a lockfile, is a finding; an ignore that stops
matching any advisory is itself a finding, and is deleted rather than left to
silence the advisory's return.

### Open

- **RUSTSEC-2026-0574 to -0582** — nine unsoundness advisories against
  `heapless` 0.8.0, fixed only in 0.9.4. `faster-hex` 0.10 (`^0.8`) brings it
  in under `nostr` 0.45.7, at the rev MDK v0.24.0 pins, in every root that
  resolves `nostr`, and no compatible update clears it. It is compiled but
  never called: `faster-hex` lists it in a `cfg(not(feature = "alloc"))`
  target table, which Cargo builds whatever the features, and its one use is
  `#[cfg(not(feature = "alloc"))]`, while `nostr`'s `std` enables `alloc`.
  Ignored in `audit.toml` on that ground (owner ruling 2026-12-20). Lifted by
  an MDK bump to a `nostr` rev that allows `faster-hex` ≥ 1.0, where
  `heapless` is optional (`docs/MDK_UPSTREAM_TRACKER.md` T-NOSTR-FASTER-HEX).

### Resolved

- **The MDK v0.24.0 migration** (lockfiles only where named):
  - **`curve25519-dalek`**: every lockfile resolves only 5.1.0; the 4.x line,
    fixed for RUSTSEC-2026-0620 on 2026-12-30 (below), is no longer resolved.
  - **RUSTSEC-2026-0330 / -0331** (`libcrux-kem`): 0.0.10 everywhere; ignore
    deleted. **RUSTSEC-2024-0384** (`instant`): no longer resolved; ignore
    deleted.
  - **RUSTSEC-2026-0237 / -0243** (`nostr-relay-builder` / `nostr-relay-pool`,
    unmaintained): `nostr-sdk` 0.45 holds what they did; no lockfile resolves
    either.
  - **RUSTSEC-2026-0253** (`lru` 0.18.0) → 0.18.5 and **RUSTSEC-2026-0306**
    (`faster-hex` 0.10.0) → 0.10.1, both compatible.
  - **RUSTSEC-2026-0387** (`crypto-bigint` 0.5.5): the MDK graph resolves
    0.7.12, and `haven-logscan` and `haven-local-blossom` moved to `k256`
    0.14, so no lockfile resolves 0.5.5 and the ignore was deleted.
  - **RUSTSEC-2026-0459** (SQLite before 3.54.0; the audit judges git-sourced
    crates since 2026-12-20): `libsqlite3-sys` 0.39.1 at `rusqlite@0f1ab73`
    builds SQLCipher 4.20.0 on SQLite 3.54.1, which the compiled
    `SQLITE_VERSION` confirms, in `haven-core`, `haven/rust_builder` and
    `tooling/soak`, so no lockfile matches it and the ignore was deleted
    (`docs/MDK_UPSTREAM_TRACKER.md` T-LIBSQLITE-PATCH).
- **RUSTSEC-2026-0620** (2026-12-30, lockfile-only) — `curve25519-dalek`'s
  AVX-512 backend could return a wrong point for a scalar multiplication on an
  attacker-chosen Edwards or Ristretto point (x86_64 only). 4.1.3 → **4.1.4**,
  the backported fix, in `haven-core`, `haven/rust_builder` and `tooling/soak`;
  it served `ed25519-dalek` 2 (the MLS signature key) and `x25519-dalek` 2
  (HPKE) until the MDK v0.24.0 migration left the 4.x line. The 5.x copy under `x-wing` has been at the fixed 5.1.0 since
  2026-12-04. No Haven build compiled that backend: 4.x builds it only on a
  nightly compiler, and 5.0.0, resolved until 2026-12-04, only with AVX-512
  target features or its own `cfg`, which Haven never set. The `audit.toml`
  exception and the guard that kept nightly out for it are gone.
- **RUSTSEC-2026-0729 / -0730** (2026-12-30, lockfile-only) — `tiny_http`
  0.12.0 → **0.12.2**: header injection and request smuggling. It is only in
  `tooling/e2e/local-blossom`, the Blossom server the E2E lanes run on
  loopback, and is never shipped.
- **The 2026-10-29 batch**, lockfile-only, with no manifest change, in every
  root that resolved each crate:
  - **RUSTSEC-2026-0365** (`negentropy` 0.5.0 / 0.5.1 → 0.5.2; also yanked).
    This was a remote DoS: a relay's NIP-77 message could declare a huge
    `IdList` count and abort the process on allocation. It was reachable because
    Haven runs NIP-77 on its publish pool.
  - **RUSTSEC-2026-0346 / -0347 / -0348 / -0349** (`rustls` 0.23.45 → 0.23.46),
    **RUSTSEC-2026-0382** (`rustls-webpki` 0.103.15 → 0.103.16) and
    **RUSTSEC-2026-0381** (`webpki-roots` → 1.0.10). These cover a ServerHello
    downgrade, a pre-authentication allocation, and trust in distrusted
    intermediates. They were reachable on every relay and Blossom TLS
    connection.
  - **RUSTSEC-2026-0385** (`ctutils` 0.4.2 → 0.4.4) and **RUSTSEC-2026-0338 to
    -0342** (`quinn-proto` → 0.11.18). `quinn-proto` is in the lockfiles but is
    not compiled, because `reqwest`'s `http3` is off. Moving it in
    `haven/rust_builder` also moved `rand` 0.10.0 → 0.10.1.
  - **RUSTSEC-2026-0387** (`crypto-bigint` 0.5.5) and **RUSTSEC-2026-0330 /
    -0331** (`libcrux-kem` 0.0.9) had no semver-compatible fix then and were
    ignored in `audit.toml` until the MDK v0.24.0 migration (above).
- **RUSTSEC-2026-0073 / -0075 / -0124 / -0207 / -0208 / -0209 / -0211 /
  -0212** (the `libcrux` crypto family) — compiled but unreached under MDK
  v0.9.4, and ignored in `audit.toml` on that ground. The MDK v0.10.4 graph
  resolves fixed versions, so the ignores were deleted with the bump and a
  return of any of them fails `cargo audit`.
- **RUSTSEC-2026-0225 / -0226 / -0227 / -0228 / -0229 / -0230** (`nostr`
  0.44.6) and **RUSTSEC-2026-0231 / -0232** (`nostr-relay-pool` 0.44.2) — a
  coordinated batch published 2026-08-01. Fixed by resolving `nostr` to 0.44.7
  and `nostr-relay-pool` to 0.44.3 in **both** lockfiles (2026-08-02); the
  declared constraints are caret `0.44`, so no manifest change was needed.

  Three are directly reachable from Haven's own inputs and are the reason this
  is not a routine bump:

  - **-0232, "Processing of unverified relay events"** (7.5) — Haven ingests
    relay events continuously (kind 445 group messages, 1059 gift wraps, 0/10002
    profile-plane reads). Anything a relay can hand back reaches this path.
  - **-0227, "NIP-44 v2 decryption permits resource exhaustion"** (7.5) — NIP-44
    v2 is the inner layer of the NIP-59 gift wraps carrying kind-444 Welcomes,
    so a hostile or malformed 1059 is a remote input. Same reachability argument
    as RUSTSEC-2026-0216 below, which is a recurrence of the same class.
  - **-0231, "Relay authentication challenges can exhaust memory"** (7.5) — any
    relay Haven connects to can send an AUTH challenge.

  The remaining three are not reachable here but were fixed by the same bump:
  -0226 (wallet event parsers) and -0225 (Debug output exposing NIP-46/NIP-60
  credentials) cover NIPs Haven does not implement — no remote signer, no
  wallet; -0229 (NIP-98 HTTP auth) is unused, Haven's Blossom authorization is
  kind 24242; -0230 (empty NIP-50 search filters) is unused, Haven issues no
  search filters; -0228 (NIP-04) is unused, Haven is NIP-44 only.

- **RUSTSEC-2026-0216** — `nostr` 0.44.2, remote DoS via a malformed NIP-44 v2
  payload (CVSS 7.5; the version was also yanked). Directly relevant: NIP-44 v2
  is the inner layer of the NIP-59 gift wraps Haven ingests from relays for
  kind-444 Welcomes, so a hostile or malformed 1059 was a remote input to the
  affected code. Fixed by resolving `nostr` to 0.44.6 in **both** lockfiles
  (2026-07-27).
- **RUSTSEC-2026-0049 / -0098 / -0099 / -0104** (`rustls-webpki` 0.103.9) and
  **RUSTSEC-2026-0009** (`time` 0.3.46) — TLS certificate/CRL validation flaws
  (incl. a reachable parser panic) and a stack-exhaustion DoS. These were
  present ONLY in `haven/rust_builder/Cargo.lock` — the resolution that ships in
  the app — while `haven-core` had already moved past them, and the audit job
  scanned only `haven-core`, so they were never reported. Fixed by updating that
  lockfile to `rustls-webpki` 0.103.13 / `time` 0.3.54, and the audit workflow
  now scans both lockfiles (2026-07-27).

## Network Threat Model

Haven does not implement network-level anonymity. Relay connections originate
from the user's real IP address, which a relay operator can correlate with
the pubkeys it sees publishing events. Users who require IP-level unlinkability
should run Haven behind a VPN.

Once a user saves a **public Nostr profile** (public-by-default; published on
save — see *Public Nostr Profiles* below), three additional exposures apply:

- **Blossom viewer-IP leak (incl. attacker-chosen host).** Downloading a
  member's profile picture contacts the Blossom host named in that member's
  kind-0 `picture` URL, revealing the **viewer's IP** to it. Because that URL
  is chosen by the member (i.e. attacker-controlled), a malicious member can
  point it at a host they operate and harvest co-members' IPs on every fetch.
  Haven bounds this with connect-time anti-SSRF IP filtering (loopback /
  RFC-1918 / link-local / ULA / multicast / unspecified rejected after DNS
  resolution, and at every redirect hop), but a legitimate-looking public host
  still sees viewer IPs — irreducible for public hosting; use a VPN. A
  content-addressed picture URL may redirect (BUD-01; Primal always does),
  and each of its at most three hops sees the viewer's IP too.
- **Roster-association leak on fetch.** A relay serving profile fetches sees
  which pubkeys a client asks about. Haven asks the curated profile pool
  (`profile::relay_pool`) — never a circle's relays, never the discovery plane —
  ONE author per REQ, each from the one pool relay a salted rendezvous hash
  assigns it and at most one more — on a miss, or in the same cycle when the
  first did not answer — in one-shot REQs with no standing subscription and no
  NIP-42 AUTH answer. No relay sees a roster in one request,
  but each sees an install-specific slice of the union of all circles' members,
  and two members of one circle can land on the same relay (P1, under
  *Profile-plane relay separation* below).
- **Permanence.** A published kind-0 is effectively permanent: replaceable ≠
  erasable — indexers and archives keep revisions, and NIP-09 deletion is
  best-effort. The pubkey ↔ name/photo binding survives "delete".

**Relay planes.** Haven keeps four relay lists apart: the account plane (the
user's KeyPackage list, seeded from `PRODUCTION_DEFAULT_RELAYS`, and Inbox
list, seeded from `PRODUCTION_INBOX_RELAYS` — the same relays less
`relay.damus.io`, which takes a kind 1059 and then serves it only to a client
that answers NIP-42 AUTH (Haven's own inbox reads do, "The identity's NIP-42
connections" below, but an inbox there depends on that succeeding and is
unreadable to a client that does not answer, so the seed prefers relays that
need no identity proof; probed 2026-11-16,
`tests/fixtures/relay_read_gating_2026-11-16.json`, pinned by
`tests/inbox_default_read_gating.rs`), then `relay.ditto.pub`, whose other relay
software keeps one implementation's default config from gating every seeded
inbox (owner-directed 2026-11-16; the same test holds that the seed spans two
implementations); an install whose stored inbox list was still exactly the
old three-relay seed becomes the current seed once, at the circle manager's
open (`CircleStorage::retire_gated_inbox_seed`), and a list the user changed
is left alone: kinds 10050, 10002 and 30443, the inbound kind 1059 and
the inbox REQ — the user's pubkey is visible there by design), the discovery
plane
(`PRODUCTION_DISCOVERY_RELAYS`: other accounts' relay lists and KeyPackages
are read there, and, owner-directed 2026-11-12, the relay-list heal also
copies the account's own kinds 10002 and 10050 there — the configured lists,
private relays included — so an inviter holding only a bare pubkey finds
them, as White Noise and MDK do; never a kind 30443, and an opt-out's empty
replacement and kind 5 go there too), the profile plane
(`PRODUCTION_PROFILE_RELAYS`: kind 0) and, since 2026-10-31, the location
plane (`PRODUCTION_LOCATION_RELAYS`: the kind 445 of the circles Haven
creates). Only an own relay confirms the account reachable
(`RelayListCategoryOutcomeFfi::own_confirmed`). The seed and discovery lists
share hosts; the profile and location pools share none with any other
built-in list (`tests/profile_plane_separation.rs`).

### The relay-plane allow matrix

Which frame a relay holding each role may receive from Haven. The table is
`ROWS` in `tooling/e2e/local-relay/src/planes/policy.rs`, the one policy every
proof below judges with (`planes::judge::judge`); the crate test
`the_documented_matrix_is_the_policy` fails when this table and `ROWS` differ,
and `the_exported_matrix_is_current` pins the export
(`tooling/e2e/relay_planes.json`, read by the Dart mirror test only). A frame
no row's shape admits — a stray tag or filter key, a filter spanning two rows,
a REQ whose filters land on two planes, `COUNT`, a `CLOSE` naming a
subscription its relay was never sent, a `NEG-*` naming a session its
connection never opened — is unknown; one a row
admits on a relay its binding does not is a crossing. An answer to a relay's
NIP-42 challenge (`AUTH-22242`, "The identity's NIP-42 connections" below) is
judged with everything its connection carried, before and after it: any frame
there but a `CLOSE` or a `REQ-1059-P` read of the answering key's own gift
wraps, or an answer under a second key, is a crossing
(`plane-auth-shared-connection`), since the answer ties that key to the whole
connection. Haven makes no other authenticated connection: an answer on one
that carried an event is a defect. The judge still admits one such shape,
which nothing in Haven produces: a connection that carries nothing but answers
under one key and one kind-1059 or kind-445 event its relay had answered `OK
false auth-required:` at or before the answer, read off the relay's own
answers, which the judge is handed beside the client's frames
(`judge_answered`; the E2E journal's relay-side `OK`s). Anywhere else, an
answer off the author's own inbox list is a crossing. The soak hands the
judge no relay answers: none of its relays refuses a write for want of
authentication, so every such answer there is a crossing. A relay holding several
roles admits their union: an account's inbox and key-package lists may share a
relay; an own list with a location or discovery relay, and an invitee's list
with any relay, only when the world or lane being judged declares the pair;
and a profile relay shares with nothing, nor a location relay with discovery.
Any other sharing refuses the judgement.
Memberships are intervals, so a frame is judged against what its relay held
when it was sent; a circle's routing counts from the commit's staging.

| Row | Frame | Kinds | Exactly once / required | May repeat / optional | Limit | Author | Admitted on |
|---|---|---|---|---|---|---|---|
| `EV-445C` | EVENT | 445 | `h` | none | - | ephemeral (no known identity), used once | a relay of the `h` circle's routing kept at the instant (the targets frozen at staging, a routing the change leaves included) |
| `EV-445A` | EVENT | 445 | `h`, `expiration` | none | - | ephemeral (no known identity), used once | a relay of the `h` circle's routing current at the instant, or one it left at or after the event's `created_at`; `0 < expiration - created_at <= 228` |
| `EV-1059` | EVENT | 1059 | `p` | none | - | ephemeral (no known identity) | a relay an inbox list of the `p` recipient named at or before the instant |
| `EV-30443` | EVENT | 30443 | `d`, `mls_protocol_version`, `i`, `mls_ciphersuite`, `mls_extensions`, `mls_proposals`, `app_components` | none | - | an account | the author's own key-package list |
| `EV-10002` | EVENT | 10002 | none | `r` | - | an account | the author's own key-package list, or a discovery relay; no relay it names holds the location, profile or discovery role without holding one of the author's own lists |
| `EV-10050` | EVENT | 10050 | none | `relay` | - | an account | the author's own inbox list, or a discovery relay; no relay it names holds the location, profile or discovery role without holding one of the author's own lists |
| `EV-0` | EVENT | 0 | none | none | - | an account | a profile relay |
| `EV-5` | EVENT | 5 | none | `e`, `a`, `k` | - | an account | a relay admitting EVERY kind it retracts (each `k`, each `a` coordinate's kind, each `e` id's kind; at least one `k` or `a`): 0 on a profile relay, 10050 / 10002 on the author's own inbox / key-package list current or former or on a discovery relay, 30443 on the current key-package list |
| `REQ-445-H` | REQ | 445 | `kinds`, `#h` | `since`, `until`, `limit` | any | - | a relay where every `#h` circle's routing stands |
| `REQ-445-IDS` | REQ | 445 | `ids`, `kinds`, `limit` | `#h` | = ids | - | a relay where the routing of every id's circle (the event index) and of every `#h` circle is kept; `limit` = the number of ids |
| `REQ-1059-P` | REQ | 1059 | `kinds`, `#p` | `since`, `limit` | at most 1000 | - | the inbox list of the one `#p` value, which is the sender when the sender is known |
| `REQ-30443-A` | REQ | 30443 | `kinds`, `authors` | `limit` | at most 64 | - | one author: the sender's own key-package list when it is the sender; otherwise a discovery relay or the author's key-package or NIP-65 write list |
| `REQ-10002-A` | REQ | 10002 | `kinds`, `authors` | `limit` | at most 64 | - | one author: the sender's own key-package list or a discovery relay when it is the sender; otherwise a discovery relay or the author's key-package or NIP-65 write list |
| `REQ-10050-A` | REQ | 10050 | `kinds`, `authors` | `limit` | at most 64 | - | one author: the sender's own inbox list or a discovery relay when it is the sender; otherwise a discovery relay or the author's inbox list |
| `REQ-0-A` | REQ | 0 | `kinds`, `authors` | `limit` | at most 4 | - | one author, a profile relay |
| `NEG-445-H` | NEG-OPEN | 445 | `kinds`, `#h`, `since`, `until`, `limit` | none | at most 16384 | - | one `#h` circle whose routing stands; opening message `6100000200` |
| `AUTH-22242` | AUTH | 22242 | `challenge`, `relay` | none | - | an account | the author's own inbox list current at the instant, on a connection that carries nothing else but `REQ-1059-P` reads of the author's own gift wraps and their `CLOSE`s; or (owner decisions D1b, D1c) a relay that answered a kind-1059 or kind-445 event `auth-required:` at or before it, on a connection that carries nothing else but that one event |

Three proofs judge with it: **L1a / L1b** on every pull request — L1a,
`every_relay_plane_receives_only_its_own_traffic_across_a_circle_lifecycle`
(`haven-core/tests/relay_plane_wire_e2e.rs`): thirteen in-process relays, one
per role, each behind a recording front (`relay::recording_front`), across a
circle's lifecycle, then a crossing planted on each plane, each reported
exactly; L1b, `ffi_account_and_profile_traffic_stays_on_its_planes`
(`haven/rust_builder/src/api.rs`'s tests): the key-package tick, both
relay-list heals and the profile's sync, read and retraction, judged with the
sender known — the soak rig's **O7** (`RelayPlaneContainment`, over worlds
with account and profile relays) and the E2E lanes' **C8**
(`haven-wire-planes` over the wire journal). As of 2026-11-03 the judge, its
own fixture suite (`tooling/e2e/local-relay/tests/wire_planes.rs`), L1a, L1b
O7 and C8 are in place. C8 runs inside the core-flow lanes' wire-oracle step, on
the poll and live-sync variants alike: each proxy listen declares the roles
its relay holds (7788 the account's inbox and key-package relay, which the
harness's default-relay override also makes discovery's — production's own
seed ∩ discovery overlap, declared; 7789 the location pool's entry), each
circle's routing is declared into the journal by the drive, and every
non-harness client→relay frame below the sentinel is judged. It cannot see
Blossom (HTTP, not a relay frame), a frame on a lane without the recorder —
the multi-relay lanes that run without it read each relay's store instead,
which shows no REQ, no NEG and no expired location (`plane_store_check.dart`)
— or which of two roles sharing one listen a frame was for. O7 grades every frame
every device of a soak world sent, after every arm and after the long faulted
nemesis phase, against the ground truth the rig decided (each circle's routing
from the instant it staged it, each device's own lists, the profile pool); its
own controls plant a kind 0 on a location relay, an inbox REQ on a location
relay, a location on a relay its circle never named and a `CLOSE` naming a
subscription its relay was never sent (`tooling/soak/tests/oracles.rs`), and S26 drives the
profile and key-package planes under a downed profile relay. It does not grade
the exact left-routing rule (a member that has not applied a relay change
still seals for the routing it holds, and only L1a judges with one sender) or
the discovery plane, which a soak process points at a port that refuses every
dial. L1a also
holds that no client dials a relay outside its world: in a build with
`test-utils` the admission policy every relay client carries (Rule 16's
`VerifiedEvents`) notes each relay URL before the pool's connection attempt
(`relay::dial_witness`) and admits it exactly as the trait's default does —
the same policy, not a second one, and compiled out of every shipped build.
On its first run L1a found, and the fix closed, the live plane sending a
circle's `CLOSE` to every relay of its pool when it dropped that circle's REQ
— the inbox relay and every other circle's relays learned a subscription id
that joined their planes; it now goes only to the relays that hold the
subscription.
Its last phase pins what the product does today with an invitee's relay
lists that name other planes (the Welcome goes to every relay of the inbox
list, and the key-package lookup to every relay of the NIP-65 write set): the finding set it expects becomes empty when a
rule drops such entries. Residuals: L1a and C8 judge with no
sender, so a request on another identity's own list (an inbox REQ by `#p` of
an account other than the device's) passes there — the per-identity bindings
are proved by L1b and by O7 on a device's own and alias endpoints (O7 judges a
frame on a plane's canonical endpoint — catch-up sweeps, the rig's inbox reads,
an invite's key-package lookup — with no sender too), and C8 proves role
placement on the hermetic lanes, not those bindings.

### The location relay pool

A circle created without named relays — every create the app's UI makes — gets
`min(3, n)` distinct relays drawn with `OsRng` from `PRODUCTION_LOCATION_RELAYS`
(eight entries, `circle::location_pool`; a debug build may install a test list
with `set_location_relays_for_test`, which release builds compile out). Each
entry is normalised, de-duplicated by authority (host and port) and kept only
if `foreign_relay_dialable` admits it and the hard tier below leaves it in; `n`
is how many are left. Two exclusion tiers decide which:

- **Hard — the creator's own identity relays.** No relay whose authority
  appears in the user's Inbox, KeyPackage or Profile lists, the curated profile
  pool, the retired profile relays, the discovery plane, or a contamination-ledger
  row recorded as an inbox, key-package or discovery relay
  (`CircleStorage::identity_relay_authorities`) is ever picked, however it is
  spelled. A Welcome row is not in the tier: that relay took an ephemeral-key
  gift wrap `p`-tagged to an invitee and never saw this account's pubkey. When nothing is left the create is
  refused with the typed `CircleError::NoLocationRelay`
  (`RefusalFfi::NoLocationRelay`, fixed copy telling the user their own lists
  cover every relay Haven uses for circles) before anything is persisted. There
  is no fallback to the full pool, the inbox or the seed.
- **Soft — the invitees' relays.** An entry an invitee lists as an inbox relay
  or a NIP-65 read or write relay is taken only to fill up to `min(3, n)` when
  too few others are left, so a crafted invitee list can neither steer the
  circle onto one relay — the creator's identity relay included — nor block the
  create.

On default settings a location relay therefore receives the circle's kind-445
events, its `#h` REQs, catch-up fetches and NIP-77 passes, and never the inbox
REQ (`#p` = the user's pubkey), a gift wrap, a relay list, a KeyPackage or a
kind 0 of this account. The picked set is the circle's routing component and is
recorded in the contamination ledger as `CircleRouting`, so it never enters the
profile pool. The pick logs nothing. Tests: `tests/location_pool_e2e.rs`,
`tests/location_pool_override.rs` and the unit tests in
`circle/location_pool.rs`; `check_profile_privacy_boundaries.sh` checks 9b
(CSPRNG only), 11 (the named tests exist), 12b (no library test installs the
override) and 14b (every entry has a dated vetting row).

**What remains.**

- One device IP across all four planes, and an iOS background burst that opens
  and closes the whole relay union in the same seconds (P6, RC1).
- Welcome delivery and the KeyPackage fetch still go to the invitee's own
  10050/10002 relays, and an invitee added later whose lists name one of the
  circle's relays causes no re-pick.
- Circles created before 2026-10-31 and circles other clients create keep their
  relays: a change is a commit every member must receive.
- A relay the user removed from their inbox is excluded only best-effort,
  because the ledger keeps a relay's first source only (P7).
- Smaller operators make "all three relays dark" likelier; only an admin's
  relay change rescues such a circle, and `circleRecovery` names the condition
  only while a change awaits a relay's acknowledgement (`AwaitingRelays`).
- A user who puts every pool relay on their own lists cannot create a circle
  until they remove one; the typed refusal says so.

#### The location pool is Haven-specific (LOCATION-POOL)

`PRODUCTION_LOCATION_RELAYS` is a list only Haven uses, and every member of a
circle Haven creates dials the same three of its relays. A network observer who
sees DNS queries or TLS SNI (an ISP, a Wi-Fi operator) can therefore infer from
those hostnames that a device runs Haven and that devices dialling the same
three are probably in one circle, where a default circle used to ride the
account seed (`relay.damus.io`, `relay.primal.net`, `nos.lol`) that most Nostr
clients dial. The pool's operators, together, can enumerate Haven users' IP
addresses, because the pool is Haven-specific. Accepted with the relay-plane
segregation (owner-approved 2026-10-31); there is no mitigation beyond the
recorded absence of network-level unlinkability (P6), and copy must not present
Haven's choice of circle relays as hiding Haven use from the network.

### Relay events are verified by Haven before anything acts on them

A relay is untrusted. It can withhold an event, delay it, reorder it and
replay it. Group traffic is built to tolerate all four (Security Rule 12); a
replaceable or addressable event (kind 0, 10002, 10050, 30443) is only as
fresh as the newest copy the relays that were asked chose to serve, so a relay
asked alone, or the only one to answer in time, can still pass an older
genuine version as current. What a relay must not be able to do is make Haven
act on an event its author did not sign.

**Why Haven checks.** `nostr-sdk` 0.45.6, which owns every relay socket, checks
every `EVENT` itself before it asks its admission hook (`relay/inner.rs:1643`):
it recomputes the id from the event's fields each time, and skips the signature
check only for an event whose id and signature are the pair it has already
verified (`shared.rs:40-69`). Haven's policy still calls `Event::verify()` on
every event, so what a relay event must pass does not rest on the pool's check.
What rests on it is everything a relay could otherwise choose by itself: the
fields signed into the user's own profile when an edit is merged, the name and
picture of a circle member, where an invitation is sent, which of the user's
own events are deleted, and whether a group commit is taken in or lost.

**What Haven verifies.** Every `EVENT` frame the pool would otherwise hand on,
from every relay, on both relay clients (the publish/fetch client behind
`RelayManager` and the live-sync engine client): that the id is the hash of the
event's fields, and that the signature is its author's over that id
(`Event::verify()`). Never the signature alone — a signature covers only the
claimed id, so it still holds over fields swapped under a genuine id. The id is
recomputed from the parsed fields, so a genuine event a relay spells with its
keys in another order, an extra field or other escapes verifies as itself.

**Where, and why there.** In the relay pool's admission hook (`VerifiedEvents`,
`haven-core/src/relay/verified.rs`). The pool calls it for each frame that
passed the pool's own checks — its size and tag limits, NIP-40 expiry and its
own verification — and before its database,
before its id-keyed stream de-duplication and before any notification. The
placement is the point. The pool, Haven's per-relay read, the catch-up pager,
the engine and the refused-object ledger each remember an event by its id; a
forgery that reached any of them would be remembered as *the* event with that
id, and the genuine copy — from the same relay a moment later, or from an
honest one — would be discarded as a repeat. A check made on what the pool
hands back would refuse the forgery and have nothing left. Checked in the hook,
a claimed id is the true id everywhere downstream, and every existing id-keyed
memory becomes sound without changing.

One constructor, `verified_client`, builds every relay client in shipped code.
It installs that policy and nothing that could undo it: the client is given no
gossip store. `scripts/ci/check_engine_client_options.sh` (check 11) fails if that
file's product code — above its test module or below it — holds a second
construction, names the policy twice or names a gossip store at all, and if
any other source file under `haven-core/src`, `haven/rust_builder/src` or
`tooling/soak/src` names a `Client` or `RelayPool` construction, other than the
marked test witnesses in the files and test modules it lists for them. It is a
text scan: integration tests under `tests/` are not read, and a construction
it cannot spell — a `Default` the compiler infers, a macro handed the type as
an identifier, a constructor a trait provides — is not seen. A client type
with no `Default` that only `verified_client` can build would close that
structurally and is not done; what catches a call site that stops using the
constructor today is the forged-event tests below.

Everything MDK's runtime sends goes through Haven's own transport adapter
(`relay/runtime_transport.rs`, `HavenAdapter`), built once per session, by the
session's open, over the publish client, so whatever a relay sends back passes
the same policy. MDK's own adapter and relay client are not used: the adapter
crate is built with no feature but `default`, which leaves the relay client
out, and `scripts/ci/check_publish_client_no_subscription.sh` check 1 bans
naming either. The adapter's activation entries do nothing, its `receive`
delivers nothing and its `read_back` asks no relay (the same check), so no
subscription can start through it. The publish client's relays carry the READ
flag for Haven's targeted fetches, and checks 3 and 4 ban every subscribing
call where that client is in reach. The guard reads those spellings only: the
other pool-wide calls a client offers (`fetch_events(`, `stream_events(`, an
untargeted `send_event(`) are not scanned, and `manager.rs` using only the
targeted forms is held by review and by the tests that count what each relay
is sent.

**NIP-77 carries no event, and what it leads to is verified.** Haven's own
reconciliation pass (`haven-core/src/relay/negentropy.rs`, through
`RelayManager::neg_remote_ids`) runs on the publish client as a dry run
in the download direction over an empty local set: NEG-OPEN, NEG-MSG and
NEG-CLOSE frames carry ids and nothing else, and no event crosses them. The ids
it learns are fetched by a by-id REQ on the same client, so every event the pass
leads to passes `VerifiedEvents` before the pool stores, de-duplicates or
notifies it (`a_forged_copy_served_to_a_reconciliation_fetch_never_reaches_the_engine`).
One judgement in the pass rests on this rule and on nothing else: an id the
screen refuses before authentication (a kind 445 with a duplicated `h`) is
judged final for the route it was fetched for and not asked for again while
`NegMemo` remembers it (`docs/MDK_UPSTREAM_TRACKER.md` T-NIP77-DRIVER). That is sound only because
`verify()` binds the id to the bytes. A pool that handed on unverified bytes
under a genuine id would let a relay make a genuine commit look refused for
that route, and the window would complete without it. Check 5 of
`check_publish_client_no_subscription.sh` holds the one NEG shape: one
`.sync(` call, in `neg_remote_ids`, on one relay's handle, with an empty item
set, a dry run, download only.

The publish client holds no key and never authenticates. A client is given its
authenticator when it is built; `verified_client` gives none, and the admission
policy of every client without one refuses the answer to a challenge
(`admit_auth`). Check 11 holds that no source but the one builder gives a relay
client an authenticator, and that the only one it is handed is
`identity_client`'s `Arc<Nip42Signer>`; the scan is of text and does not read
`tests/`. With one, the pool would answer a relay's NIP-42 challenge with the
identity key on a socket that carries a circle's routing id.
`a_verified_client_sent_a_challenge_writes_no_auth_frame` and
`the_policy_admits_an_answer_only_on_the_identity_client` pin it, and
`the_publish_client_never_answers_a_nip42_challenge` shows the effect against a
relay that demands authentication to write. `auth-required:` is therefore a
refusal, and nothing is ever sent again on an authenticated connection
(owner-directed 2026-12-19; below, "A relay that asks for authentication to
take a write").

### A relay that gates gift-wrap reads behind NIP-42

strfry's default configuration now restricts reads of kinds 4 and 1059 to an
authenticated reader named in the event (`restrictedReadKinds`,
`restrictReadToInvolvedPubkey`): such a relay still answers a kind-1059
publish `OK true`, and answers every unauthenticated REQ for one with `AUTH`
and `CLOSED`, in strfry's words `ERROR: auth-required: requested filter
requires authentication`. Haven reads such a relay by answering its
challenge as the recipient (below, "The identity's NIP-42 connections" and
"The live plane's inbox socket"); a relay that still refuses is reported,
never hidden:

- **The invitation poll.** A per-relay read a `CLOSED` ends with an
  `auth-required:` or `restricted:` prefix — read past one leading `error:`,
  the word strfry puts ahead of it — is refused
  (`RelayFetchOutcome::refused`), and reaches Dart as
  `InboxReadFfi::Refused`; only an `EOSE` is `Served`, and an unreached or
  unfinished read is neither. The relay's text is read for its prefix and
  never kept (Rule 15).
- **The relay settings board.** Each relay-list maintenance pass asked for
  while the app's lifecycle reads `resumed`, beside its
  inbox-list probe, asks each relay of the inbox list, and no other, the live plane's own inbox read
  — this account's gift wraps by `#p`, from now, `limit` 1 — and writes how
  each answered onto the own-relay board's `inbox_reads`, apart from the
  kind-10050 cells (`OwnRelayBoard::ask_inbox_reads`); a background burst's
  fold, and any pass asked for while the app is not resumed, asks none and
  keeps the last answers, so the read adds no background connection (P4); like the rest of the
  pass it asks nothing while the storage-reset notice is unanswered, and an
  inbox list edit forgets every answer. It discloses nothing the inbox REQ does not already
  send that relay.
- **The live plane.** The inbox REQ rides its own socket, which answers the
  challenge (below, "The live plane's inbox socket"), and is asked again the
  moment that socket authenticates. A relay that refuses it after that — or
  whose answer to the challenge it refuses — is waited out on the gated
  backoff — a minute, doubling to an hour (`GATED_BACKOFF_MIN_SECS`,
  `GATED_BACKOFF_MAX_SECS`), jittered like every repair, and decaying only
  after an hour's quiet — instead of the 30 s throttle, which would ask a
  relay that has said no, across the whole inbox lookback, 120 times an hour.
  A group REQ refused the same way keeps the pool's disposition and its 30 s
  cap. The app's consumer of the event bus falling behind is answered on the
  same gated schedule: the inbox REQ is re-issued and the inbox generation's
  pending advance burnt, because anyone who knows the npub can flood wraps
  past the bus at will, and the 30 s cap would sell them a lookback
  re-download every half minute.

What stays open is tracked as `T-INBOX-READ-GATE` in
`docs/MDK_UPSTREAM_TRACKER.md`.

### The identity's NIP-42 connections

Owner-directed (2026-11-16, White Noise parity; narrowed 2026-12-19): the
identity key answers a relay's NIP-42 challenge for the account's own inbox
reads and for nothing else. Three pieces carry it, and nothing else may sign
in.

- **The signer** (`relay/nip42.rs`, `Nip42Signer`) is built once, in
  `CircleManager::new`, from the keys the session already holds (Rules 7 and
  9): the public key and the 32 secret bytes in one `Zeroizing` buffer,
  `ZeroizeOnDrop`, which the per-call connections' signers share and never
  copy, and a `Debug` that renders neither. It signs a kind-22242
  event with empty content and exactly the `challenge` and `relay` tags
  `EventBuilder::auth` builds, under the identity key, and refuses every other
  event — another kind, content, a tag more, fewer or reordered, a relay URL
  the parser would respell, another author — and every NIP-04/NIP-44 call,
  with one fixed text that names nothing. It rebuilds the event it signs, so a
  caller-supplied id is never what is signed. A relay client holding it can be
  made to sign nothing but that answer, whatever reaches the client.
- **The constructor** (`relay/verified.rs`, `identity_client`) is the only one
  that gives a client an authenticator, and it installs the same
  `VerifiedEvents` policy and no gossip store (check 11).
- **The per-call connections** (`relay/identity.rs`, `with_identity_relay`)
  hold one relay each, registered with the publish pool's options (no
  reconnect, no ping) for reading only, so an event cannot be sent on one
  (`an_identity_connection_is_registered_read_only_and_refuses_an_event`).
  Each answers one challenge: it holds `Nip42Signer::answering_once`, a signer
  over the same key buffer that signs its first answer and refuses every later
  one, so the bound holds whatever the scheduler does and an own inbox read is
  asked at most twice
  (`a_once_answering_signer_signs_one_answer_over_the_same_key`,
  `nip42_identity_e2e::an_identity_connection_answers_one_challenge`,
  `own_inbox_read_e2e::a_relay_that_refuses_after_authentication_is_refused`).
  The call awaits the client's shutdown before it returns; one dropped
  mid-await closes its connection when the client's last handle is dropped
  (`nip42_identity_e2e::a_read_dropped_mid_wait_still_closes_its_identity_socket`).

What a relay learns from an answer: the identity key's signature over its
challenge ties that connection — its address and timing — to the identity.
Check 12 of `check_engine_client_options.sh` keeps the reach narrow: the
constructor and the per-call helpers are named only in the files listed for
them, a kind-22242 event is made only by the signer (and tests), the signer is
built only in `CircleManager`, the per-call relay keeps its options, and the
profile module and the discovery plane never touch any of it. Nothing in these
three logs (Rule 15); `nip42_identity_e2e` captures the logs of an
authenticated read and asserts the challenge, the relay URL and the identity
key are absent.

### The live plane's inbox socket

The live session holds two pools (`relay/live_sync/session.rs`): the engine
pool, which carries every circle's `#h` REQ and never authenticates (R9,
`live_sync_privacy_config_e2e`), and the inbox socket's, built by
`identity_client`, which holds only the account's inbox relays and carries
only the kind-1059 `#p` REQ. It answers a relay's challenge as soon as it
arrives, as White Noise does; no `#h` REQ is ever issued on it, and no `AUTH`
is ever sent on an engine socket (`live_sync_inbox_socket_e2e`).

- **One re-issue per authentication.** strfry wraps every `CLOSED` reason in
  `ERROR: `, so the pool deletes a refused REQ and never resends it; an
  unwrapped `auth-required:` it keeps and resends itself once authenticated.
  Each inbox relay's own notifications — the only channel a NIP-42 verdict
  reaches — are watched from before its dial; when the connection
  authenticates after that relay refused the inbox REQ on it, the REQ is asked
  again at once if the pool deleted it, and Haven's gated repair is called off
  if the pool kept it, so exactly one REQ goes out. A failure after
  `Authenticated` on the same connection (strfry's `already authenticated` to a
  second challenge's answer) changes nothing.
- **Inbox floors (Rule 12).** Before each inbox REQ, every relay it goes to is
  recorded as owing the inbox its history from the `since` it is asked
  (`relay_floors`, under the key `inbox_1059`), and the record goes only when
  that relay ends a REQ asked from there or earlier with an `EOSE`. A relay
  that refuses the REQ until this device authenticates, is not connected, or
  never answers keeps owing across a restart, and every later inbox REQ to it
  asks from its floor; the inbox cursor another relay's `EOSE` advances erases
  no relay's floor. An invitation stored five days ago only on a gating relay
  is still read after a six-day absence. A floor the store will not take holds
  the inbox cursor instead: while a relay asked owes the inbox what nothing
  recorded, no inbox `EOSE` advances it, until a later write for that relay
  lands, its own `EOSE` answers, or every inbox REQ is issued anew
  (`live_sync_inbox_socket_e2e::an_inbox_floor_the_store_will_not_take_holds_the_cursor`).
- **The radio.** Every step that closes, counts or watches the engine pool —
  the pause's disconnect loop, the stop, the radio-off watch, the burst's
  re-dial, the session's re-dial of a relay whose connection ended, the health
  probe, the reconnect re-issue — covers the inbox socket's pool too, each pool
  with its own `Monitor`; neither pool retries a relay itself (see "iOS
  background sharing: presence only at publish instants (P4)"). A re-dialled
  inbox relay's auth watch is spawned on its fresh object before the dial, so
  it answers its relay's challenge again. Between background bursts neither
  pool holds a subscription or a connected relay. A change of the device's
  default network, reported while the app is in front, re-dials both pools
  (`LiveSyncCore::reconnect_after_network_change`: the pause, then the
  foreground open, under one lifecycle acquisition), so the inbox socket
  answers its relays' challenges again on the new connection; a relay that
  refuses that open's dial is dialled again one re-dial wait after that
  refusal, not at once
  (`a_relay_refusing_a_network_change_open_is_redialled_a_wait_after_it`). The platform signal carries no detail of the network, and no native
  code logs it. It never runs in the background: nothing listens for the
  change while the app is away (owner-directed 2026-11-20).
- **What is disclosed.** The inbox relays learn the identity key from the
  answer to their challenge: that the account is online, for as long as the
  session holds the socket, and that this connection reads its gift wraps —
  what the `#p` filter already named. The separation from the circles is
  cryptographic, not network-level: the authenticated inbox socket and the
  anonymous `#h` sockets leave from the same device address at the same times,
  so a relay — or an observer — that sees both can link the identity to the
  circles that relay carries, as it could link the `#p` REQ before. Haven
  creates no circle on a relay of the account's own lists; a circle another
  client created, or a relay list the user chose, can share one.

### A relay that asks for authentication to take a write

Some relays answer an event with `OK false auth-required:`. Haven publishes
nothing on a connection that answered a NIP-42 challenge (owner-directed
2026-12-19): such a connection would hand the relay the identity behind a
group event signed by a one-time key, or behind an invitation. No event is
therefore ever sent again as the identity. What the answer does:

- **A commit** every relay refuses this way is undone at once. If it was a
  removal the user asked for, the circle's sends are held and the user is
  offered it again.
- **A commit the engine makes by itself** — the eviction of a member who left,
  a joiner's self-update — is undone with no frame written while every relay
  of the circle refuses for authentication. Such a relay is tried again 30
  seconds after its refusal, then at a wait that doubles to an hour; an
  acceptance or any other refusal ends it. The waits are in memory.
- **A Welcome** is not acknowledged by such a relay. It is offered to the
  invitee's others, and is offered to that relay again, anonymously, on MDK's
  schedule: the same wrap, 30 seconds after the refusal, doubling to an hour,
  and never once 95 hours have passed since the wrap's `created_at`.
- **A location** is lost at that relay, as at any that refuses it.

A circle whose every relay refuses this way carries the recovery cause
`RelaysRequireAuth`. On these paths a relay learns what it learns from any
anonymous client: an address, a time, and an event signed by a key used once.
The answer is read into a class and logged nowhere.

Proof: `a_welcome_refused_for_authentication_is_offered_again_only_as_the_same_anonymous_wrap`,
`a_welcome_refused_for_authentication_is_offered_until_95_hours_after_its_stamp`
(`no_identity_resend_e2e.rs`);
`an_auth_required_answer_is_a_final_refusal_and_walls_the_relay`,
`a_removal_a_relay_refuses_for_authentication_is_refused_for_good`,
`an_auth_required_answer_walls_the_relay_until_an_acceptance_or_another_refusal`,
`an_engine_commit_to_a_walled_route_is_undone_with_no_frame_in_every_mode_until_the_wall_is_due`,
`the_wall_is_retested_at_most_once_per_wait` and
`a_users_change_to_a_walled_route_is_sent` (`relay/runtime_transport.rs`);
`a_queued_removal_every_relay_refuses_for_authentication_is_ended_held_and_told`
(`nostr/mls/changes.rs`); `a_verified_client_sent_a_challenge_writes_no_auth_frame`
(`relay/verified.rs`).

### What a relay's refusal has to prove before the fanout may act on it

A commit may be undone only when no relay can be holding it. Haven's transport
(`haven-core/src/relay/runtime_transport.rs`) makes one attempt per relay per
call and answers for each relay separately, and one rule governs the answer:
**an attempt that may have written a frame is never reported as one that sent
nothing.**

| What happened at the relay | What the runtime is told |
|---|---|
| `OK true`, or `OK false duplicate:` | accepted |
| `OK false` with a reason that will not change | refused — but for a removal the user asked for only `auth-required:` is; any other refusal of one is reported as possibly exposed |
| `OK false rate-limited:` | not now, try again |
| no `OK`, a connection lost after the write, or an `OK false` whose reason is none Haven knows | possibly exposed |
| not dialled: not a relay Haven may ask, bytes that do not verify, expired, or declined: by this hold, or, for a commit the engine made and never sent, because the relay demands authentication or the circle waits after a refusal | never exposed |
| not reached, asked too early, or the hold ended before the write | not sent, try again |

The runtime undoes a commit when every relay's answer is "refused" or "never
exposed"; one "possibly exposed" keeps it pending, and the same bytes are sent
again, with no limit in time. There is one more case. Ten minutes after the
first attempt, a commit no relay acknowledged and none can hold is undone at
the next final refusal by any one relay; relays that were never reached are
then given up. A device that is offline gives up nothing, since no relay
refuses it.

Only one sender may send a recorded event, because an answer names an event
and not an attempt: the publish paths outside the runtime refuse any event
that has a record. And no attempt may leave late: a relay whose connection
ended is dialled afresh before anything is written, so a frame of an earlier
attempt is never flushed into a later one's connection. A relay's words never
leave the transport; they are read into the classes above and dropped (Rule
15).

The proof concerns honest relays. One that answers a refusal and stores the
event anyway is the residual that tracker row T-ROLLBACK-RESURRECT records.

Proof, in `relay/runtime_transport.rs`:
`every_ok_is_classified_as_the_table_says`,
`only_an_attempt_that_wrote_nothing_is_reported_as_having_sent_nothing`,
`a_written_frame_the_relay_never_answers_is_possibly_exposed`,
`a_connection_closed_after_the_write_is_possibly_exposed`,
`a_connection_closed_while_the_frame_is_being_written_is_possibly_exposed`,
`a_lost_ok_then_a_duplicate_on_the_retry_is_an_acknowledgement`,
`a_refused_removal_is_never_reported_as_a_refusal_that_ends_it`,
`a_relay_whose_connection_ended_is_dialled_afresh_before_anything_is_written`,
`a_timed_out_send_writes_no_event_once_its_relay_reads_again`,
`every_reason_handed_to_mdk_is_one_of_the_fixed_strings`; one sender,
`an_event_with_a_fanout_row_is_refused_to_every_other_sender_while_the_row_stands`
(`nostr/mls/host.rs`). The ten-minute case is
MDK's: `a_refusal_since_the_bound_shows_the_device_online`,
`an_offline_device_never_gives_up_an_unsent_commit`
(`marmot-session/tests/session/runtime/abandon.rs`).

### Circle changes and locations: recorded by the runtime, resolved on proof

**1. Who does what.** MDK's runtime (`AccountDeviceRuntime`) records every
commit, proposal, Welcome and location in the store before its transport is
called. It confirms a commit on the first relay acknowledgement and on nothing
less, asks a confirm that failed on a busy store again (four attempts in all),
and undoes a commit only as the section above says. A confirm that failed is
never an undo: the record decides, and a later hold confirms it. Haven supplies
the transport, decides what a hold may send, and tells the user. No Dart code
and no Haven Rust confirms or undoes a commit, with one exception: the
self-update that abandons a removal set aside unmade, which was never sent, is
rolled back by Haven. Every answer that crosses to the app is a typed outcome,
one variant for each case the app routes on; a change awaiting its relays, or
queued, is never shown as an error, and one is shown as made only when it is
confirmed. A hand-over or a step-down the circle already has is answered as
made with nothing staged.

Proof: `a_change_is_confirmed_only_on_an_acknowledgement`,
`a_change_every_relay_refused_is_rolled_back_and_holds_nothing`
(`relay/fanout.rs`);
`a_commit_is_staged_outside_the_drive_guard_only_by_the_abandon`
(`nostr/mls/host.rs`); `a_failed_confirm_is_never_a_rollback_and_the_next_drive_confirms_it`
(`fanout_driver_e2e.rs`), `only_a_busy_store_is_asked_to_confirm_again`
(`fanout_end_e2e.rs`), `a_hand_over_planned_before_another_landed_is_not_made_again`
(`poll_send_drive_e2e.rs`).

**2. Holds.** One `SessionHost` owns the session and lends it as `Reading`,
`Receive` or `Drive`; a call that can send exists on `Drive` alone, and a hold
makes the calls of one plane while every other waits. A drive is full or
finishing (`DriveMode`). In a finishing hold a location is sent; a commit a
relay was sent before, or a proposal one was sent while its circle is still at
the epoch it was made for, is sent again, byte for byte, unless the token its
call was given has ended; a commit the engine made and never sent is undone
before any relay is asked; a change the user asked for waits, unsent, for a
full hold; a commit whose record cannot be read is held; and a proposal or a
Welcome never sent waits for a full hold. A background hold that asks for more
is held to its gate: only where its caller was permitted, no end of background
sends has come since, and its window has room for a first send (15 seconds).
Once an end has come since its token was read, a call begins no send at all, a
re-send included; a hold that is running may finish the one attempt under way
and still writes a commit it had already let go. The one other full hold
outside the foreground is a press of Leave, which the user made in front of the
app.

What the finishing mode costs is a hold of its own. A commit recorded in the
foreground that a relay may already have stays pending while the app is away
until a relay answers its resend, and its circle is meanwhile silent and deaf
(paragraph 3). A departure that comes due stays due, and the circle's sends are
answered `SendHeld::DepartureDue`, so nothing is sealed at an epoch the member
who left still reads. A change of the circle's relays this device applies in a
finishing hold holds its sends (`AwaitsForeground`) until a full drive has run,
because until then the device may not be listening where the circle now is.

Proof: `the_runtimes_sending_calls_are_spelled_only_on_the_drive_guard`
(`nostr/mls/host.rs`);
`a_commit_never_sent_is_undone_with_no_frame_in_a_receive_only_hold`,
`a_users_change_never_sent_is_held_not_undone_in_a_hold_that_may_not_send`,
`a_commit_sent_before_is_sent_again_in_a_receive_only_hold`,
`a_commit_whose_record_cannot_be_read_is_neither_undone_nor_sent`,
`a_welcome_or_a_proposal_never_sent_waits_for_a_full_hold`,
`a_location_passes_in_a_receive_only_hold`,
`a_background_hold_sends_only_while_permitted_unended_and_with_room`,
`a_cut_hold_holds_every_resend_but_a_commit_a_full_answer_admitted`
(`relay/runtime_transport.rs`);
`a_background_call_since_ended_sends_nothing_and_one_not_permitted_nothing_new`,
`a_leave_is_carried_on_in_the_background_only_while_permitted`,
`a_relay_list_pass_away_from_the_foreground_publishes_only_while_permitted`
(`haven/rust_builder/src/api.rs`);
`a_relay_change_applied_away_holds_its_circle_until_a_full_drive`,
`a_departure_that_cannot_be_read_holds_the_seal` (`relay/fanout.rs`).

**3. While a commit is pending** the circle's location sends are held and named
(`SendHeld::AwaitingRelays`, or `Acknowledged` when only the confirm is owed),
and what arrives for the circle is kept unread; either resolution releases
both. A commit no relay ever acknowledges therefore freezes that circle's peer
locations and grows the buffer described under "Convergence-buffer flooding".

Proof: `a_location_behind_a_pending_commit_is_refused_and_never_queued`
(`nostr/mls/changes.rs`),
`what_waited_behind_an_own_commit_is_read_with_no_restart`,
`no_location_is_sealed_while_a_commit_that_waited_is_unread`
(`relay/fanout.rs`),
`traffic_buffered_behind_a_pending_commit_is_delivered_by_either_resolution`
(`fanout_driver_e2e.rs`).

**4. How often a relay is asked.** One wait per relay, across every record: 5
seconds after each of the first three calls that could not reach it, then 30
seconds doubling; 30 seconds doubling after no answer or a refusal; a minute
doubling, plus up to a quarter fixed by the event's id, after `rate-limited:`;
an hour at most. An acknowledgement ends it, and a new event's first send waits
for nothing. The waits are in memory, so a restart asks once more at once. When
every relay of the pool was lost and the network is back, every relay a stored
event is still owed to and may still take is made due at once — in the
foreground or a burst only, at most once a minute. A live session in the
foreground or a burst, and in no other state, wakes itself when a relay is next
due for a change or an invitation, never sooner than five seconds, however old
the change is; each such call shows that relay the device's address. A
confirmed commit's copies also keep MDK's own wait for each relay.

Proof: `a_failing_relay_is_called_ten_times_in_its_first_hour_and_once_an_hour_after`,
`a_refused_event_is_not_offered_again_before_its_relays_wait_has_passed`,
`a_new_event_is_tried_once_outside_a_relays_wait_and_an_acknowledgement_ends_it`
(`relay/runtime_transport.rs`);
`a_network_return_makes_every_relay_a_pending_commit_owes_due_at_once`,
`a_network_return_outside_the_foreground_and_a_burst_wakes_nothing`
(`relay/live_sync/processor.rs`);
`a_change_and_an_invitations_copy_owed_together_each_wake_the_session`
(`relay/live_sync/refused_changes.rs`).

**5. What the engine makes again.** A commit of the engine's own that every
relay refused is made again after one minute, doubling to an hour, per circle
and never per relay; an acknowledged commit ends the wait, and a press by the
user is honoured at once. In memory, per process. Any other commit the engine
makes for the circle by itself inside the wait is undone with no frame written.
The circle's locations stay held while a removal is owed, whatever the wait
says.

Proof: `a_refused_removal_is_paced_while_nothing_arrives`,
`a_refused_removal_is_paced_while_unread_events_arrive_often`,
`no_location_is_sealed_in_the_hour_a_leavers_removal_is_refused`,
`an_acknowledged_change_begins_the_wait_after_a_refusal_anew`,
`a_repair_the_user_asks_for_does_not_wait_for_an_earlier_refusal`
(`relay/live_sync/refused_changes.rs`).

**6. Targets.** A change goes to the circle's relays as they stood when it was
made, those a relay change leaves included; what follows a confirmed relay
change goes to the new ones. A relay Haven does not dial is left out and the
rest are kept. After the first acknowledgement the runtime goes on offering the
commit to the others for 24 hours.

Proof: `a_confirmed_relay_change_sends_what_follows_to_the_new_relays`,
`a_relay_haven_does_not_dial_is_left_out_of_the_route_and_the_rest_kept`
(`relay/fanout.rs`); MDK's
`secondary_relays_expire_after_24h_on_confirmed_commit_and_accepted_app_message_while_pending_commit_never_expires`
and `frozen_fanout_survives_crash_and_ignores_changed_routing_on_resume`
(`frozen_fanout.rs`).

**7. Locations.** The seal and its record are one step in one hold: the
circle's input is read first, the hold's reasons not to share are asked again
with nothing awaited after them, the relays the circle now has are recorded in
the contamination ledger, and the location is sealed at the epoch that was
read. Its one send follows: one attempt per relay, five seconds for each answer
and never begun when it could outlast the event's `expiration`; one second
after the first acknowledgement the others are not waited for. The record is
deleted in the same hold, whatever was answered. One a kill left behind is
deleted at the next open and never sent: the core cannot tell whether its user
still shares, and the next tick seals a fresher fix. A location whose record
cannot be written is not sent. Turning sharing off stops a location that is
waiting to be sealed or sent, and so does leaving the app with background
sharing off (paragraph 18). A commit applied while the bytes travel does not
recall them. A sealed location crosses to the app as an opaque handle: its
event, its circle's id and its relays stay in Rust, and the one accessor a test
reads the event through exists in debug builds alone.

Proof: `a_location_is_not_sent_when_a_send_could_outlive_its_own_expiration`,
`once_one_relay_took_a_location_the_others_are_not_waited_for`
(`relay/runtime_transport.rs`);
`a_location_is_never_kept_past_the_call_that_sealed_it`,
`the_open_deletes_every_location_left_unsent` (`nostr/mls/changes.rs`);
`a_stop_while_a_location_waits_for_the_session_seals_nothing`,
`a_relay_change_the_ledger_cannot_take_moves_no_row_and_seals_nothing`
(`circle/manager.rs`);
`a_sealed_locations_test_accessor_is_debug_only_and_unused_by_the_app`
(`haven/rust_builder/src/api.rs`);
`a_location_sealed_before_a_removal_is_never_sent_after_it`,
`a_location_whose_record_cannot_be_written_is_never_handed_out`
(`location_fanout_e2e.rs`).

**8. Welcomes.** A Welcome is recorded before the invite's commit is sent, or
in the create that founds the circle, and leaves only once that commit is
applied. It goes to the invitee's kind-10050 relays that pass the foreign-relay
filter and to nothing else; an invitee who lists none is not invited. It is
sent as the same stored bytes, no sooner than the relay's wait allows, whatever
that relay refused it for. Haven mines no proof of work: a relay that demands
it, like one that demands authentication, is offered the same wrap again,
anonymously, on MDK's schedule (30 seconds after the refusal, doubling to an
hour), and only in a hold that may send. An invitee whose every inbox relay
keeps refusing is not reached: the invitation is shown as not sent yet, and
told of once when it ends. An invite counts as delivered at the first
acknowledgement; the invitee's other inbox relays are still offered it for a
day after it was recorded. A relay that acknowledged it is not sent it again. It is never sent
once 95 hours have passed since the wrap's `created_at`, an hour inside the
window a Haven invitee's inbox is read over; NIP-59 dates a wrap up to two days
back, so a wrap's real life is between about 47 and 95 hours. MDK ends the
Welcome itself after seven days, or at its KeyPackage's end if sooner. It is not
sent once the invitee is off the roster, and a Welcome of a circle no row names is
withdrawn and never sent. An invitation no relay ever took is told of, once,
when it ends. No Welcome is refused for its size here; a relay may refuse one.

Haven looks for a fresh KeyPackage of an invitee whose invitation was lost to
another branch, or whose package turned out spent, on MDK's schedule and from
the foreground alone, and makes that invite anew from it.

Proof: `a_welcome_is_not_sent_once_95_hours_have_passed_since_its_wrap_was_made`,
`a_welcome_larger_than_64_kib_is_sent_and_a_too_large_answer_is_classed_by_size`
(`relay/runtime_transport.rs`);
`a_create_killed_after_its_row_sends_its_welcomes_at_the_next_drive`,
`a_circle_no_row_names_sends_no_welcome`,
`a_welcome_is_wanted_only_while_its_circle_lists_its_invitee`,
`a_reinvite_is_looked_for_on_mdks_schedule_and_made_from_fresh_key_packages`
(`relay/fanout.rs`);
`welcome_delivery_goes_to_the_invitees_inbox_relays_alone`,
`welcome_delivery_drops_an_inbox_relay_haven_may_not_dial`,
`an_invitation_no_relay_took_is_told_once_when_it_is_no_longer_sent`,
`an_invitation_reaches_the_inbox_relay_that_missed_it_after_a_restart`
(`circle/manager.rs`). That none is mined:
`only_a_welcomes_demand_for_proof_of_work_is_kept_from_the_runtime`
(`relay/runtime_transport.rs`);
`a_welcome_a_relay_wants_proof_of_work_for_is_offered_unchanged_once_a_pass`,
`a_welcome_one_relay_took_reaches_no_other_as_a_second_wrap`,
`a_stop_during_a_demand_for_proof_of_work_finds_nothing_being_mined`
(`relay/fanout.rs`).

**9. Size.** A commit above 128 KiB that was never sent to a relay is undone
before any relay is dialled, and the user is told the circle cannot take the
change; one that was sent is sent again, and one whose record cannot be read is
held.

Proof: `a_commit_above_the_floor_never_sent_is_undone_with_no_frame_in_any_mode`,
`a_commit_above_the_floor_already_sent_is_sent_again_and_one_unread_is_held`
(`relay/runtime_transport.rs`),
`an_invite_refused_as_too_large_is_undone_and_told_as_full`
(`relay/fanout.rs`).

**10. Leaves.** A press of Leave is written to a row of its own before anything
is waited for, and the intent before MDK is asked. From the press no location
of the circle is sealed, by any plane; a store that cannot say whether a leave
stands is read as "it does". A sole admin hands the circle over first, and an
admin steps down; the leave is then a proposal, answered as proposed only once
a relay took it, and proposed again at each later epoch. The record of one made
for an epoch the circle has left is deleted before the circle's next advance, so
it is not sent again (`retire_stale_proposals`); that recalls nothing a relay
took, the stored proposal stays on the device, and the leave itself goes on. The
record waits while a commit of this device's is pending, when a relay can still
be sent it, and for the next advance where the store refused the read or the
delete. A second press of Leave made while the proposal for the circle's epoch
is recorded and no relay can hold that one counts the day from that press,
whatever a relay took of a proposal for an earlier epoch. The leave ends on this
device
when the copy here is marked removed, at once when this device is alone in the
circle or the circle is over, and otherwise once a day has passed since the
press (or when a clock set back leaves the press more than a day ahead of it):
at the first hold past that bound that may send, once the leave's request was
proposed, a commit it waits behind is pending, or a commit made in that hold was
undone because no relay will take it. Each relay still owed a send is asked
first, and no answer is waited for. A leave asked while another admin was left,
and whose device has since become the circle's last admin, has no step to send
and ends at the bound. The day alone never ends it: where MDK has made no step,
as while the circle settles, the leave stands for the next hold. Of an accept
and a leave of one circle the later choice wins. A first request made in a hold
that may not send, other than the press itself, is answered "foreground only".

Three limits. While the engine can stage no step at any hold, as when its store
refuses the write, the leave stays pending past its bound, with nothing of the
circle shared, and ends at the first hold that makes the step. Undecryptable
events served under the circle's public routing id can use up a hold's time
before the step is made, and the leave then waits for a later hold, with nothing
shared meanwhile; the engine keeps at most 8192 of them for a circle
(`MAX_PEEL_DEFERRED_ROWS_PER_GROUP`) and tries each once for each set of keys
the circle's members bring about. A commit made ahead of the leave that no relay
will take counts as the leave's try, so the leave can end without its own
hand-over or step-down having been offered.

Residual (accepted): a leave's proposal made for an epoch the circle has left can
still be committed by a member still at that epoch who holds it. That commit can
be selected while it is inside the rewind window, and a member still at that
epoch who reads only a relay that never took the proposal cannot follow it. It
takes the whole chain: a proposal one relay took, whether or not it said so, and
another never did, members reading different relays, one still at the earlier
epoch committing it, and that commit being selected. Sending the proposal again
is not a dependable remedy, and the leave is proposed for the later epoch in any
case.

Its end forgets the circle's MLS group (`forget_group_local`): state, epoch
secrets, records and keys. Three things keep a group unforgotten, asked about
again at every foreground drive and every open from a durable list: a disbanded
circle, whose tombstone the forget would delete; a group the engine cannot
read; and an invitation from a member of its last roster held unanswered.
Invitations held before a restart count until as many are held again, or a
replaced key package ends the wait for them. The wait has no other limit: it
lasts for as long as the user leaves the invitation unanswered. Until the forget
the old epochs' keys stay on the device and nothing of the circle is followed or
received. Nothing is made for it either, and nothing is sent to its relays: no
location, no proposal and no commit, one that was still pending when the leave
ended included. No hold advances it, maintenance authors nothing for it, and the
transport refuses what the engine resumes by itself; a list of left circles that
cannot be read counts every circle as left. The one send left is the copy of an
invitation that one of the invitee's inbox relays took before the leave ended,
which their other inbox relays are still offered for at most 24 hours.
The first receive plane of each session also forgets every group held at its
open that no circle row names and no consented join is owed for — except one
whose Welcome a relay was asked to take, which is given its row.

A user who left can be invited back at once: any Welcome sealed after the
device ended the leave joins. Two do not, and the user is told to ask for a new
invitation, which needs the inviter to remove and invite them again: one sealed
before the leave ended and read only after it, and one whose inviter's clock
reads at or before the second of the forget. A process that dies inside a leave
that would have been refused leaves the circle listed. After every relay proved
that it refused a member's leave, nothing is proposed again until the circle's
epoch moves. The other members keep this device on their roster until one of
them commits the departure they hold, or an admin removes it.

Proof: `a_leave_holds_every_seal_and_ends_only_at_its_bound`,
`a_leave_no_relay_has_taken_is_pending_until_one_does`,
`admins_are_handed_over_and_the_last_is_never_demoted` (`relay/fanout.rs`);
`a_leave_past_its_bound_ends_only_after_a_last_try_at_every_relay`,
`a_leave_past_its_bound_waits_for_a_circle_still_settling`,
`an_admins_leave_past_its_bound_waits_for_a_step_down_not_made`,
`an_admins_leave_past_its_bound_waits_for_no_acknowledgement`,
`a_queued_hand_over_no_relay_takes_ends_the_leave_past_its_bound`,
`nothing_is_made_or_sent_for_a_left_circle_kept_for_a_held_invitation`,
`a_commit_under_way_when_a_leave_ends_is_offered_to_no_relay_again`,
`a_leave_past_its_bound_behind_a_queued_change_asks_and_ends`,
`the_last_admins_blocked_leave_ends_at_its_bound`,
`a_press_that_never_had_the_session_is_carried_on_by_the_next_process`,
`a_leave_that_cannot_be_read_holds_the_seal`,
`an_accept_after_a_press_that_never_had_the_session_ends_the_leave`,
`a_left_group_kept_for_a_held_invitation_is_forgotten_at_the_next_foreground_drive`,
`a_pass_that_replaced_the_key_package_ends_the_wait_for_held_invitations`,
`a_rowless_group_whose_welcomes_were_attempted_is_kept_and_given_a_row`
(`circle/manager.rs`);
`the_forget_leaves_no_key_of_the_group_behind`,
`leaving_a_disbanded_circle_keeps_its_tombstone`,
`an_orphaned_group_is_forgotten_at_the_next_open` (`left_circle_e2e.rs`);
`a_leave_proposed_for_an_epoch_its_circle_has_left_is_not_sent_again`,
`a_leave_proposed_again_replaces_the_record_of_the_earlier_one`,
`a_leave_one_relay_took_is_not_sent_to_the_other_once_its_circle_has_moved_on`,
`a_leave_proposed_again_for_a_later_epoch_ends_when_a_member_commits_it`,
`a_leave_whose_earlier_record_went_still_ends_a_day_after_the_press`
(`catchup_sweep_e2e.rs`);
`only_a_proposal_of_an_epoch_its_circle_has_left_loses_its_record`,
`a_pending_commit_keeps_every_record_of_its_circle`,
`a_confirmed_commits_record_stands_for_the_relay_still_owed_it`,
`a_record_that_could_not_be_retired_is_kept_and_said_without_naming_it`
(`nostr/mls/host.rs`);
`a_leave_made_from_the_queue_is_proposed_once_for_a_later_epoch`
(`relay/fanout.rs`).
Tracker: T-REJOIN-LEAVE, T-FORGET-TOMBSTONE, T-LEAVE-FANOUT, T-STALE-LEAVE.

**11. A removal set aside unmade** — undone, refused, withdrawn by branch
selection, or dropped from the queue — holds the circle's sends
(`SendHeld::RemovalUnmade`) by any call while a member it named is still
listed, because that member can still read. Haven does not make it again by
itself: the members it named are kept in the encrypted store, never in a log,
and the card in Circle details offers an admin "Remove again", or "Keep them"
once confirmed. The hold ends when nobody it named is listed, or at that
acknowledgement, and the names are deleted with it. Any applied commit that
adds a member it names is the circle's own choice, and that member is not asked
for again. A withdrawn change of any other kind is made again by MDK; one MDK
gives up on is told. A removal this device asks for again by itself and cannot
record is held and told in the same way, and one whose end the store cannot say
stays kept and holds the circle. While a hold cannot be written it is owed in
memory and holds the circle all the same. Where this device cannot read whom an
unmade removal named, the circle is held until it can: in memory while the
session lasts, and after a restart because the removal is also recorded as not
made and stays kept until its hold is written or nobody it names is listed. A
removal branch selection dropped, or one refused from the queue, whose hold
cannot be written stays kept the same way, and the next location asked for the
circle writes the hold, or ends it when nobody it names is listed. A removal
that was made carries no such record, so nobody invited again after it is held
for.

Residuals. An owed hold is lost if the session ends before it is written and
nothing stored says it is owed. Something does when the removal's own call had
not been settled yet, when the removal is still kept and recorded as not made,
when MDK still queues it, or when MDK kept its record of the change. Nothing
may when branch selection withdrew a commit that had taken out a member held
for before, or when recording the removal as not made failed too. While a hold
is owed, and after a restart that finds only the kept removal, the sharing card
shows that the circle is paused for a removal not made, but the note with its
answers appears only once a later call has written the hold. The hold for a
removal whose names could not be read does not outlive the session if recording
it as not made, a write to the same store, failed too: the member then keeps
receiving locations until they are removed, though the note that the removal,
or a change, was not made stands if it could be written. It can also end early
if, while the names stay unreadable, a queued removal is both confirmed and
dropped, or a dropped one is re-adopted and dropped again. If a dropped removal
is re-adopted while neither its names can be read nor that record be taken
away, a member invited again afterwards is held for until the user answers. No
relay or peer can cause the failed read or write.

Proof: `a_removal_refused_again_keeps_its_circle_held`,
`removing_again_ends_the_hold_once_whom_it_named_is_gone`,
`a_removal_not_made_is_told_after_a_pending_commit_and_before_unread_input`
(`relay/fanout.rs`);
`a_withdrawn_removal_mdk_queued_again_is_taken_back_held_and_told`,
`no_location_is_sealed_while_a_removal_set_aside_names_a_listed_member`,
`a_removal_not_made_holds_while_whom_it_named_cannot_be_read`,
`a_dropped_removal_not_made_holds_after_a_restart`,
`a_refused_removal_not_made_holds_after_a_restart`,
`a_hold_not_written_before_a_restart_is_written_by_the_first_send_after_it`,
`a_removal_not_made_is_released_after_a_restart_with_its_member_gone`,
`a_made_removal_holds_nobody_invited_again_after_a_restart`
(`nostr/mls/changes.rs`);
`a_withdrawal_brings_back_every_target_and_spends_the_asks_of_those_it_cannot_key`,
`a_target_any_applied_commit_adds_is_never_asked_for_again`
(`nostr/mls/receive.rs`); MDK's
`superseded_removal_reissues_only_members_left_by_the_winner`
(`distributed_convergence.rs`).

**12. Disbanded, replaced and removed circles.** A circle an admin disbanded is
read as disbanded from MDK's tombstone every time, one MDK replaced by a
successor is read as ended the same way, and Haven keeps no state of its own
for either; a relay can forge neither, since only an authenticated settle
writes them. Nothing is sealed for such a circle, no receive plane or sweep
reads it, no relay is asked for it, and what Haven keeps owed for it is
cleared. Its former members age out of the member directory as after a leave.
Leaving it ends the circle's row and keeps the tombstone. When this device is
removed from a circle, or the circle is disbanded or replaced, the positions of
its other members stored on this device are deleted when that is read; a delete
that fails is owed and made again before the next batch is stored and at the
next open, and nothing of that circle is shown meanwhile.

Proof: `a_replaced_circle_reads_so_and_no_relay_is_asked_for_it`,
`a_disbanded_circle_is_let_go_of_and_its_tombstone_kept`,
`being_removed_from_a_circle_deletes_its_members_positions_at_once_and_for_good`,
`a_removals_delete_that_fails_is_owed_and_nothing_is_shown_until_it_is_made`,
`a_circle_that_ends_for_everyone_deletes_its_members_positions_at_once`,
`an_ended_circles_owed_notes_are_cleared_with_its_batch_and_at_an_open`
(`circle/manager.rs`). Tracker: T-REINIT-STATE, T-ENDED-CIRCLE-PURGE.

**13. Across a restart.** One record describes one commit, and the runtime
opens on nothing else: before it does, a record that no longer describes its
circle's pending commit is retired and never sent or applied again, and a
rolled-back one is told. A commit cleared at the open never left the device and
is a mandatory resync. A commit whose process died between its stage and its
record is told at the open; a removal killed there holds its circle until it is
asked for again. A change still queued survives the restart and is made by the
first hold that may send. A finished circle's records go with its state, and a
rejoin over a removed copy ends what that copy owed. While a pass of the open
is unfinished every hold is refused, and the next one finishes it.

Proof: `the_sweep_removes_what_describes_no_staged_commit_and_tells_a_rollback`,
`a_reopen_tells_the_commit_the_runtime_it_had_cleared_at_its_open`,
`a_marker_that_cannot_be_read_or_written_holds_the_session`
(`nostr/mls/open.rs`);
`a_removal_killed_before_its_record_holds_its_circle_until_it_is_asked_again`,
`a_change_killed_before_its_record_is_told_undone_at_the_next_open`,
`a_queued_change_survives_a_restart_and_is_made_by_the_first_hold_that_may_send`
(`nostr/mls/host.rs`); `a_join_over_a_removed_copy_ends_what_that_copy_owed`
(`nostr/mls/receive.rs`); `a_commit_cleared_at_open_is_retired_and_never_merged`
(`fanout_restart_e2e.rs`). Tracker: T-KILL-WINDOW, T-STALE-FANOUT.

**14. Teardown.** The session sends through the publish client of its own
manager, a pool apart from the one the app publishes through. It is closed only
between attempts, within 15 seconds, and a close a pause or a stop asked for
stands until the next open: a send that ends after a pause leaves no socket. A
pause cuts no send. A stop ends every attempt at once: one still dialling was
not sent, one written is possibly exposed. When the network changes with sends
under way, the last attempt out closes the pool. The end of background sends
stops a hold at its next call.

Proof: `the_last_attempt_out_makes_a_close_asked_for_once`,
`a_close_asked_for_until_the_next_open_is_made_behind_every_attempt`
(`relay/send_pool.rs`);
`a_pause_keeps_a_commits_answer_and_a_stop_gives_it_up_and_neither_waits`,
`a_send_after_a_pause_leaves_no_socket`,
`a_network_change_leaves_no_socket_of_the_old_network_after_the_send_under_way`
(`circle/manager.rs`);
`a_stop_ends_a_send_where_it_stands_and_its_hold_begins_no_other`
(`relay/runtime_transport.rs`). Tracker: T-SEND-POOL-CLOSE.

**15. Input kept unread.** What reaches a circle while a commit of this
device's is pending is parked unopened, whoever sent it. The runtime reads it
again when the commit resolves, and Haven's open hands every event still parked
in a live circle back to MDK's own reader. While MDK reports work due on a
circle nothing is sealed for it, so a location is never sealed for a member
that a parked commit removed; parked input that cannot be opened holds nothing
once it has been read. It is named (`UnreadChange`, `UnreadLocation`) as input
waiting, never as a circle out of step, because nothing in an unopened event is
authenticated. A parked fix that is read late never displaces a newer one of
the same member. The store Haven once kept for such input serves only a store
an earlier version wrote.

An event the engine refused for want of room is not kept: it is owed a refetch
by id. A sweep sends at most two requests of 128 ids per circle; past 1024 ids
the rest are owed as a range of the circle's history, which ends only when a
whole walk of it owes nothing. An id asked for goes to the back of the queue
and waits a minute, doubling to a day; a new epoch of its circle makes all of
it due at once and ends none of it; and it is discharged only by a verdict, or
when every relay asked answers a request for it with no event at all. So nobody
who mints ids can keep a member's commit from being fetched. A pile-up of more
events than a relay's page in one second is stepped past, and what is below it
stays reachable; the events hidden inside that second are not. A circle MDK
halted or this device was removed from is not touched.

Proof: `only_events_parked_raw_in_a_live_circle_are_handed_back`
(`nostr/mls/open.rs`); `what_waited_behind_an_own_commit_is_read_after_a_restart`,
`an_outsiders_events_that_waited_do_not_keep_the_circle_held`
(`relay/fanout.rs`); `last_known_upsert_ignores_a_replayed_old_fix_received_later`
(`circle/storage.rs`); `a_bare_sessions_refused_id_backs_off_and_is_never_forgotten`
(`nostr/mls/receive.rs`);
`an_outsiders_refused_flood_cannot_keep_a_members_commit_from_being_fetched`,
`a_pile_up_dated_in_one_second_cannot_keep_a_commit_below_it_from_being_fetched`
(`refused_backlog_e2e.rs`);
`an_id_a_relay_left_out_beside_others_it_sent_is_asked_for_again_and_not_given_up`
(`resource_refused_e2e.rs`). Tracker: T-PARKED-REPLAY, T-REFUSED-REFETCH,
T-UPGRADE-ONLY.

**16. What the circle is told.** Two typed readings, neither a string.
`circle_recovery` names the worst thing that holds a circle now: disbanded,
replaced, removed, unrecoverable, quarantined, colliding, being left, stalled,
relays asking for authentication, a removal unmade, a departure due, waiting
for the foreground, waiting for relays, acknowledged, staged without a record,
or input unread. The durable notes say what became of a change or an
invitation. A rolled-back record found at an open, and a removal taken back from
the queue, are kept until their note or hold is written. The other notes are
best-effort: a write that fails, or a process that dies just before it, loses
the note and, where the change was a removal branch selection dropped or MDK
refused from the queue, the hold that goes with it. Acknowledging a notice
clears only what that notice showed. The removal and collision holds are not
cleared by reading them.

Proof: `circle_recovery_names_the_worst_cause_first` (`relay/fanout.rs`);
`a_stored_notice_drops_only_what_it_read` (`circle/storage_commit_notes.rs`);
`every_recovery_cause_crosses_the_boundary_as_itself_and_renders_no_payload`
(`haven/rust_builder/src/api.rs`).

**17. A circle's address.** Whichever plane applies a change of the circle's
relays or of its routing id moves the circle's row to it. The row, its
last-known locations, its delivery health and its owed removal move, and the
address it leaves is kept as a prior routing, in one transaction; rows already
under the new id are merged; and the new id's cursor starts at the earlier of
the old one's and the oldest event of the epochs the engine keeps. The live
session follows by itself (`LiveSyncCore::follow_routing`): its standing REQ
moves in the foreground and in a burst, and at the next open when it is paused.
A follow that a kill or a store error prevented is made by the routing
reconcile at every start, catch-up sweep and burst open.

A prior routing is listened at for one day, at the relays it was used with, by
the live session and the sweep; after it, it is an address at which the
circle's events are fetched by id or by history range, at least while an epoch
that used it can be. A circle counts as caught up only once every id it is
listened at has ended its stored events. The cost: a relay that carried both
ids is asked for both and can link them, and a prior relay that is dead can
hold the circle not caught up for up to that day.

A circle whose routing id another circle on this device holds — by a peer's
rotation or by a Welcome — is not followed, and both circles are held
(`RoutingCollision`), since MDK routes the id to one of them and the other
would go on sealing at an epoch a removed member reads. Neither seals by any
call, no change of either is made or accepted but what its leave needs, and a
leave of one sends nothing of the other's. The hold cannot be acknowledged
away: it ends for a circle only when that circle is left. A store that cannot
say whether another circle holds an id holds the circle that moved or joined;
the other is held from the next reconcile that can read the store.

The relays a change, a rotation or an invitation names are recorded in the
contamination ledger before the circle is sealed for or the Welcome is routed
to them; a ledger that cannot be written moves no row and routes nothing.

Proof: `a_rotation_back_to_an_id_with_rows_under_it_merges_them`
(`circle/storage.rs`);
`a_store_that_cannot_say_whether_an_id_is_taken_follows_nothing_and_holds_the_circle`,
`a_peers_move_onto_another_circles_routing_id_holds_both`
(`circle/manager.rs`);
`a_circle_moved_onto_another_circles_routing_id_holds_both_and_one_left_frees_none`,
`a_collided_circles_leave_sends_nothing_of_the_circle_it_collides_with`
(`relay/fanout.rs`);
`a_start_asks_a_circles_prior_relays_from_the_cursor_it_began_with`
(`relay/live_sync/session.rs`);
`the_receiver_of_a_peers_relay_change_listens_where_the_circle_now_lives`,
`a_relay_a_circle_left_is_let_go_when_its_day_ends_with_nothing_asking`
(`live_sync_engine_e2e_test.rs`);
`a_rotated_routing_id_is_swept_and_the_prior_one_for_a_day_only`
(`catchup_sweep_e2e.rs`);
`a_welcome_naming_another_circles_routing_id_holds_both_circles`
(`foreign_routing_entry_e2e.rs`). Tracker: T-ROUTING-ROTATION.

**18. The live session's lifecycle.** A session is *Launched*, *Foreground*,
*Burst* or *Background* (`live_sync/drive.rs`), and that one value decides what
its holds may do: the foreground receives and drives in full, a started session
and a burst take in what arrives and finish what is stored, but for the holds a
permitted background call takes (paragraph 2), and a pause drives nothing and
holds no REQ. The core cannot see the screen, so the foreground is never
inferred. A start leaves its session *Launched*; it becomes the foreground's
only on a caller's claim, which the bridge makes in one place
(`foreground_claim`) from a flag the app fills from one strict read, that its
lifecycle state is `resumed`. Android's background service passes `false`. The
claim promotes a started session and never one in a burst or a pause; a health
tick without it repairs only the REQ that is due. A pass belongs to the stretch
of the lifecycle it began in: a pause narrows it, nothing widens it, and it
begins no further circle.

The front ends when no view of Haven is visible, not when Haven loses the
focus. Once it has ended, no location is sealed and no change of a circle is
begun or sent again unless it was asked for in front or the user allowed
background sharing (paragraph 2). The departure is made at the first `hidden`,
in the dispatch itself (`FrontDeparture.onState`,
`haven/lib/src/services/front_departure.dart`, the first statement of
MapShell's `didChangeAppLifecycleState`), and again as the first statement of
the `paused` and the `detached` handlers: it tells the session that the app has
left (`LiveSyncFfi::leave_front`) and, with background sharing off or
unreadable, ends every send that waits on the latch's token
(`RelayManagerFfi::end_background_sends`). A location's seal carries that token
wherever it was asked, so the end stops it before it is sealed and again before
each relay is written to. `inactive` ends nothing: a Haven that is visible
without the focus (Android's notification shade, a system dialog, the unfocused
half of a split screen; iOS's Control Center, an incoming call, the app
switcher) goes on sharing, because the two publishers ask whether the app is
visible (`appIsVisible`) and only then whether the user shares in the
background. A circle change the user asks for is begun only with the focus,
Leave apart: every claim handed to the bridge is the strict `resumed`
(`appIsResumed`). Two limits. A send under way while the app animates off the
screen, between `inactive` and `hidden`, can complete, as can an attempt
already being written at `hidden`. And what was asked of the bridge in front, a
circle change the user made included, ends as it began, a location excepted; so
does a full hold of the live session already under way at the departure, which
may still make a first send in its current runtime call and begins no other
circle.

A pause that lands during a start waits for it and then pauses the session it
made; a stop ends the start, and nothing takes a running session from it. The
app starts no session while it is away on a branch whose pause stops the engine
(`MapShell.liveSyncWanted`), and arms no heal timer while away. On iOS a burst
that finds no session starts one directly into itself; one that cannot
publishes nothing and reports a failed open. A burst's drives end by the budget
its opener measured, on the monotonic clock as well as the wall one.

A circle is *caught up* in a session only when every relay its REQ covers ended
its stored events, or a sweep's pass was answered to the end with nothing held
back. The mark is dropped at a pause, a stop, a re-issued REQ and the start of
a sweep, and no eviction, self-update or re-invite of this device's own is made
for a circle without it. A relay that was not connected when it was asked, or
that is silent past five seconds, is left out of the coverage and owes the
circle its history from that point (`relay_floors`, Rule 12). Its limits: a
relay that withholds events and still ends its stored events makes a circle
look caught up, one relay that drains is enough for a sweep, and a flood the
sweep holds back can keep a circle from being caught up. None gives anyone read
access; duplicate evictions are settled by convergence.

Proof: `only_the_foreground_makes_commits_and_a_pause_drives_nothing`,
`a_leash_reads_full_only_in_the_foreground_it_was_taken_in`
(`relay/live_sync/drive.rs`);
`a_start_claims_nothing_and_the_claim_behind_it_enters_the_foreground`,
`a_tick_that_claims_nothing_leaves_the_lifecycle_as_it_found_it_and_asks_for_no_drive`,
`nothing_a_req_owed_at_a_pause_is_released_after_it`,
`a_relay_dropped_after_its_eose_is_asked_again_from_where_it_was_asked`
(`relay/live_sync/session.rs`);
`a_drive_makes_no_self_update_for_a_circle_not_caught_up` (`relay/fanout.rs`);
`the_foreground_is_claimed_through_the_bridge_alone`
(`security_rule_gates.rs`);
`a_bursts_drive_begins_no_call_its_measured_budget_cannot_finish`,
`a_bursts_measured_end_is_not_stretched_by_a_clock_set_back`
(`live_plane_drive_e2e.rs`);
`haven/test/lints/foreground_claim_strict_read_test.dart`,
`haven/test/services/background_burst_coordinator_test.dart`. Where the front
ends: `haven/test/services/front_departure_test.dart` ("losing the focus alone is
no departure", "on the way out, the departure is made once at `hidden`", "past
the bridge call: its token is ended before the pause first waits");
`haven/test/lints/lifecycle_handler_reread_test.dart` ("every pause tells the
session and the background sends before anything else it does");
`haven/test/providers/location_publish_scheduler_provider_test.dart` ("beside a
focused neighbour or under the shade Haven is open");
`haven/test/providers/location_sharing_provider_test.dart` ("on screen without
the focus, background sharing off");
`an_entry_asked_before_the_app_left_enters_nothing`
(`relay/live_sync/session.rs`);
`a_stop_before_the_seal_is_answered_stopped_and_sends_nothing`
(`haven/rust_builder/src/api.rs`).

**19. When a relay blames the clock.** Every publish path keeps one rule
(`clock_skew::classify_publish_outcome`). A send is a clock refusal only when
no relay took the event and an `invalid:`, `blocked:` or unprefixed refusal
blamed its timestamp; one that is not sent again would carry the same
timestamp. A refusal as too old of an event signed more than 120 seconds ago is
about the event's age and blames no clock; relays that disagree on the
direction give none. The answer crosses typed, one variant a direction, and the
relay's words are dropped. A relay whose operator set its past window under 120
seconds can still raise a false "behind".

Proof: `only_an_invalid_blocked_or_unprefixed_refusal_is_read_for_the_clock`,
`publish_outcome_is_silent_when_a_relay_accepted`,
`an_old_events_refusal_is_no_evidence_of_a_slow_clock`,
`publish_outcome_collapses_contradicting_directions`
(`relay/clock_skew.rs`);
`a_refusal_as_too_old_is_a_clock_complaint_only_for_an_event_signed_just_now`
(`relay/runtime_transport.rs`).

### Relay URLs: one policy, judged on the parsed scheme

Haven dials `wss` relays only (a debug build's loopback opt-in is the one
exception, for hermetic tests). The scheme a URL has is not how its text
begins: `WS://host`, `ws:host`, `ws:/host` and a URL with a tab inside its
scheme all parse as plaintext `ws`. Every decision is therefore made by one
function on the parsed URL, `relay::url_norm::may_dial`: the publish and fetch
validator, the live-sync engine's gate, both normalisers that decide what may
be stored, the relay-list builders (kinds 10002 and 10050) and the validation
of a circle's routing component before Haven writes one. MDK admits any
spelling that parses to `ws`, so a circle admin on another client can write
such a relay into the routing component; dialled, it would show an on-path
observer the circle's routing id, the member's gift-wrap address and the
timing. Tests: `start_never_dials_a_plaintext_relay_however_its_scheme_is_spelled`,
`a_plaintext_relay_is_refused_however_its_scheme_is_spelled`,
`a_plaintext_relay_is_never_normalized_however_its_scheme_is_spelled`,
`a_relay_list_never_advertises_a_plaintext_relay`,
`a_circle_is_never_created_on_a_plaintext_relay`,
`update_circle_relays_rejects_plaintext_ws`.

A routing entry must also be on a public host. Every path that takes a
circle's relays from its routing component — the join and every later
re-derivation (`circle::manager::usable_relays`), the route a commit or a
location is laid on (`fanout::dialable`), and the transport's own check before
each send — keeps only what another account's
relay list may name (`relay::manager::foreign_relay_dialable`: `wss` to a host
MDK's `is_loopback_host` and `is_public_ip` admit, a domain accepted
unresolved apart from the loopback names), so an admin on another client
cannot point a member's sockets at `wss://10.…`, `wss://169.254.169.254` or
`wss://localhost` inside the member's own network. Haven never writes such an
entry: a relay update naming one is refused in fixed text naming no relay
(`circle_relays`), and so is a create whose caller named one (`routing_of`),
before anything is recorded or staged. A create whose caller named no relays
draws them from Haven's location pool (`circle::location_pool::pick_circle_relays`,
*The location relay pool* above) or a debug build's installed test list, which
may name a relay only the device can reach: such an entry is left out with the
pick's other exclusions, and the create is refused (`CircleError::NoLocationRelay`)
only when none is left. Residual: a domain that resolves to a private address, as
for MDK's own `reject_unsafe_relay_host` (tracker T-GROUP-RELAY-HOSTS). Tests:
`a_routing_entry_on_a_non_public_host_is_dropped_on_every_read_path`,
`haven_never_writes_a_routing_relay_on_a_non_public_host`,
`installed_override_reaches_the_pick_and_stays_subject_to_exclusion_and_the_host_rule`,
`pick_leaves_out_a_pool_entry_on_a_non_public_host`,
`a_circle_is_never_created_on_a_relay_with_a_non_public_host`.

A routing component is another client's to write, and what it names that
Haven may not dial is dropped one entry at a time. Every publish validates its
whole target list and the live-sync engine its whole session, so without that
a single plaintext entry — `ws://….onion` from another Marmot client is the
likely honest case — would stop every publish to that circle, the relay update
that would repair it, and receiving for every other circle on the device. A
circle's own relay list is therefore derived from the component
with each such entry left out, at the join and at every later re-derivation
(`circle::manager::usable_relays`); the component itself is never rewritten.
A circle none of whose entries may be dialled has an empty list: a publish for
it ends in the typed all-relays-failed outcome with nothing dialled, the engine
still starts, and Haven's own relay-update flow refuses to start from an empty
list — whether an admin is offered a repair there is an open product question.
Tests: `tests/foreign_routing_entry_e2e.rs`.

**What a refused event does.** Nothing. It is dropped inside the pool as if the
relay had withheld it: it is not logged (the text would be the relay's, at a
rate the relay chooses — Security Rule 15), it is not counted as an arrival,
the relay's `EOSE` keeps its meaning, nothing records its id as seen, and a
genuine event with the same id is admitted normally afterwards.

**What remains.**

- A relay can still withhold. Verification makes what arrives trustworthy; it
  cannot make anything arrive. The hold-backs and redelivery rules of Security
  Rule 12 are what answer a withholding relay.
- A relay can serve a superseded, genuinely signed replaceable event as the
  newest. Where several relays are asked, the newest `created_at` wins and a
  tie goes to the lower id, as NIP-01 keeps it (`newest_authored`, the per-relay
  page order, `newest_own_copy` under `read_own_profile_on_relays`, the profile
  parser). Where one relay is
  asked for one author — a member's profile — or one answers alone, the only
  defence is the local newer-wins gate, which protects once a newer copy has
  been cached and not before. Haven keeps no high-water mark for another
  account's relay lists or KeyPackages.
- The user's OWN profile is the one replaceable event Haven signs on top of.
  An edit is merged onto the relays' copy only when that copy is at least as
  new as the dated own-profile row this device holds; an older answer is
  superseded and is not built on (`merge_base`), so a relay replaying last
  month's profile cannot get fields removed since signed back. The row is
  written when a profile fetch caches the copy, when the read a publish makes
  for its base finds a newer one — before the publish, so a publish that then
  fails still leaves the row at the newest copy read — when a relay
  acknowledges a publish, and as the blank's record when the profile is
  deleted: dated as the blank is, written only after a relay acknowledged the
  blank and in one transaction with the record of its publication, so a relay
  that never took the blank can neither get the deleted profile cached again
  nor get the next edit built on it. A device with no dated row — a fresh
  import of the key, or the first edit after this release's reset, before a
  fetch has landed — builds on whatever the answering relays serve, and on
  what was saved alone when none answers. One window is not closed: the row
  is written after a relay's acknowledgement, so a process killed between the
  two has published a profile its row does not record, and until a fetch
  serves that profile back the row is older than what the device itself
  signed (closing it needs the intent written before the publish). The cached
  row is a faithful base once it is written from an event: it stores the
  event's whole metadata object, the fields Haven does not model included,
  with the user's own queued edits on top. A row created by saving on a
  device that has not yet fetched or published the profile holds only what
  was saved there, and is dated 0 so that no served copy is ever older.
  Saving an edit and removing the photo both take their base this way, in
  the sync that publishes them; when no relay serves the profile the base is
  the cached row. Removing the photo is local (`stage_own_picture_removal`:
  one transaction that drops the staged and the published bytes, clears the
  row's `picture` and stages the clear as an outbox edit — no lock, no
  secret, no relay), and `sync_own_profile` publishes it. For a pending set
  that carries nothing saved — the clear alone, or an owed deletion blank —
  the sync reads the retraction gate under its lock, before any footprint,
  and decides on what the pass will actually publish (`retraction_gate`):
  a relay copy was found, or this device published and holds a dated row —
  publish; never published here and every relay answered that none holds a
  profile — settle, leveled locally with nothing sent (never a version that
  still carries a staged photo); anything less — hold, on the ladder (the
  old fail-closed, kept). A pending set with saved content publishes
  unconditionally. A name queued before the removal, or saved while its
  sync was publishing, rides the next event that carries it and is never
  recorded as published by one that did not; a photo saved while a removal
  is pending is kept and stays pending, the removal is published first, and
  a commit at least one relay acknowledged clears the removal only when its
  version is at or past the one the removal was staged at. A removal some
  relay of the pool did not take is not done — that relay still serves the
  photo to the peers who read the profile from it — so it is never recorded
  as synced: the event is owed to that relay (next bullet). The blank a
  deletion publishes is owed the same way, in the transaction that wipes the
  cache. The backoff is dated when a pass ends, never when it began, so a
  slow upload cannot come back already due.
- **A publish some pool relay never serves is re-sent, byte for byte, to that
  relay alone, with no cap.** This holds for a saved edit, a photo removal
  and a deletion's blank alike. The newest event of the saved version at
  least one relay acknowledged — a complete one, or a text-only one while the
  staged photo has never been uploaded — is kept, with the relays known to
  serve it, as the one owed event (`profile_publish_debt`; every later save,
  removal, deletion or redirect deletes it, and it is verified on load). A retry offers that same
  event only to the relays that do not yet serve it; the relay's `OK` is not
  read as coverage — nostr-rs-relay and khatru answer `OK true` to an older
  replaceable, strfry `OK false` with a prefix no NIP names — so each relay
  that answered is read back once and ordered against the event by
  `(created_at, lowest id)`: one serving the event's own id is covered; one
  serving a newer copy another client wrote redirects the debt (the copy is
  cached, the debt dropped, and one new event merged onto it is signed for
  the whole pool, at most once per pass); one serving less, or not ending
  its answer, stays owed. A relay that refuses the owed event on timestamp
  grounds (classified by prefix; the text is never logged) and serves
  nothing earns one fresh signing per edit and then simply stays owed. The
  cost of an owed relay is one dial, one `EVENT` and at most one `REQ` to
  that relay alone, at most four times in the first hour (30 s, 2 min, 8 min
  and 30 min after the last pass) and then at most once per six hours, only
  while the app is opened (cold start, resume, and a foreground timer armed
  to the ladder's due time while the app is in the foreground; never from a
  background isolate); healthy relays see no connection, no frame and no new
  `created_at`. The debt ends when every relay of the usable pool serves the
  event, or when the relay that does not leaves the pool — retired in an app
  release, excluded as contaminated, or removed by the user; it is not
  capped (owner decision 2026-11-10: a cap would make "complete" untrue for
  that relay's readers). What remains: in the pass that signs the event a
  relay's `OK` counts as covered without a read-back, so a relay that held a
  newer copy and did not answer that pass's read is believed covered until
  the next edit; and a pass no relay acknowledged records nothing and signs
  fresh next time. While every Blossom server refuses the photo, the
  text-only event that carried a pending name or removal stays the owed one:
  each rung uploads first and, on failure, only re-sends that event to a
  relay that lacks it — a new kind-0 is signed once the photo is up, and its
  full coverage, not the text-only event's, clears the outbox. No screen
  reports any of this: the Identity page renders the local row, the same in
  every publish state.
- **A pool relay the profile was never sent to is sent it, byte for byte,
  though nothing is saved.** "Every usable pool relay serves it" is a
  statement about the pool as it was, and the pool changes: a release swaps
  relays (four of eight on 2026-10-31), the user adds one. The outbox records
  the pool coverage was last settled against (`covered_pool_json`), and
  coverage is owed when none is recorded — an upgraded install, an install
  whose record a storage reset took — or the usable pool has a relay it
  lacks. A deletion records that no pool is owed, so nothing is re-sent
  after one — not the blank, and not a profile whose deletion could not be
  verified — until the next save. A coverage pass (`sync_own_profile` with nothing pending, on the
  same triggers and ladder as a save) reads the own kind-0 from every pool
  relay and offers the newest copy any relay serves, unchanged, to the relays
  that answered without it; each is covered only by a read-back that serves
  that id. It signs nothing and is handed no key, and the app does not read
  the identity secret out of secure storage for it
  (`ProfilePendingStateFfi::save_pending`, `syncWithSecretOnlyToSign`). It
  publishes nothing for an account no relay serves a profile of. A relay that
  did not answer may hold a blank or a rename newer than the copy in hand, and
  re-sending the older one would put a retracted profile on a relay that never
  had it. So the pass acts on a WHOLE read — every relay ended its answer or
  serves the newest copy — with one exception: the newest copy this device has
  itself recorded (the dated own row — its acknowledged publish, or a copy an
  own-profile read cached — at the same `created_at`) is re-sent past a silent
  relay, which is then owed it on the ladder like any relay a save could not
  reach. That is the profile this device already holds as current, and without
  it one pool relay that is down would keep the profile off every relay that
  joined. It does not offer a copy older than the dated
  own row. Its records are keyed to the version it started from, so a save
  made meanwhile keeps its own owed event and its own ladder. What remains:
  an install with no dated own row (a storage reset, before its first
  own-profile read) re-sends nothing while a pool relay is unreachable, and
  each rung (the 6 h one at most, foreground only) asks every pool relay for
  the own pubkey again; a profile retracted from ANOTHER client, whose blank
  only a silent pool relay holds, is re-sent to the relays that lack it until
  that relay answers, when the newer copy replaces it; a relay that refuses
  the served copy as too old stays owed on the ladder, since nothing may
  re-date it; a relay that takes the profile and drops it LATER is not
  noticed — a settled pool is not read again; and a deletion that failed on a
  build before 2026-11-12 left a row indistinguishable from an upgraded
  install's, so the profile it failed to remove is re-sent to the relays that
  joined the pool. Disclosure is what a save already makes:
  one single-author `REQ` for the own pubkey, and the own already-public
  event, to relays of the profile pool only.
- **A member's relay that does not answer costs one more request, not a
  miss.** Only a relay's own `EOSE` says it holds nothing for an author. After
  a failed connect, a `CLOSED` (rate limit, auth-required) or a `REQ` that
  outlives its bound, the author is asked once more in the same cycle, at the
  other of its two assigned relays. When that one does not answer either,
  what is stamped turns on what a relay was told: an author no relay could be
  reached for is left unstamped — so a device that is offline does not walk
  every unresolved member up a backoff with no relay having been asked — and
  an author a relay was reached for backs off as a miss, because unstamped it
  would be asked again on every trigger and a relay that declines to answer
  would be handed a count of this device's foregrounds. A relay that did not answer one
  author is not asked for the rest of its slice, nor sent another author's
  second request, in that cycle. A real miss alternates the author between
  its two relays (never a third) behind `30 s → 2 min → 8 min → 30 min`, then
  every 30 minutes: the authors asked for are the people in the user's
  circles, a resolved one is re-asked on a 15 to 30 minute tier anyway, and a
  longer last rung only hid a member for hours after their profile appeared.
  A lookup of a key the user typed asks at once whatever the backoff, at the
  rung the misses reached.
- The policy is not a ban. A relay that sends a forgery is not disconnected,
  demoted or reported: that would be state a relay can reach and a surface the
  user would need, and it cannot be logged per relay.
- A validly signed event of the wrong author or kind is still a relay's to
  send. The checks that bind an answer to the account and kind that were asked
  for are separate, and unchanged (`RelayManager::newest_authored`,
  `pick_keypackage_from_events`, `retain_own_events`, the profile parser).
- The Welcome inside a gift wrap is an unsigned kind-444 rumor (Security Rule
  3). It is never a relay event and is never passed to `verify()`; the gift
  wrap that carries it is, and is.
- A kind-445's outer signature is an ephemeral key's and authenticates no
  member. MLS authenticates the content; this check only stops a forged copy
  from standing in for the genuine one. Anyone can still wrap the same
  ciphertext, or junk, in a new validly signed 445 with any `created_at`, `h`
  or `expiration`; that is a different id, and is what the cursor rules and MLS
  answer.
- Cost: one SHA-256 and one BIP-340 verification per frame the hook is asked
  about, on the sending relay's own socket-reader task, so the back-pressure
  falls on the relay that floods; the CPU it costs is this device's, as the
  pool's own verification of unseen events already was. The pool's own
  first-sight check runs under a cache lock all of a client's relays share, so
  a flood of unverifiable frames from one relay also delays the others; that
  is the pool's behaviour and is unchanged. An event seen for the first time is
  verified twice, by the pool and by the policy. Haven keeps no verification
  cache of its own.
- What an earlier version stored. Nothing on the device predates this check:
  the storage reset (`haven-core/src/storage_reset.rs`) deletes every store a
  version before it wrote — the circle store, which holds the profile cache,
  the cached pictures, the cursors, the refused-object ledger, the last-known
  locations and the member directory, and both MLS stores — and the app clears
  the one preference that could carry relay-derived text, the user's own
  display name. Each is first written again from verified events
  (`hard_reset_first_open.rs`
  `nothing_a_relay_planted_before_the_update_outlives_the_reset` for what the
  circle store held, `the_migrated_build_never_opens_a_pre_migration_store`
  for the three other files, and the app's `storage_reset_own_name_test.dart`
  for the preference).
- What a relay already holds is not Haven's to repair. Haven merges an edit
  onto the newest copy that passes `Event::verify()` and is not older than this
  device's own dated row, and carries across every field it does not model or
  show (`lud16`, `lud06`, `nip05`, `website`, `banner`), because another client
  may own it: such a field stays until the user removes it with a client that
  shows it. Only the name, bio and photo cross to the app. A copy dated in the
  future is stayed ahead of by Haven's own later edits, but not by an edit
  another client stamps with the current time.

Proved by `relay::verified::tests`, `haven-core/tests/forged_relay_event_e2e.rs`,
`haven-core/tests/forged_group_event_e2e.rs` and the two `a_forged_…_via_real_ffi`
tests in `haven/rust_builder/src/api.rs`, each against a scripted relay that
forges on the plane under test. `the_pool_alone_refuses_every_forgery_of_an_id_it_has_seen`
and `the_pool_hands_on_nothing_its_admission_policy_refuses` hold the two facts
about the pinned pool the policy stands beside (`docs/MDK_UPSTREAM_TRACKER.md`,
`T-POOL-VERIFY-CACHE`).

## Security Architecture

### Database Encryption

Haven uses SQLCipher (encrypted SQLite) for all persistent databases. Encryption keys are stored in the system keyring:

- **iOS / macOS**: Keychain
- **Android**: Keystore
- **Linux**: none — Linux is not a supported platform; keyring setup returns an error
- **Windows**: Credential Manager

| Database | Purpose | Service ID | Key ID |
|----------|---------|------------|--------|
| `session-v2.sqlite` | MLS group state (MDK v0.24.0 `AccountDeviceRuntime`; WAL) | `com.oblivioustech.haven` | `mls.session.key.v2` |
| `circles-v2.db` | Circle metadata, contacts, memberships | `com.oblivioustech.haven` | `circles.db.key.v2` |
| `tiles-v2.db` | Encrypted map-tile cache | `com.oblivioustech.haven` | `tiles.db.key.v2` |

The stores that builds on MDK v0.9.4 wrote — `session.sqlite`,
`circles.db`, `tiles.db` and `haven_mdk.db`, keyed by `mls.session.key.default`,
`circles.db.key`, `tiles.db.key` and `mdk.db.key.default` — are deleted with
their keys by the storage reset below and never opened again.

**The stored circle selection (owner decision D1).** `circles-v2.db` also holds
the circle the user last selected, so a launch can restore it: at most one row
(`circle_selection`), in three states — no row (never chosen), a row with no id
(the user chose to have no circle selected) or a circle's MLS group id, which
never leaves the device (Rule 4). Rust stores it nowhere else, and it crosses
the bridge only through the typed pair `CircleManagerFfi::circle_selection` /
`set_circle_selection`; a write that names no circle row stores nothing and is
answered `CircleSelectionOutcomeFfi::UnknownCircle`. A trigger on `circles`
(`circle_selection_ends_with_its_circle`) deletes the row with its circle's,
whichever statement deletes that row — today the one in
`CircleStorage::delete_left_circle`, reached from a leave's finalizer
(`complete_leave`: a leave, a removal's or a disband's clean-up, a refused
unconsented join) and from a create that abandons the group it founded — so
the selection never names a circle that is gone; the logout wipe deletes it
with the file. A trigger and not a foreign key: foreign keys are enforced on
this connection only by the bundled SQLite's compile-time default. The id is
in no `Debug` rendering, log line or FFI error string
(`circle::storage_selection::tests`,
`the_stored_circle_selection_is_typed_and_ends_with_its_circle`,
`the_stored_circle_selection_debug_redacts_the_group_id`).

On the Dart side the selection is read and written only through
`CircleService.circleSelection` / `setCircleSelection`
(`CircleSelectionController`, `haven/lib/src/providers/circles_provider.dart`):
no SharedPreferences entry holds it. A choice the user makes — a tap on a
circle, a deselect, the circle they create or accept — takes effect at once and
is then written, choices in the order they were made, and a write that fails
does not undo it; a selection cleared
because its circle ended is not written, the trigger above having already
returned the store to never chosen. The first circle-list read of an identity
restores the selection, once: a stored circle only when the list holds it, the
choice of no circle as no circle, and never chosen as the only circle when
there is exactly one — which is not written back, so a second circle does not
inherit a choice nobody made. A store that cannot be read, a wiped service
included, restores nothing and is asked again at the next list read. The
controller is one of the identity's providers, so a logout and a login drop
the selection held in memory. A restored selection starts the map-tile
prefetch around that circle's members' last stored positions without a tap,
where it used to follow one; the owner accepted that with D1. It does so only
with the app in front — at a launch the user makes, or at the moment a process
started in the background is brought to the front — and never while nobody is
looking: unless the lifecycle reads `resumed` the map page neither frames
those members nor schedules or runs the prefetch around them, so a process iOS
relaunched for a location event asks the tile provider about no member. In a
build with `HAVEN_LIVE_SYNC=false` a restored selection also makes
`memberLocationsProvider` issue that circle's relay fetch at launch and on its
30 s timer without a tap; the default build reads the cache only
(`INV-R-TILE-COORDS-CARRY-MEMBER-POSITIONS`,
`INV-D-CIRCLE-SELECTION-RESTORED-FROM-THE-ENCRYPTED-STORE-ONLY`;
`haven/test/providers/circle_selection_restore_test.dart`,
`haven/test/pages/map/map_page_peers_in_front_test.dart`).

**The circle names preview.** A launch can wait seconds for the process that
holds the MLS session to hand it over (Rule 14), and the circle manager opens
behind that wait. Meanwhile `circle_names_preview` (the FFI free function of
the same name) reads from `circles-v2.db` the display names the circle list
will show and where the stored selection falls among them — once, on a
connection of its own that is closed before it returns. It cannot write: the
file is opened only if it exists, with `SQLITE_OPEN_READ_ONLY` and without
`CREATE`; the key is read from the keyring and never minted
(`read_existing_circle_db_key`, which also leaves out the iOS access-policy
migration, because that writes keyring entries; on Android the keyring
store's own read creates its Keystore wrapping key when that is missing, as
the opener's read does, and no entry with it); none of the opener's schema
steps run; no `LiveSessionGuard` is
taken, no MLS database is opened and no identity secret is passed in. So it
cannot re-create a store or a key a logout wipe removed. It answers only for a
store whose `PRAGMA user_version` is exactly this build's (`SCHEMA_VERSION`,
which `CircleStorage::initialize_schema` writes last and only ever raises — a
store last opened by a build from before the stamp is unknown until its next
full open), and only once the storage reset below has finished its deletions
for the directory in this process: it asks, and never runs the reset. Every
other case — no file, no key, a wrong key, a plaintext file, another build's
stamp, a store held exclusively for longer than 100 ms, any SQL error — is the
one typed "unknown", which is not "no circles"; nothing is logged, and the
bridge type's `Debug` shows only whether it answered. What it lists is what
`CircleManager::get_visible_circles` lists from the same rows: circles with an
accepted membership row, newest `updated_at` first, names normalized on read.
A held invitation has no circle row and a left circle's row is deleted, so
neither is named. It is names only — no id, roster or health — and can be
briefly stale against the list the open produces: the open may end a leave or
undo an unconsented join (the row goes), finish an accepted join (a row
appears), and only the engine knows a circle was removed, disbanded or
quarantined. It reads whatever store and key are on disk: a caller shows it
only for the identity that is loaded, and only after the launch's retry of a
failed logout wipe (`tests/circle_names_preview.rs`, `circle::names_preview::tests`,
`the_circle_names_preview_reads_the_managers_store_and_creates_nothing`,
`the_circle_names_preview_debug_redacts_the_names_and_their_number`).

On the Dart side the names have one use: the circle selector shows them, marked
as still loading, while the circle list has never answered. They are a type of
their own (`CircleNamesKnown`: names and an index, no id), read through
`CircleService.circleNamesPreview` by one provider
(`circleNamesPreviewProvider`) that the selector alone reads, so no `Circle` is
built from a name and nothing is selected, stored, published or read for one;
a row of names cannot be chosen
(`haven/test/lints/circle_names_preview_sites_test.dart`). The store is not
asked while the logout-wipe marker is set — a logout sets it before anything
else, and it is still set at a launch whose retry of the wipe failed — while no
identity is loaded, or by a wiped circle service, and `main()` runs that retry
and the storage reset before any widget exists. A store that knows of no circle
shows nothing: only the list says there are no circles. The names are dropped
the moment the list answers, with data or with a failure, and are not read
again; they are scrubbed with the identity's other providers at a logout and a
login. Residual: a logout whose wipe failed and whose marker could not be
written either leaves a store nothing marks; the names then shown are those of
the store the circle list itself is about to read
(`INV-D-CIRCLE-NAMES-PREVIEW-SHOWN-ONLY-AS-NAMES`;
`haven/test/providers/circle_names_preview_test.dart`,
`haven/test/services/nostr_circle_service_names_preview_test.dart`,
`haven/test/widgets/circles/circle_selector_names_preview_test.dart`).

**Session open timings.** MDK times its own session open
(`AccountDeviceRuntime::open_timings`): the whole open, the store open, the
engine build and the group hydration, with an exact count of the groups it
quarantined. At the open Haven keeps only the bucket each of the four durations
falls in — under 10, 30, 100 or 300 ms, under 1 s, under 3 s, or 3 s and more —
and neither a duration nor the count. One read,
`CircleManagerFfi::session_open_timings`, hands them to Dart as pairs of
fieldless enums, for ranking start-up work; nothing in Rust logs them, and
MDK's own `tracing` event with the raw figures has no subscriber
(`check_no_tracing_sink.sh`) (`nostr::mls::open_timings::tests`,
`the_session_open_timings_cross_as_stages_and_buckets_only`,
`every_stage_and_bucket_crosses_as_its_namesake`).

Dart reads them once, when the app's circle manager first opens in the UI
isolate, and marks each stage's bucket on the `dart:developer` timeline. A mark
is one of 28 string literals (`haven.startup.open.<stage>.<bucket>`) with no
arguments; where the VM records it, it stays in the VM's in-process timeline
buffer and leaves the process only when someone takes a trace. The buckets
reach no log and nothing else in Dart reads them
(`INV-K-SESSION-OPEN-TIMINGS-REACH-ONLY-THE-TRACE-TIMELINE`;
`haven/test/lints/startup_timeline_labels_test.dart`).

All keys are 32 bytes of `OsRng` output. `circles-v2.db` and `tiles-v2.db` apply
the key raw (`PRAGMA key = "x'<64-hex>'"`, KDF bypassed). The MLS
`session-v2.sqlite` key is provisioned differently (security F5): the keyring stores the raw 32
bytes, and Haven feeds their lowercase-hex encoding to the Dark Matter
`storage-sqlite` backend as a **SQLCipher passphrase** (`SqlCipherKey`), which
SQLCipher stretches through PBKDF2 (`cipher_compatibility = 4`) — a pure
defense-in-depth stretch over already-256-bit material. The passphrase is
`Zeroizing` end to end and never logged; `session-v2.sqlite` runs **WAL** (the
pre-Dark-Matter MLS DB was rollback-journal) with `secure_delete` and
`cipher_memory_security` (see `haven-core/src/nostr/mls/storage.rs`;
`tests/mls_store_memory_security_on.rs`). A test fixture's store
(`StorageConfig::test_storage_options`, test and `test-utils` builds only)
runs it off: the setting is process-wide and one-way, and on it serialises a
test binary's threads behind SQLite's allocator mutex
(`tests/mls_store_memory_security_off_in_tests.rs`).

**Storage reset and secure-erase (owner decision D1).** Haven carries no
importer for a store MDK v0.9.4 wrote, so the first
open after the upgrade runs `reset_pre_v2_storage` (`haven-core/src/storage_reset.rs`,
also called by every store opener, since a background isolate may open first):
it deletes all four pre-migration databases with their `-wal`/`-shm`/`-journal`
sidecars AND destroys all four old keyring entries together with each one's
iOS access-policy companions (`{id}.afu.v1`, the migration marker, and
`{id}.afu.bak`, a full copy of the key: a surviving backup is the key at rest),
and the new stores use new file names and new key ids, so a leftover is never
read or reused. Unlinking
alone is NOT a secure erase — the old databases were not all written with
`secure_delete`, and flash wear-levelling leaves residual ciphertext — so
**destroying the key is the practical secure-erase** for an abandoned SQLCipher
database. Circles, memberships, locations, petnames, custom relays, the
relay-list publish toggles, unsynced profile edits and every cache go with them;
the identity key does not. A zero-byte marker (`storage-reset-notice`) records
that the reset deleted the user's data (the session, circle or MDK database; a
tile cache alone owes no notice), and it is written BEFORE anything is deleted:
if it cannot be written the pass deletes nothing, so no circle can vanish without
the notice owed. The publish gate fails closed: it stays shut while the marker
stands OR any pre-migration user store survives (a pass that could not write the
marker, or could not delete a store). A second marker (`storage-reset-prefs`),
written with it, makes the app clear its own preferences naming the deleted
circles (and its local copy of the user's display name, which the deleted outbox
may never have published; it is re-taken from the user's published kind-0)
exactly once, on whichever launch first sees it — never on later launches
while the notice merely waits, and never again on a pass that retries a store it
could not delete: clearing writes a third marker (`storage-reset-prefs-cleared`)
that stops the retry re-owing it, because by then the preferences name circles
made after the reset. The logout wipe removes the notice and that third marker,
both being the departing identity's. Until the user answers the one-time notice
(`acknowledge_storage_reset`), no plane publishes a relay list (kind 10002/10050)
or a KeyPackage, so the defaults the reset restored are never published before
the user is told. The reset logs one boolean, never a path, a count or a key id.
Its deletions run once per process and data directory: after a pass in which no
removal failed, a later opener's pass skips them while no pre-migration file is
on disk (a file found is deleted, with its notice, like the first), and still
writes the markers and reports the notice as they stand at that call. The record
of that pass is in memory only, keyed by the resolved directory; a directory
that cannot be resolved, a pass with a failed removal and a pass that could not
write its marker leave none, so the next opener runs the deletions in full, and
so does every new process.

A `circles-v2.db` its key cannot read, encrypted under another key or not
encrypted at all, is refused and left as it was: it is never read without the
key (`a_plaintext_file_is_refused_and_left_untouched`).

**First open at process start.** SQLCipher finishes its own start-up after
SQLite has already told every other thread the library is ready, and until it
has, `PRAGMA key` fails. The UI isolate, the Android foreground service and the
catch-up worker are isolates of one process sharing one loaded library, so the
tile cache opening in one and the circle manager opening in another could meet
at process start and one of them fail to open: a tile cache left off until the
next launch, or a background wake that publishes or receives nothing. No data is
at risk in that failure: the key is refused before any page is read, so it is
never mistaken for a wrong key, and nothing is recreated or migrated. Every
store open therefore first runs SQLite's initialisation to completion under a
process-wide lock (`haven_core::sqlcipher_init::ensure`). A failure of the
in-memory open is returned as the caller's storage error and the next open tries
again. A failure of SQLCipher's own start-up is not visible to the gate and
cannot be retried in-process (SQLite has already marked itself initialised);
every keyed open then fails closed until the process restarts.

What holds it, and what each part holds:
`scripts/ci/check_sqlcipher_first_use_gate.sh` holds, from the source text alone,
that every direct SQLite open has the call ahead of it in the same function.
`haven-core/tests/sqlcipher_first_use_gate.rs` runs each store opener it lists
in a process of its own and fails if the gate has not run by the time the open
returns (an opener missing from that list is held by the guard alone); its
second test opens sixteen stores at once as a process's first contact with
SQLite, which shows only that concurrent first opens succeed and do not
deadlock. `sqlcipher_init::tests` hold the gate's blocking and its retry. No CI
test reproduces the race itself. The gap is upstream's
(`docs/MDK_UPSTREAM_TRACKER.md`, T-SQLCIPHER-FIRST-USE).

**Linux**: not a supported platform. Haven has no keyring store there, so
keyring setup returns an error, and no encrypted store opens unless a test has
installed the in-memory store.

**iOS keychain accessibility (owner-approved tradeoff)**: On iOS the SQLCipher
DB keys (`mls.session.key.v2`, `circles.db.key.v2`, `tiles.db.key.v2`) are
stored with `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` rather than the
keyring library's default `kSecAttrAccessibleWhenUnlocked`. The default makes a
key readable *only while the device is unlocked*, so a background wake while the
device is locked cannot read the key, cannot open the encrypted database, and
location publishing fails silently. `AfterFirstUnlockThisDeviceOnly` makes the
keys readable after the first post-boot unlock — the minimum accessibility that
permits locked-device background location publishing.

- **`ThisDeviceOnly`**: the keys are never iCloud-synced and never migrate
  off-device (no backup/restore to another device).
- **Migration is delete-then-add, made crash-safe with a backup**: re-setting a
  value on an existing keychain item does not change its `kSecAttrAccessible`, so
  each key is migrated once by reading its bytes, deleting the item, and
  re-creating it with the new accessibility. Delete-then-add has a window in
  which the key exists in neither form, and for the MLS key that loss would be
  catastrophic (orphaned encrypted state). To close that window the migration
  stages a **backup** copy of the key (sibling id, same access policy) *before*
  deleting the original, and on the next launch recovers the primary from any
  stranded backup — so at every instant at least one copy holds the bytes and an
  interrupted migration is always recoverable. On an outright re-create failure
  the original bytes are restored immediately. A guard ("marker") entry makes the
  migration idempotent. See `haven-core/src/keyring_policy.rs`. This is a no-op on
  every non-iOS target; macOS/Linux/Windows/Android keychain behavior is
  unchanged.
- **Narrowed seized-device caveat (owner-approved)**: under
  `WhenUnlocked`, re-locking the device re-protects the key so a seized locked
  device could not surrender it. Under `AfterFirstUnlockThisDeviceOnly`, a
  still-powered-on device that has been unlocked at least once since boot can
  have the OS surrender the DB key *while locked*. A device that has been powered
  off (and not yet unlocked since boot) keeps the key sealed. The user explicitly
  approved this tradeoff to enable locked-device background location sharing.

### Sync-state at rest + account-wipe on logout (M10)

The relay live-sync bookkeeping — the persisted receive **cursors** (`sync_cursors`)
and the gift-wrap **dedup set** (`processed_gift_wraps`) — lives **only** inside the
SQLCipher-encrypted `circles-v2.db` (or in memory), never in plaintext
`SharedPreferences`/Hive. A dedicated at-rest test
(`haven-core/tests/sync_state_at_rest_test.rs`) writes high-entropy sentinels to
these tables and byte-scans the DB file **and every sidecar** (`-wal`/`-shm`/
`-journal`) to prove nothing spills in the clear, before and after the handle is
dropped.

The dedup set is **bounded and aged**: rows older than
`PROCESSED_GIFT_WRAP_RETENTION_SECS` (the inbox gift-wrap lookback + 48 h ≈ 9 days,
compile-time-asserted to exceed the lookback) are pruned, with a hard row cap of
`MAX_PROCESSED_GIFT_WRAPS = 10_000`. Pruning runs opportunistically on foreground
and on background wake.

**Wipe-on-leave**: `delete_circle` removes the left group's `sync_cursors` row and
all of its `processed_gift_wraps` rows in the same transaction as the circle delete.

**Wipe-on-logout leaves no decryptable data at rest.** Deleting the identity
tears down all MLS state: it deletes the MLS `session-v2.sqlite` and
`circles-v2.db` files **and removes their keyring keys** (`mls.session.key.v2`,
`circles.db.key.v2`, each with its `.afu.v1`/`.afu.bak` access-policy
companions — so neither the ciphertext nor any copy of the key survives), after
resetting the sync cursors. (Every pre-migration store and key is already gone
via the storage reset above.) A
one-way `_wiped` latch on the circle service closes a re-open race: the M8
maintenance timers run on their own cadence regardless of the live-sync engine
(LIVE by default since M11, but stopped on logout — once before the wipes and
again behind the latch, where nothing can start one, because the shell that
owns its restarts stays mounted across a logout; see `deleteIdentity`. A stop
the engine answers as still holding, or does not answer within the one restart
budget both stops share (65 s in all), does not hold the wipe back — a user who
killed the app during an unbounded wait would keep the key. A stop given up on
is torn down on the Dart side at once: its session delivers nothing more, and
no session is adopted until the engine's stop returns. What that core still
holds is closed by the engine's own stop, which is bounded: it waits one relay
operation for the lifecycle lock and then tears down beside a holder that
will not let go, so its REQs are closed and its relays are told to close
within about seventy seconds whether or not the stop answers drained
(`a_stop_whose_lock_is_held_tears_down_within_its_bound`). No relay of the
live pools retries and nothing re-dials after the stop, so a connection task
the stop's termination reaches dials no more; a dial already in flight is
dropped, and a handshake it still completes carries nothing
(`LiveSyncCore::terminate_all_relays`; "iOS background sharing: presence only
at publish instants (P4)"). Only a pool that answers none of the stop's
bounded steps keeps its connections, with nothing re-dialling them, until they
end or the process exits. That core's open handles on the unlinked
files last until its last task ends, at worst until the process ends), so a
maintenance tick could
otherwise call into the circle service *after* the wipe and cause SQLite to
re-create a fresh, decryptable `circles-v2.db` + a fresh keyring key. The latch refuses any re-open once logout has
begun; a re-check after the DB-open FFI and a drain of any in-flight open ensure
the wipe deletes whatever a racing open created, so no decryptable database can
be resurrected. The latch is per-instance and the service is a rebuilt-on-login
provider, so a subsequent login is unaffected.

**What of one identity outlives it into the next in the same process.** One
provider container lives across a logout and the login that follows. Every
provider that was built from the identity — the relay-preferences handle and
the three relay lists, the circle list, the invitation and KeyPackage
providers, the location service with its in-memory cache and its cached
pubkey, the schedulers and the per-identity state notifiers
(`identityScopedProviders`, `haven/lib/src/providers/identity_scope.dart`) — is
dropped at the end of the logout and again at the login, and the live-sync
event router reads its circle service at each event rather than holding the
one it was built with. Before this the next identity's inbox REQ was issued on
the previous identity's cached inbox relay list, which with a customised list
linked the two at that relay; its streamed Welcomes were handed to the wiped
circle service. A provider outside the set that captures an identity-scoped
value while it is built fails `haven/test/providers/identity_scope_test.dart`.
The end of the logout also clears two process-lifetime accumulators outside
that set: the clock-skew detector's evidence (the deleted identity's peers'
pubkeys and clock offsets), which nothing of that identity refills behind the
reset because a wiped location service records no sample, and the waits
before each of its circles' leaves may be asked about again
(`MaintenanceService.forget`; keyed by those circles' group ids). A location
of that identity the event router still has in a handler is dropped
(`forgetIdentity`). The logout also shuts the publish pool — after every stop
has returned or been given up on, after the wipe and after the key is deleted —
so the next identity's first publish opens sockets of its own
(`NostrRelayService.shutdown`, which also shuts a pool still being opened).
Before this, the pool's sockets lived
10 to 70 s past their last send, and the next identity's publishes inside that
window rode them — the Dart side's location, commit, KeyPackage and
relay-list publishes all ride that pool (`RelayManagerFfi`'s own manager) —
which linked the two identities at that relay. No publish of the deleted
identity can start on the pool by then: every publish needs an MLS operation
the latch refuses, and the timers that publish were cancelled before the wipe;
one still out is cut. A fetch can still be made while logged out, so every
login shuts the pool again before it provisions the next identity, and that
identity's first publish or fetch opens a pool of its own whatever the old one
carried. The cost is one fresh connection for the next identity. Profile
publishes build a manager of their own per call, and the live session's
fanout drives use a pool of their own, closed with the session. Each upload
of a profile picture (all the servers one call tries) and each download builds
a Blossom client of its own and drops it with the call: no connection outlives
its request, and no TLS session —
rustls keeps resumption tickets in its client config, one per client — so
nothing one identity's request opened, not even a ticket, is presented by the
next identity's (`no_connection_outlives_its_request`,
`no_tls_session_outlives_its_request`; the cost is a full TLS handshake per
request, and avatars are cached). The relay sockets cannot resume across
identities either: each connection builds a TLS config of its own
(`async-wsocket` 0.17.0 `native/mod.rs` `client_async` →
`tokio_tungstenite::client_async_tls`, which with no connector given builds a
fresh rustls `ClientConfig`, and its session cache, per connection —
`tokio-tungstenite` 0.28.0 `tls.rs` 91-130). Of what a relay can
observe or the next identity's engine is started from, two things outlive the
logout: the mounted shell's set of circles its engine restarts re-subscribe,
held until onboarding replaces the shell, which is the only place a login runs
(pinned by the same test); and a stop given up on, whose
core's sockets and REQs last until its bounded stop closes them and whose
open file handles last until its last task ends (above).
The location service's in-memory cache is closed by the wipe, and a streamed
location whose identity the logout has ended before its handler reached the
location service is dropped — the event router forgets the identity at the
logout's end, and an event is judged by the identity current when it arrived
— so no coordinate of the deleted identity's peers is merged behind the
logout, then or after the login. No other stop drops one: after a pause, a
detach or a foreground restart the location service's own state decides: a
paused one persists the fix where it still holds the store (not on Android with
background sharing on, where the store is handed to the foreground service)
and merges nothing into its closed cache.

### Scheduled background wakes (M7)

Since M7-E, Haven schedules OS background wakes so a backgrounded/killed device
can catch up on missed circle updates without a foreground session. The wake
triggers differ per platform: **Android** — a WorkManager periodic task, which
the OS runs at most every ~15 minutes (subject to Doze/battery); **iOS** —
Significant-Location-Change or region-exit relaunch (200 m, or 500 m without the
current background consent; movement-triggered), a visit relaunch (arrival at or
departure from a place; monitored only under the current background consent),
plus a `BGAppRefreshTask` floor and a `BGProcessingTask`, requested only under
the current background consent, that iOS runs only while the device is idle (both OS-discretionary timing). No push/FCM/APNs is used —
that is an intentional privacy choice (a push gateway learning every peer's
wake timing is strictly more metadata than a relay; the M7 architecture rejects
it, enforced by a CI guard).

Each wake **receives first, is consent-gated, and makes a commit only when its
caller was permitted to send and nothing has ended that since**:

- A wake runs the catch-up sweep (`run_catchup_all_circles`), which receives in
  holds that make no commit and then sends, in one hold, what the wake was
  permitted to. Not permitted, it only sends again, byte for byte, a commit a
  relay was already sent, or a proposal one was while its circle is at the epoch
  it was made for; once its token has ended it begins no
  send. It seals and sends no location. Then, under the same consent read, an
  Android wake carries on each leave this device asked for, claiming no
  foreground; on iOS a burst does (`LeaverBackstop` → `resume_leave_driven`
  with `foreground: false`). That
  carry-on makes the leave's next step, an admin's hand-over or step-down
  included, and ends a leave past its bound, only while permitted to send and
  not ended. Not permitted, it sends again at most what a relay was already
  sent; given no word on sending, or an ended token, it sends nothing. Each
  answers `ForegroundOnly` while a step is still to be asked of MDK. A leave
  whose copy here is marked removed ends whatever the hold may send.

  *Corrected 2026-08-03:* this bullet previously said the sweep takes a
  "process-global `WRITER_LOCK` via `try_acquire_background()`", yielding to any
  authoring writer. **No such symbol exists** in `haven-core/src` or
  `haven/rust_builder/src` — it was superseded at Dark Matter, and the
  description outlived it here and in
  `haven/lib/src/services/background_catchup_worker.dart`.

  The live mechanism is the Rule-14 `LiveSessionGuard`
  (`haven-core/src/nostr/mls/storage.rs`), and it behaves **oppositely**: it
  fails CLOSED rather than yielding. A background wake that races a live
  foreground/FGS session does not queue behind it and does not skip politely —
  its `CircleManagerFfi::new` throws and the wake accomplishes nothing. The
  fork-safety conclusion still holds (a wake can never author against a
  concurrent writer, because it cannot open the session at all), but the
  mechanism, the failure mode, and the operational consequence are all
  different from what was written.
- Background wakes run only while the user's durable background-sharing consent
  is set: the intent is re-checked at every wake (the Android worker's gate
  chain / the iOS `isEnabled()` predicate, and for the processing task
  `resumeConsented()`) and again inside
  `CatchupService.runCatchup(isBackgroundWake: true)` before any relay contact;
  a wake with consent off (or no identity) makes zero relay connections. The
  compile-time `backgroundCatchupEnabled` flag is additionally re-checked first
  on every Android wake, so a rolled-back build no-ops even a
  previously-registered task.
- After the user's Stop no Android wake connects (owner-directed 2026-12-12):
  WorkManager's worker factory (`CatchupStopGate`; the default initializer is
  removed, so no configuration without it can start WorkManager) declines
  every catch-up run whose stop verdict is not NONE — the user stopped
  Haven, or Haven cannot tell — by the documented throw from
  `createWorker`, before any Flutter engine, Dart or Rust starts, so the
  gates above never run; a latched verdict also cancels the task, and only a
  start of the sharing task re-registers it ("Android: resume after a reboot
  or an app update" below; guard 14r, lane leg C).
- A wake that races a logout is fail-closed: a set pending-MLS-wipe marker (or
  an unreadable one) declines the wake before any DB open, and the bootstrap
  loads the identity and bails on a missing one *before* opening `circles-v2.db`,
  so a post-logout wake cannot resurrect (or freshly create) a decryptable DB.

**iOS: a location relaunch resumes the user's own sharing (owner-directed
2026-11-26, OD-R1/OD-R3).** The wake handlers above share no location:
`HavenSLCHandler`, `HavenBGTaskHandler`, `catchup_service.dart` and
`ios_background_catchup.dart` seal and publish none. The sweep they start may
send a change of a circle, under the permission it is handed, as said above.
What changed is the
process iOS launches into the background that then receives a location event
(owner decision 2026-11-28, D4: any location event) — a significant change,
including the fix iOS delivers at once whenever significant-change monitoring
(re)starts, so a background-refresh or background-processing (BGTask) launch
with sharing on becomes one too, a visit (monitored only while
`resumeConsented()` holds, for the reason the region below shrinks only for
those users, and its coordinate and times never read), or leaving the
relaunch region centred on the last
fix (`relaunchRegionRadiusMeters`, 200 m, smaller than the earlier 500 m so a
terminated Haven needs less movement to come back — but only for a user
`resumeConsented()` holds for; everyone else keeps 500 m,
`receiveOnlyRegionRadiusMeters`, because for them a relaunch shares no location and
a smaller circle would only add relay contact, Rule 10). `AppDelegate` marks it
(`HavenLocationStreamHandler.launchedForLocation`, set once per process at the
first location delivery to `HavenSLCHandler` while no scene has entered the
foreground — never from `launchOptions`, which a scene-based app is not
reliably given — and cleared when a scene enters the foreground; a delivery
that lands on a user's cold launch before its scene does marks it until then),
tells Dart so (`locationLaunch` on `haven.app/ios_location_stream`, because
Dart may have read the flag before it was set and a process no scene connects
to is sent no lifecycle message), keeps the BGTask floor scheduled, and opens one
background task (`haven.launch.share`, `beginLaunchWindow`) that bridges the
catch-up sweep and the first publish; it ends at its expiry, when the session is
cancelled, or at the first foreground. MapShell's mount
(`ForegroundStartUpGate`) then decides what the first pause of that process
owes — reading the flag again at each `locationLaunch` until a lifecycle change
reaches the shell — whatever lifecycle state the shell mounted under and
whichever way that pause arrives: with background sharing on and the **current** background
disclosure accepted (`MapShell.launchMayResume`: the consent loaded, then
`backgroundResumeDisclosureAccepted`, then the roster awaited for at most
`kConsentArmBound`), the pause — taken by the shell itself when iOS dispatches
none — starts the native session background-capable
(`GeolocatorLocationService.startBackgroundLaunchSession`, its one start site
outside the foreground) and bursts at once over the burst plane of "iOS
background sharing: presence only at publish instants (P4)" below; otherwise it
starts nothing and the process shares no location. The native side refuses the
start, and every other start from the background, unless
`backgroundStartPermitted` holds: `launchedForLocation` AND Always
authorization AND `HavenBackgroundSessionHandler.resumeConsented()` (the
sharing preference, both disclosure flags, and the accepted version at least
`kBgDisclosureResumeVersion`, held equal to Dart's `kBackgroundDisclosureVersion`
by `check_ios_background_publish.sh` check 20). So a While-Using user is never
resumed (iOS does not relaunch one either), and an acceptance of the older
disclosure — which told the user a wake never sends — does not cover it: that
user is shown the updated disclosure once, only at a foreground, and "Not now"
keeps sharing while Haven runs and never resumes it by itself
(`INV-L-RESUME-NEEDS-CURRENT-DISCLOSURE`). Before the first unlock after a
restart, UserDefaults reads empty, so the predicate fails closed. The publish
input is a Best fix from Haven's own session: the backgrounded branch of
`getCurrentLocation` serves the cache or the native last Best fix, or — in a
location-launched process with a live background-capable session — waits at
most `kOneShotLocationTimeout` for that session's next fix
(`_awaitNextBackgroundFix`), and otherwise refuses; the plugin one-shot stays
unreachable from the background. A location seal is an application message,
not a commit: the burst runs the same receive-before-seal, holds and pause
teardown as any other, and Rule 13 is untouched. The three location wakes
(significant change, region exit, visit) share one Dart catch-up floor per
process — five minutes on the monotonic clock
(`catchupDue`), stamped only by a catch-up Dart answered, so a wake that found
Dart not ready and fell back to a BGTask is not counted — while the region
always re-centres. Only the launch's first pause starts a session: a later
significant-change, region or visit wake of a relaunched process that iOS has
suspended again opens no launch window, its handler runs the catch-up
sweep, and nothing here claims whether that wake publishes (M7 §6 item 2j). What a relay of the user's circles can now
see is this device's kind-445 after Haven was closed, at a time set by the
user's movement and by iOS — a background refresh or an idle-time processing
task included, with no movement —
rather than by the app being open — the owner's
decision, disclosed in the consent dialog and the settings intro. Whether iOS
relaunches an app the user force-quit, how long a session started from the
background keeps the process executable, and what a relaunch costs in battery
are device-only and DEFERRED (`docs/M7_BACKGROUND_SHARING.md` §6 items 2–2u;
the cost is ESTIMATED in `docs/POWER_EFFICIENCY_PLAN.md` §6.5a). On the
force-quit question, Apple documents nothing: Apple staff say a swipe-away
sets a flag that blocks background launches until the user opens the app
(developer forums thread 685525), that region monitoring relaunches the app
anyway, throttled to one launch per 3–5 minutes (thread 818908), and that a
`BGProcessingTask` can still run while a `BGAppRefreshTask` never does (thread
793189) — implementation details Apple says have changed and may change again.

**Android: resume after a reboot or an app update (owner-directed 2026-11-26,
OD-R2/OD-R3).** Haven's own `BootResumeReceiver` (not exported;
`BOOT_COMPLETED` and `MY_PACKAGE_REPLACED` only — no `LOCKED_BOOT_COMPLETED`,
since Haven's keys and databases live in credential-encrypted storage, and no
unprotected `QUICKBOOT_POWERON`) replaces the plugin's `RebootReceiver`, which
the manifest removes; `ForegroundTaskOptions` no longer sets `autoRunOnBoot` or
`autoRunOnMyPackageReplaced`. It reads, in process and sending nothing: the
sharing preference, the two disclosure flags and the accepted disclosure
version (`FlutterSharedPreferences`), the plugin's service status, whether a
Haven activity is started, and the live foreground and background location
grants; and the in-app language code, only to choose the notice's string
resources. `decideResume` (`ResumeRule.kt`) does nothing after the user's
Stop (below), while Haven is visible, while the service runs, after Haven
stopped it (the plugin status reads `API_STOP`: toggle off, identity deleted,
a refused system start) or with sharing off; posts the notice, and starts
nothing, where Haven cannot tell whether the user stopped it (below); starts
the service — the plugin's own `REBOOT` start — only when the CURRENT
background disclosure is accepted, a foreground location grant is held and,
on Android 11+, "Allow all the time" (`ACCESS_BACKGROUND_LOCATION`) is granted
(Android 10 needs only the foreground grant); and otherwise posts the
notification — fixed text from string resources (no name, count, circle or
time; lock-screen visibility SECRET; one id, so it never stacks) whose tap
opens Haven, which a start the OS refuses also falls back to. The background
permission is requested at runtime on Android 11+ only, after the background
disclosure carrying the "Allow all the time" step (`BackgroundLocation.kt`;
when Android no longer shows its page, Haven opens its app-details settings
page instead). The service's isolate re-applies the same rule
(`SystemStartGate`, `decideSystemResume`) to every start it did not get from
the UI — boot, update and `START_STICKY` restart — as the first thing its
`onStart` awaits, before the idle flag, Rust, the keyring or any session, and
stops without a notice when sharing is off or no identity is stored; so the
Android 11–13 sticky restart that would run with no location grant posts the
notice and stops. A started service then runs the same gates as any other
cycle before collecting a fix. The receiver, the rule and the notice log
nothing (`check_m7_native_wake_guards.sh` 14l). `RestartReceiver` stays
disabled. A `START_STICKY` restart after a kill is proven on a device only with
"Allow all the time" and the battery-optimisation exemption (the
`resume-stop` lane's leg K); without the exemption Android 12+ may
refuse it, and on 14+ without the background grant the plugin's start fails
before any Dart runs, posting no notice. `ResumeWatchdog`, WorkManager periodic
work at its 15-minute minimum with no constraint, armed at every start of the
sharing task, runs the same `decideResume` on the device for a service killed
with no restart. The notice is owed once for each cause — the disclosure, the
foreground grant, "Allow all the time", a refused start, and "cannot tell"
(below) — recorded in Haven's own `haven_resume_state` preferences
(`notice_causes`) only once a notice was posted (notifications enabled and
`notify` not refused; `ResumeState.claimNotice`, its one way out, 14s); a grant cause no longer
held when a resume run or Haven's activity reads the grants is forgotten, so
its return notifies again, and a task start keeps the grant causes still
held and drops the other two. Every task start records, in one commit, its
pid, wall-clock instant and boot (`Settings.Global.BOOT_COUNT`) and the keys
(pid and timestamp) of the package's exit records that already exist
(`getHistoricalProcessExitReasons(package, 0, 0)`), and clears both stop
latches and both shutdown proofs. **The user's stop is final**
(owner-directed 2026-12-11, and 2026-12-12: it holds at all times, and where
Haven cannot tell, it starts nothing). One verdict, `stopVerdict`
(`ResumeRule.kt`), read through `UserStop` by the boot and update runs, the
watchdog and the catch-up's worker factory alike, answers NONE, STOPPED or
UNKNOWN, in this order:

- a verdict an earlier run latched (`user_stopped`, `stop_unproven`) stands;
- no task recorded: NONE;
- a task from an earlier boot (both boot counts readable and different):
  Android writes exit records to disk up to 30 minutes late
  (`AppExitInfoTracker`), so a reboot can lose a Stop's. Only a proof that the
  task outlived its boot is NONE: `alive_at_shutdown`, written by
  `ShutdownProof` — a not-exported `ACTION_SHUTDOWN` receiver registered on
  the main looper at every task start, at `SYSTEM_HIGH_PRIORITY - 1`, that
  writes only for the start its own process recorded (a process the user
  stopped is dead and receives nothing) — or `ended_by_system_boot`, written
  when a run of that boot read a new exit record of the task's own pid for a
  reason that is not the user's. Without one, a persisted new
  `REASON_USER_REQUESTED` record is STOPPED and anything else UNKNOWN, both
  latched, on every SDK. Every bring-up of the service uses both proofs up —
  at `onEngineCreate`, in `BootResume.start` right after
  `startForegroundService` returns, and at the task start's record — so a
  Stop of a service that had not yet recorded its task is never taken for
  the old task's proof (14q);
- below Android 11 there is no exit record: NONE (the only Stop there, a
  force stop, leaves Haven in the stopped state, where nothing of it runs);
- an exit-record read that throws: UNKNOWN, not latched;
- a new `REASON_USER_REQUESTED` record (one whose key the start did not
  record; any process of the package, so a Stop before the task recorded
  itself counts): STOPPED — but Android 11–13 record an app update's kill the
  same way (AOSP `PackageFreezer`), so there only for a task started at or
  after the installed version's `PackageInfo.lastUpdateTime`, and UNKNOWN for
  an older one. Android 14+ records the installer's freeze kill as
  `REASON_PACKAGE_UPDATED`, but an update kills the app by whichever of two
  paths reaches it first, and the other, the force stop AOSP's
  `ActivityManagerService` makes on the system-only `PACKAGE_REMOVED`
  broadcast with `EXTRA_REPLACING`, is `REASON_USER_REQUESTED` (CI run
  51706723370, leg U1). From Android 14 a record whose `getDescription()` is
  exactly `[FORCE STOP] stop <package> due to pkg removed` (`isUpdateKill`,
  compared in memory in `UserStop.exits` and never kept, logged or put in any
  string Haven stores — Rule 15) is therefore not a Stop: no Stop a user makes
  writes that text (Task Manager's `[STOP APP] …`, a force stop's `… due to
  from pid N`, `[REMOVE TASK] …`, `[KILL BACKGROUND] …`), and a Stop record
  beside it still counts. An Archive on Android 15+ sends the same broadcast,
  keeps the record and keeps Haven's data and jobs (owner decision
  2026-12-25, option b): an update's record is written after its own
  install, an Archive's before the restore's, so such a record is the
  update's only when it is no older than the installed version's
  `lastUpdateTime`, or was at an earlier read, which remembers its key
  (`update_kills`, the `pid:timestamp` shape `known_exits` holds, only of
  records still new, dropped at the task start); any other is UNKNOWN,
  latched, ahead of a boot's proof;
- on Android 11–13, a task older than the installed version with no new
  record of its own pid: UNKNOWN (the update's own record is written
  asynchronously);
- otherwise NONE.

The first run that reads a latched verdict persists it on the main looper
(`UserStop.enforce`) and cancels the unique works `haven.background_catchup`
and `haven.resume_watchdog`. Whatever the verdict but NONE, nothing starts:
after STOPPED no run posts a notice; UNKNOWN posts the notice once, cause
UNKNOWN, from a boot or update run only (the watchdog may run while a boot
start is still coming up, so it posts nothing); the watchdog disarms on a
latched verdict and keeps its schedule after a read that failed; and the
catch-up is declined ("Scheduled background wakes (M7)" above). A latched
verdict holds until a task start — the user opening Haven — clears it, and
that start's Dart task re-registers the catch-up once the start gate lets it
run (14t). Residuals:

- an abrupt power loss, a crash, or a reboot that skips the framework's
  shutdown (a shell `reboot -p`, leg N) leaves no proof: sharing does not
  resume by itself, and the notice is posted once;
- no public API tells another app's `killBackgroundProcesses` of a cached
  Haven process, or an OEM swipe-kill reported as `REASON_USER_REQUESTED`,
  from a Stop, so either is honoured as one (the safe direction); on AOSP a
  swipe never kills a process that has a foreground service;
- a start an older version recorded, or one whose exit records could not be
  read then, has no recorded keys, so any record at or after its start
  instant counts as new, and one from an older version has no boot, so the
  same-boot rules apply — a one-time upgrade residual, ended by the next
  task start;
- an unreadable `BOOT_COUNT`, at the start or now, falls back to the
  same-boot rules, under which a reboot after a Stop whose record was not
  yet written can resume sharing;
- on a device whose exit-record read always fails, the watchdog never
  restarts sharing after a kill and an update never resumes it (the update
  run posts the notice once); Android's own sticky restart, which the Dart
  gate judges, is unaffected;
- Android 11–13 are proved by the JVM tables (`UserStopTest.kt`) and a guard
  pin that the device's real `Build.VERSION.SDK_INT` reaches the verdict
  (14r); no lane runs those API levels;
- the update's force-stop text is AOSP's (14, 15 and 16), which documents no
  stable format for `getDescription()`; a device that words it otherwise
  reads an update the broadcast's kill reaches first as a Stop, as before this
  rule (the safe direction), and the `[FORCE STOP] ` prefix the getter adds
  is verified from source only until a lane's U1 passes in that order, which
  the lane cannot choose (a replacing broadcast sent ahead of the install
  would be dated before it and read as an Archive's; a failing leg's
  `RESUME-LANE-STATE` names the kill that came first). No lane runs Android
  15 or 16;
- an update's kill first read only after a later update (a record the
  update's own run did not yet see, read by no run that remembered it before
  the next install) reads like an Archive's: UNKNOWN, the notice once,
  nothing started (the safe direction);
- an Archive whose delete freeze kills the app first is recorded
  `REASON_OTHER` (AOSP `DeletePackageHelper`), the task's non-user end, so
  the restore can resume sharing by itself — pre-existing, and not changed by
  this rule. Whether the restore delivers `MY_PACKAGE_REPLACED`, and whether
  Haven's installers offer unarchival at all, is unverified.

The watchdog sends nothing and logs nothing (14l, 14p). From the background
Android 12+ lets it start the service only with the battery-optimisation
exemption; without it the run posts the notice (a refused start), once until
the task next starts. It cancels itself once sharing is off, the status reads
`API_STOP` or a verdict is latched, and the opt-out's and identity deletion's
`Workmanager().cancelAll()` cancel it. On a device (the `resume` and
`resume-stop` lanes): leg WU, Task Manager's Stop and then an update starts nothing and
posts nothing; leg F, a force stop survives an update; leg S, a Stop and then
at once a normal restart, with no Haven run in between, latches a verdict
and starts nothing, with no notice after `user_stopped` and one after
`stop_unproven`; leg N, a sudden power-off starts nothing and posts one
notice; leg W, with the exemption and the network off, a forced watchdog run
latches the stop and starts nothing — no service, no notice, no Haven
activity, both jobs cancelled; leg W2, a normal restart after it starts
nothing, keeps the latch and schedules neither job again; leg C, a forced
catch-up run after a Stop is declined before any Dart, both jobs cancelled,
and the relay sees no new connection (leg K forces the same run while sharing
runs and requires the Dart worker's lines, so that absence can fail). After a force-stop nothing of Haven's
runs until the user opens it: a force stop removes the watchdog's job with
every other.

Per-wake relay connections here are short-lived (one sweep, then shutdown) —
this is the **no-foreground-service** background path (OS wakes that receive,
on Android carry a leave on, and make a commit only where permitted to send),
distinct from the live-sync engine's *standing* connection. That engine (the M6
live-sync engine, LIVE by default since M11) keeps its socket up in the
**foreground** and nowhere else. On **iOS** with background sharing on it no
longer holds one through the backgrounded period either — since the P4 power
phase it is PAUSED between publishes and each publish tick opens one bounded
burst, so between bursts it holds no standing REQ and no socket it asked for
(no relay of it retries and the pause ends a dial already in flight, so only a
dial asked for as the pause begins can bring one up, and the pause or the
radio-off watch cuts it — see "iOS background sharing: presence only at publish
instants (P4)" below); with
background sharing off the pause STOPS it, as Android's does. On **Android** it
holds none while backgrounded, in either toggle state: with
background sharing **ON** pausing the app stops the engine before handing the
MLS session to the foreground service (`MapShell._handOffMlsSession`; a pause
caused by Haven's own photo picker or crop editor stops the engine at once but
holds the session for up to 20 s first, publishing and receiving nothing, and
hands nothing over if the user is back inside that time — see the fourth
realized-gap term under "The no-gap invariant"), and the
service isolate never opens an engine socket of its own; with background sharing
**OFF** the pause path stops it through `MapShell._stopLiveSyncBounded()`
without releasing the Rule-14 guard, since no isolate reclaims the session in
that state. Both are selected by the one rule
`MapShell.shouldStopLiveSyncOnPause`. So on Android these short OS-wake sweeps and — with
sharing on — the service's own per-cycle poll are the whole of the backgrounded
receive path, and the engine socket no longer waits for the OS to freeze the
process. The publish client is a separate socket, closed on the same pause path
(`MapShell._shutdownPublishPool` →
`NostrRelayService.shutdown` → `RelayManager`, not the engine's
`build_engine_client`); since P1 it also carries no keepalive and sleeps between
publish bursts. (Symbols, not line numbers: every line
citation this paragraph used to carry had drifted by hundreds of lines.) The
engine's persistent-connection model is disclosed separately under
**"Persistent receive connection (live-sync engine)"** in the
relay-observable-metadata section below. Wake markers logged
for diagnostics are presence-only (fixed strings + bucketed counts) — never coordinates,
pubkeys, group ids, or event ids.

The iOS keychain accessibility tradeoff that lets a locked-but-unlocked-since-
boot device read the SQLCipher key during a background wake is documented under
*Database Encryption* above (owner-approved, `ThisDeviceOnly`, never synced).

### Test-Utils Feature

The `test-utils` feature enables keyring-free test storage. (For the MLS DB the
Dark Matter backend always encrypts: `CircleManager::new_unencrypted` opens a
temp SQLCipher DB under a fixed test passphrase — the "unencrypted" name is
historical API continuity; `circles-v2.db` test paths remain truly unencrypted.)
This feature:

- Is gated with `#[cfg(any(test, feature = "test-utils"))]`
- Produces a compile error if enabled in release builds
- Should NEVER be enabled in production
- Also builds `relay::scripted_relay`, the loopback relay the forged-event
  tests script, and with it the feature's one optional dependency
  (`tokio-tungstenite`, already in the graph through nostr-sdk's websocket
  transport)

### MLS Security

Haven implements the Marmot Protocol (v2, Dark Matter engine) for MLS over
Nostr. Key security properties:

1. **Key Separation**: MLS signing keys are separate from Nostr identity keys —
   formalized on-wire as the mandatory `marmot.member.account-identity-proof.v2`
   LeafNode app component (`0x8009`): a canonical kind-450 event signed by the
   identity key, binding identity pubkey ↔ MLS leaf signature key (see the rebroadcast
   threat note below)
2. **Ephemeral Keys**: Each group message uses a new keypair
3. **Forward Secrecy**: Provided by MLS epoch rotation
4. **Memory Safety**: Secrets use `Zeroizing<T>` for automatic memory clearing
5. **Single-session invariant (Rule 14) — a confidentiality control**: at most
   ONE live `AccountDeviceRuntime`, and so one `AccountDeviceSession`, per MLS
   DB file across all isolates and
   processes. The engine hydrates authoritative epoch state into memory at
   open; two live sessions diverge in-memory and risk **epoch/exporter-key
   reuse and forward-secrecy erosion** — a confidentiality loss, not merely DB
   corruption (`storage-sqlite` takes no OS-level file lock to save you).
   Enforced structurally: the only `AccountDeviceRuntime::open(` call site in
   the tree is `build_runtime` (`nostr/mls/open.rs`), reached at the open and
   when the session is opened anew in place, never two at once (guard test
   `single_account_device_session_construction_site`), and background catch-up
   reuses the one process-global session rather than opening a second one.
   A live-sync stop bounded beside a wedged holder returns, but the session
   — its manager, the engine and the `LiveSessionGuard` — is released only
   when the last task holding it ends, and that is not bounded from Haven: a
   task inside an engine call is never aborted, because MDK documents none
   of its calls as cancellation-safe, and one dropped between its store write
   and its in-memory update would part the engine's memory from its store —
   the divergence this invariant exists to prevent. The relay calls such a
   task can wait on the network for are bounded; the rest take only the
   pool's own locks, and an engine call ends with its database work. Until
   the hold ends, `LiveSessionGuard::acquire` refuses a second session on the
   same file (`SessionBusy`) and the stop answers `TimedOut`
   (`a_bounded_stop_beside_a_wedged_holder_leaves_no_second_session_and_no_confirm`,
   `a_stop_beside_a_wedged_holder_leaves_no_foreground_standing`).
   On Android the UI isolate and the foreground service's isolate each open a
   session of their own, never both at once, and the session moves between
   them by release, never by sharing a handle. The pause releases the UI's
   before it tells the service (`MapShell._handOffMlsSession`). The service
   gives its own back when asked by the resumed signal, which the UI sends
   only behind an awaited foreground-ownership stamp: at a resume, and from
   an open that found the session held (`requestSessionHandover`,
   `SessionYield`). It then waits for the cycle in flight, bounded by
   `kBackgroundTeardownDrainBudget` — and keeps the manager a cycle that
   outlasts the bound is still using — waits for every other driver entry
   unbounded (Rule 13), re-reads the stamp strictly (never written, cleared,
   stale or from the future all read as no foreground, so a paused app's
   maintenance tick takes nothing from the service that owns publishing),
   and only then disposes its manager, with nothing in flight and nothing
   awaited in between. It uses none of the stop's one-way latches and lives
   on: its openers refuse while the stamp is fresh, and the next cycle it
   owns opens a session again. The UI waits on the registry's own release
   (`wait_for_session_release`, which replaced a 250 ms poll of
   `is_session_live`) for up to `sessionYieldTimeout` (5 s) and only then
   stops the service and waits up to `handoverTimeout` (20 s), as before; an
   app that leaves meanwhile sends no request and stops nothing. Neither
   isolate is trusted for the invariant itself: every open on either side
   goes through `LiveSessionGuard::acquire`, which refuses the second
   session whatever the two believe. iOS has no second isolate and builds no
   request (`BackgroundLocationManager.sessionYield`). Proved over one fake
   registry that refuses a second holder
   (`haven/test/services/background_session_hand_back_test.dart`,
   `mls_session_handover_test.dart`); the timing across two real isolates is
   a device's to show.
6. **A circle is joined only by the user's accept — a confidentiality
   control**: the engine joins any Welcome it ingests, and a joined circle
   receives the user's location. Two independent layers keep a relay from
   joining the user to a group of its choosing. Group-traffic intake on every
   plane (catch-up, poll/decrypt, live, burst) admits kind 445 alone, so a
   gift wrap slipped into a page is refused before the engine
   (`nostr::mls::screen_before_auth`); a Welcome enters only through
   `accept_welcome`. And the invitation the user accepts is recorded first in
   an accept-intent ledger (`accept_intents` in `circles-v2.db`: the gift-wrap
   id and the raw key of the inviter the invitation showed, never logged,
   cleared in the transaction that commits the circle); a join the engine
   hands back without a matching intent is acknowledged and kept hidden, never
   made a circle (`CircleManager::record_unrecorded_join`), which also keeps a
   circle the user left from coming back. The consent is to that inviter, the
   NIP-59 seal author: a join whose MLS-authenticated welcomer (MDK's
   `GroupJoined.welcomer`, the GroupInfo signer's leaf) is another key is
   undone wherever it is first seen — at the accept, at an accept repeated
   after one that died, at the next open — by forgetting the group, resolving
   the invitation as a decline and answering `NeedsNewInvite`; a circle row
   the join replaced a removed or unrecoverable copy under goes as at a leave
   (`left_circle_e2e::{welcomer_mismatch_forgets_group,
   a_welcomer_mismatch_over_a_removed_copy_ends_its_circle}`). Only an admin of the
   group, or someone it hands its Welcome to, can cause such a join. The
   `KeyPackage` that Welcome consumed stays consumed: MDK names a Welcome's
   author only by joining it. A Welcome that would replace this device's
   still-active copy of its circle (a removal it never saw, or a fork) is
   joined only on the user's press, given to the offer as it was shown:
   `CircleManager::rejoin_offers_for_invitation` shows MDK's offer with its
   local-branch token, and `confirm_group_rejoin` hands that token back for
   MDK to re-check inside the replacement's own transaction, so a branch that
   moved meanwhile changes nothing and the user is asked again. An offer
   whose author is not the inviter shown, or one for a circle this device has
   asked to leave or whose leave MDK still holds a request for (the join would
   carry that request into the new branch; tracker T-REJOIN-LEAVE), is
   declined with its invitation; a declined offer is never offered again, and
   Haven never calls MDK's automatic `retry_rejoins_after_trusted_removal`
   (`left_circle_e2e::{replacement_welcome_requires_explicit_consent,
   a_declined_rejoin_is_never_offered_again,
   a_rejoin_offer_for_a_circle_being_left_is_declined,
   a_rejoin_offer_whose_author_is_not_the_inviter_is_declined,
   a_consent_the_local_branch_moved_under_is_refused_with_nothing_changed}`).
   Pinned by
   `catchup_sweep_e2e::a_welcome_a_relay_slips_into_a_catchup_page_joins_nothing`,
   `application_output_ack_e2e::{a_join_nobody_accepted_is_acknowledged_and_kept_hidden,
   a_welcome_handed_to_the_poll_plane_joins_nothing,
   a_welcome_delivered_on_the_live_plane_joins_nothing,
   a_left_circle_whose_join_is_handed_back_stays_gone}` and the FFI test
   `an_injected_welcome_through_the_ffi_decrypt_joins_nothing_via_real_ffi`.

#### Identity-proof rebroadcast (kind 450) — irreducible, by design (F12)

Every MLS leaf Haven produces embeds the `marmot.member.account-identity-proof.v2`
app component (`0x8009`): a canonical kind-450 Nostr event (`created_at` = signing
time) Schnorr-signed by
the user's Nostr **identity** key, binding the identity pubkey to the MLS leaf
signature key. Haven never publishes this event to relays — but **any co-member
can extract the proof from the ratchet tree and rebroadcast it**, publicly and
verifiably binding the user's Nostr pubkey to MLS participation. This is
irreducible: co-members necessarily see the credential to validate the group,
and the proof is self-authenticating wherever it lands. Accepted; it discloses
only *that* the pubkey participates in Marmot MLS, and when that leaf was
signed — never message content,
group membership sets, or location data.

#### Convergence-buffer flooding (upstream #757 — closed, not fixed)

The Dark Matter engine persists out-of-order / future-epoch inbound messages in
a durable stored-convergence buffer that currently has **no per-group cap and
no eviction API**. A malicious co-member can flood a group with future-epoch
messages and grow the on-device `session-v2.sqlite` without bound. Haven mitigates
at intake with rate-limit-plus-backpressure (Security Rule 12 — never a silent
drop, because future-epoch catch-up after an offline period is legitimate
backlog), but an intake cap only throttles: once a message is ingested the
engine owns its durable storage, so Haven **cannot bound engine storage**.
Upstream closed #757 as not planned on 2026-10-01 with no fix, so the gap is
unchanged at v0.24.0 and this stays an accepted insider-threat storage-DoS
exposure.

#### A catch-up window the pager cannot finish (NIP-77)

The catch-up pager holds a circle's cursor whenever its chase cannot prove the
window drained: a spent page budget, an unfinished read, the deadline, or a
same-second page that no `until` steps below (C10 in
`docs/BACKGROUND_SHARING_FAILURE_ANALYSIS.md`). Since R4 a sweep also
reconciles each circle's window over NIP-77 after its pager passes
(`haven-core/src/relay/negentropy.rs`). A window the pager could not finish
completes (`reconciled_window`, `haven-core/src/relay/catchup.rs`) only when
every relay of the routing answered a pass covering it whole — not refused,
not failed, not saturated at 16 384 ids — and every id that relay reported and
the device lacked was taken in, or was judged final for that route: refused by
the screen before authentication, asked of the relay that reported it and
left out of an `EOSE`-ended answer that served none of the ids asked, or
dropped by the pool's expiry screen. An answer that served some of its ids and
not all may have been cut at the relay's own cap, so the rest are asked of that
relay again, inside the same route's deadline, until one serves none; each ask
is a strict subset of the last. A routing with any relay that does not speak NIP-77 keeps the pager's rule, so a
window that cannot drain stays held and is never claimed (T-NIP77-FALLBACK).
What a pass fetches goes in through the ordinary stored-batch path: ordered
(`order_for_ingest`, below), its current-epoch commits held until they are
taken in (`SendHeld::StoredInput`), and an object answered `ResourceRefused`
never counted as resolved. Judging a screen-refused id final rests on Rule 16:
`verify()` binds the id to the bytes (see "Relay events are verified by Haven
before anything acts on them").

#### Ingest order: a commit never ahead of the proposal it commits

MDK drops for good a commit it takes in before the proposal it commits, and
keeps the commit's transport id as processed, so no redelivery brings it back
(`docs/MDK_UPSTREAM_TRACKER.md` T-COMMIT-BEFORE-PROPOSAL). A member catching
up after a `SelfRemove` is handed exactly that by a relay serving newest
first, a same-second pair whose ids tie-break the wrong way, a leaver whose
clock runs ahead of the committer's, or a page cut between the two. The
member then stays on the old epoch with the eviction due, makes a rival of its
own, and the circle can split for good. So every receive plane orders each
stored batch before the engine sees it (`nostr::mls::order_for_ingest`):
ascending `(created_at, id)`, then every proposal at the circle's current
epoch moved, stably, to the front.

- **What the ordering reads.** It reads the exporter through the live
  session's read guard (one session, Rule 14), with the fixed label (Rule 11).
  The guard is dropped before any peel. The secret moves, without a copy, into
  a snapshot that is dropped before the first ingest (Rule 7). Each event is
  peeled with the preview peeler, and only `(kind, source_epoch)` is read off
  the MLS framing before the inner bytes are dropped. That framing is the
  cleartext handshake the engine peels anyway; no location plaintext is
  involved.
- **What it costs.** One ChaCha20-Poly1305 open per event and no extra REQ.
- **Failure handling.** If the exporter cannot be read, or the ordering
  panics, the batch keeps the order it came in. An event whose own peel or
  parse fails is treated as neither proposal nor commit and keeps its sorted
  place. Nothing is dropped, nothing errs, and nothing is logged, counts
  included (Rule 15).
- **Forged or junk events.** A relay holds no exporter, so what it forges
  keeps its place. A member can make an event look like a proposal, which
  only moves it earlier.
- **Catch-up pager.** It orders each page. A page the chase goes on past
  holds its current-epoch commits until a later page that brought something
  is ingested, and releases them at the chase's end. At every halt (page
  budget, an unfinished read, the deadline) a held commit is recorded as
  deferred instead: it holds the cursor, and the next sweep fetches it again
  (`a_held_eviction_a_halted_chase_never_paged_past_is_deferred_to_the_next_sweep`).
- **No location is sealed past a held commit (Rule 10).** Such a commit may
  remove a member, who would read what this device seals at the epoch before
  it. So while a circle holds a fetched current-epoch commit it has not taken
  in, the seal is deferred, typed, as stored input still owed to the
  circle (`SendHeld::StoredInput`), and nothing is dropped
  (`ReceiveState::holds_unread_input`). Two holds feed it:
  - *The pager's*, by event id: a commit is held from the moment its page
    holds it back — not only at a halt, so a seal racing the chase's next
    page is held too — until an ingest on any plane takes that event in,
    with any answer but a want of room (processed, rejected by the protocol,
    invalidated, buffered or retained), so a commit the engine rejects never
    holds sharing back; MDK's `ResourceRefused`, its want of room, is not
    such an answer and leaves the hold standing. Or until the engine's record
    shows one already did, read at every seal and every recovery read: a
    hold set after another plane's ingest took the commit in, or a commit
    MDK replays when this device's pending commit resolves, waits on no
    refetch, which could only answer `Duplicate`. MDK writes that record
    when it admits a commit to convergence, before a verdict, so recorded is
    not applied: a commit still unresolved holds the circle through the
    engine's own record of unresolved input (`has_pending_convergence_inputs`),
    not through this hold. A commit
    buffered raw behind this device's own pending commit (until its
    resolution replays it), refused for want of room, or deferred unpeeled
    has no record and stays held. No pass that completes without it ends
    the hold, and a join of the group anew — a Welcome accepted over a
    removed copy, or a replacement offer consented to — ends every hold of
    the copy it replaced. While the cursor is held below a deferred commit
    every sweep fetches it again, and the live plane's REQ from the cursor
    asks for it too. A relay that served it and then withholds it from every
    plane keeps the hold — fail closed, never silent: every seal answers
    `SendHeld::StoredInput` and the circle's recovery read names
    `StoredInput` — until it is taken in or the process restarts (the hold
    is in memory, and nothing fetched survives a restart); no time ends it.
  - *The live plane's*: whatever a REQ holds of its stored replay, counted
    under the lock its flush releases under, until it is taken in — at an
    endpoint's `EOSE` or `CLOSED`, when the plane itself closes the REQ (its
    circle's subscription dropped, or moved to other relays) or its live
    subscribe fails, when a REQ is issued with no relay left in its
    coverage, a pause, the release of a relay silent past `EOSE_WAIT` (the
    foreground's own timer, a burst's wait, a health tick), a narrowing that
    completes the REQ's coverage, the worker's exit, or the count or byte
    cap. A relay left out of
    its REQ's coverage — not connected, or refusing, when the REQ went out,
    its debt recorded — sends no stored replay at all: what it sends is
    taken in as it comes, and never holds a seal.

  This covers the foreground's seal too: it does not wait for an `EOSE` the
  way a burst does
  (`no_location_is_sealed_while_a_halted_chase_holds_a_fetched_commit`,
  `a_seal_racing_the_next_page_of_a_chase_is_held`,
  `a_pass_that_completes_without_the_held_commit_never_ends_the_hold`,
  `a_held_commit_the_live_plane_takes_in_ends_the_hold`,
  `a_held_commit_a_plain_ingest_takes_in_ends_the_hold`,
  `a_hold_set_after_another_plane_took_the_commit_in_never_holds_the_circle`,
  `a_commit_buffered_behind_a_pending_commit_and_held_again_is_released_by_either_resolution`,
  `a_held_commit_no_ingest_took_in_still_holds_every_seal_and_recovery_read`,
  `a_held_commit_is_read_as_stored_input_by_the_circles_recovery`,
  `no_location_is_sealed_while_a_live_req_holds_its_stored_replay`,
  `session::tests::a_relay_left_out_of_coverage_sends_no_stored_replay`).
- **A parked convergence pass is tried again in front of the user.** A circle
  whose convergence pass MDK parked after repeated failures stays held
  (`SendHeld::StoredInput`) until the pass is tried again. Haven asks MDK for
  one more attempt (`Receive::retry_parked_pass`) when the live session comes
  to the foreground, once per entry, in that entry's first full drive; in
  each foreground drive the health tick makes; and at the user's Repair of
  that circle. Each circle is granted its attempt immediately before its own
  advance, so a fault that has cleared no longer holds its locations, and a
  circle whose turn never came, or whose advance is not made, stays parked.
  An attempt that fails parks the pass again at once, its failure count kept,
  and the circle stays held for the same cause; later drives of the same
  entry ask nothing. No attempt is granted to a circle whose advance would
  not be made: one that owes an unsent removal, or one being left with no
  route of its own. No background plane asks for the attempt, and an entry
  paused before or during its drive leaves none behind for the circles it
  did not reach: a device that shares only in the background stays held
  until Haven is next opened. With live sync compiled out there is no
  attempt at the entry, only the health tick's and Repair's. Residual: MDK
  keeps a granted attempt until it is made, so if MDK errors before it
  reaches the pass, or the process dies between the grant and the attempt, a
  background wake can make that one attempt; it settles only input already
  stored, and a background hold not permitted to send still holds every
  commit
  (`a_foreground_entry_ends_the_hold_of_a_parked_pass_whose_fault_has_cleared`,
  `a_repair_ends_the_hold_of_a_parked_pass_whose_fault_has_cleared`,
  `a_parked_pass_that_still_fails_gets_one_attempt_and_parks_again`,
  `each_foreground_entry_asks_for_one_attempt_at_a_parked_pass`,
  `a_parked_pass_whose_turn_never_came_waits_for_the_next_entry`,
  `a_parked_pass_whose_circle_is_not_advanced_stays_parked`,
  `a_foreground_entry_leaves_an_unrouted_leaves_pass_parked`,
  `a_repair_leaves_an_unrouted_leaves_pass_parked`,
  `an_entry_paused_before_its_drive_leaves_no_retry_behind`,
  `no_background_plane_retries_a_parked_pass`).
- **Refetch by id.** It orders what each REQ brings back.
- **Live plane.** It holds what each REQ's endpoints send ahead of their end
  of stored events, whether the session's open, a re-issue or a live
  subscribe or move issued it, and takes the REQ's batch in, ordered, at any
  endpoint's `EOSE` or `CLOSED`, at a narrowing that completes the REQ's
  coverage, when it is issued with no relay left in its coverage, and when
  the plane itself closes the REQ or its live subscribe fails, once the
  REQ's route and delivery windows are forgotten, so nothing more is held
  for it. With no relay left, at a close and at a failed subscribe it
  redeems no end of stored events: no cursor moves and no relay's floor is
  released. It takes in every REQ's batch at a pause, when a relay
  silent past `EOSE_WAIT` is released (and once more after the release, for
  what arrived while the first flush ran), at the worker's exit, and when
  `WORKER_QUEUE_CAP` events, or `STORED_REPLAY_BYTE_CAP` (8 MiB) of their
  content, are held. That is always before the cursor
  anchor, before the settle a burst waits on, and before the pause ack, so
  Rule 12 holds: nothing is dropped, and no claim gets ahead of what was
  applied. What arrives after an endpoint's `EOSE`, or after its release, is
  taken in as it comes. A background burst rides the same worker. The first
  `EOSE` keeps today's latency, and the release runs before the burst seals,
  so a removal the burst received is applied before its location is
  encrypted (Rule 10;
  `a_removal_a_fast_relay_serves_is_applied_at_its_eose_while_a_slow_relay_stalls`,
  `a_removal_a_relay_serves_before_it_stalls_is_applied_before_the_burst_seals`).
- **Tests.** `haven-core/tests/commit_before_proposal_e2e.rs` covers every
  plane, the fail-open arms, and the four Rule 10 cases. The worker's pause,
  `CLOSED`, count and byte flushes are covered by
  `relay::live_sync::supervisor::stored_replay_tests`.
  `haven-core/tests/closed_req_stored_replay_e2e.rs` covers a REQ issued
  while the session is live, a move, the close, and a REQ no relay is left
  to answer; `relay::live_sync::session::tests` covers an event read during
  a close and a live subscribe that fails. The second flush after
  a release has no deterministic test: it closes an interleaving of the
  worker's hold with the first flush's lock.

**Residuals.**

- A proposal that reaches the live plane only after its REQ's batch was taken
  in, from a slower relay after another relay's `EOSE`, or after the plane
  closed the REQ or issued it with no relay left in its coverage — or from a
  relay that chooses to serve the commit without the proposal before its own
  `EOSE` — is not ordered with its commit.
- A live REQ carries no `limit`, so a relay's own default clamp can cut its
  stored replay between a proposal and its commit; a member can engineer the
  cut with same-second junk. The commit is then taken in alone, as above.
- A pair at a future epoch cannot be classified before that epoch arrives. MDK
  retries such deferred rows in insertion order.
- In a hold that may send — the foreground's, or a background one permitted
  to — this device's own auto-commit for the proposal
  can fall due before the commit is taken in. Convergence settles
  the rivals, as it does for real-time arrivals.

#### Publish resolution: what the engine replays, and what Haven owes it

Rule 12's "never silently drop legitimate backlog" has a second edge, and it is
not on the intake side. Between staging a commit and resolving it the engine
BUFFERS everything that arrives for that group, and both resolutions — the
runtime's confirm and its rollback — end in the engine's replay. That
replay hands each delivery out **once in a process**: the engine marks the
content row processed in the same breath, so a redelivery from a relay answers
`Duplicate`. In the same transaction it keeps the delivery until Haven
acknowledges it, and hands every unacknowledged one out again at the next open.
Haven acknowledges only once its own record has committed
(`nostr::mls::acknowledge_outputs`; the open's recovery is
`CircleManager::recover_owed_outputs`;
`an_output_whose_row_was_not_written_is_handed_back_at_the_next_open`). Haven
therefore persists inside the call, before the resolution returns, so a peer's
position does not wait for the next open, and keys the write off each event's
own group id because the engine's buffers are process-global and one batch can
span circles. The same replay carries the next eviction in a leave cascade and
the local user's own re-proposed leave, so a commit or proposal in it is
recorded and driven, never dropped. A confirm that fails transiently is
asked again by the runtime in the same call, four attempts in all, and is never
a rollback; what the failed call had already emitted is drained and folded in
the same hold, the resync a commit cleared at an open calls for included
(`fold_surfaces_pending_commit_recovered_as_group_update`). Contract and evidence:
`MARMOT_PROTOCOL_KNOWLEDGE.md`, "What a resolved publish hands back".

**Accepted residuals.** Each is stated where the code makes it, and none is
optional to record:

- **A sender-declared `timestamp` is still not bounded from above; only its
  RANK is.** Nothing constrains the instant a peer stamps inside the ciphertext,
  and Haven deliberately keeps it verbatim — clamping what is stored would
  discard an honest, legitimately clock-skewed peer's own data (**owner
  decision**). What changed is the newer-wins guard it used to drive. A fix now
  ranks by `min(timestamp, updated_at)` — the sender's reading bounded above by
  the instant THIS device received it, ties breaking on the raw `timestamp` —
  in the `last_known_locations` upsert (`circle/storage.rs`) and, identically,
  in the Flutter in-memory cache; the two must agree, or the next hydration
  moves the marker to a fix one layer rejected. The cache asks that in two
  shapes: an ARRIVING fix against a cached row uses `MemberLocation.outranks`,
  the `WHERE` clause's mirror, while two rows that have BOTH already been
  ranked — the hydration case — use `MemberLocation.isFresherThan` and compare
  recorded ranks. The distinction is load-bearing: raising a stored
  future-dated row's ceiling to the other row's later receipt at hydration ties
  the two and lets the inflated reading win the tie-break, handing the pin
  straight back.
  The ceiling is monotonic per row (`max` of the two receipt instants) because
  the RECEIVER's clock can step back too, and a ceiling taken from the arriving
  fix alone would then discard the peer's whole stream until it recovered —
  permanently, since the engine delivers each message once in a process, and
  again only while Haven has not recorded it.
  So what **now holds**: an hour-ahead fix ranks at its ARRIVAL, so a fast or
  hostile clock can no longer pin a marker for the length of its skew.
  Ranking by arrival ALONE would have been wrong the other way — the
  convergence replay delivers genuinely old fixes late, and one would overwrite
  a fresher live row — which is why the sender's reading still decides whenever
  it is in the past. Each of the rule's three elements — the ceiling, the
  sender's reading, and the ceiling's monotonicity — has a mutation that the
  other two pins survive:
  `last_known_upsert_takes_an_honest_fix_after_a_future_dated_one`,
  `last_known_upsert_ignores_a_replayed_old_fix_received_later` and
  `last_known_upsert_survives_a_receiver_clock_stepping_backwards`.
  What does **NOT** hold, and the list is not closed:
  - The pin is bounded by a DELIVERY LATENCY, not by nothing. A fix only
    outranks the poisoned one if it was CAPTURED after the poisoned one
    ARRIVED, so the poisoned position holds for however long that round trip
    took: up to a fetch interval in poll mode, and after a replay, however
    late the replay was. For a one-off future-dated fix it is therefore not
    "the peer's next fix" that displaces it but the first fix captured after
    that arrival. (Sub-second resolution would not change this; `updated_at`
    being second-resolution only affects the same-second tie, which the
    `timestamp` tie-break already resolves in the peer's favour.)
  - A skewed peer's own marker can move BACKWARDS by up to the skew. Once the
    future-dated row's rank is pulled down to its arrival, ANY later-arriving
    fix from that peer with a `timestamp` between that arrival and the inflated
    reading displaces it — including a genuinely older one. This is inherent to
    the owner's decision: once a sender's claim is untrusted there is no
    trustworthy order between it and that sender's other claims.
  - Under a backward step of the RECEIVER's clock the surviving row is
    order-dependent: A(ts 100, received 100) then B(ts 110, received 50) ends
    on B, while B then A ends on A. Bounded by the size of the step and
    self-healing once the clock passes the stored receipt again, and the cache
    and the store stay in agreement throughout — they evaluate the same rule on
    the same pair — so what varies is which of two near-contemporaneous fixes
    is shown, never whether the two layers hold different ones.
  - A skewed peer's own marker still reads as freshly seen for as long as their
    clock leads, because the display buckets a negative age into the same
    untagged bucket as a fresh fix (`kMemberAgePillThreshold`,
    `widgets/map/member_marker.dart`) rather than rendering a wall-clock
    reading of somebody else's device as "-59m".
  - Sender-controlled RETENTION is not bounded at all: `expires_at` /
    `purge_after` derive from the same unbounded `timestamp`, so a future-dated
    fix lingers in the cache and the store longer than an honest one.

  Do not describe the rank bound as a defence against any of these.
- **A queued invite released by a later hold keeps its Welcomes.** The runtime
  records the commit and its Welcomes' delivery in the hold that makes it,
  pinned by
  `released_intent_e2e::a_queued_invite_released_by_the_deferred_send_repair_keeps_its_welcome_obligation`.
- **A drive is bounded by its wake's budget, not by a step count.** A record it
  cannot see through is not begun and stays stored, staged and unattempted
  (`receive_ladder_e2e::a_drive_stops_at_its_budget_and_every_record_it_did_not_reach_stands`).
- **The cursor stays pinned behind the row the replay does not retire.** An
  MDK-side residual, recorded in `MARMOT_PROTOCOL_KNOWLEDGE.md` beside #757.

### Post-Compromise Security window from polling cadence

Since M11 (live-sync enabled by default) Haven holds a **persistent foreground
receive connection**: evolution events (kind:445 Commits and Proposals) arrive
over a live subscription in **sub-second** time rather than on a poll timer, so
the evolution-receive term of the window below collapses to the publish term
alone (`T_pcs ≈ δ_max`). The figures in this section describe the
**retained short-poll fallback** (`liveSyncEnabled = false`, the ≥1-release
rollback path; see `docs/M11_ROLLOUT.md` §8 and
`haven/lib/src/pages/map_shell.dart`), where evolution events (kind:445 Commits
and Proposals) are polled on a 60-second timer with a 55-second overlap guard.
The publish term is the same on both paths — coalescing is in the scheduler, not
in the receive plane. A remaining member's publishes into one circle arrive on
the jittered cadence documented above (uniform on `[72, 168] s`) **plus the
burst-position differential** since `PUB-COALESCE`: one coalesced burst
publishes every eligible circle, so a circle that leads one burst and trails the
next waits up to one `kPublishStaggerMaxSpread` (30 s) longer. That is the
no-gap invariant's `δ_max = 198 s` for a roster of at most `kMaxCirclesPerBurst`
(11) circles, and it would grow with the deferral past that (the service-period
figures under "The no-gap invariant" — 366 s scheduled worst at N ≤ 22). Since
`kMaxCirclesPerAccount` (10) bounds the roster below the burst cap, the 198 s
figure is the actual worst case rather than a case among several.

Consequence: after an admin issues a removal Commit, a removed member
can still derive the decryption keys for the **outgoing epoch** until
at least one remaining member processes the Commit and publishes a new
location under the new epoch. The worst-case window is approximately:

```
T_pcs ≈ T_evolution_poll + δ_max ≈ 60 s + 198 s ≈ 258 s     (N ≤ 11 circles)
```

The `168 s` this term used to carry was the publish-interval ceiling alone,
which stopped being the worst case at `PUB-COALESCE`. Past eleven circles the
deferral would push it further, in the same steps the no-gap invariant
enumerates — a roster the account bound refuses, so `258 s` is the worst case
and not a rung.
Typical case is closer to `T_evolution_poll/2 + T_publish_jitter_mean +
E[burst offset] ≈ 30 s + 120 s + a few seconds ≈ 150 s` — the burst offset is a
mean of ≈ 2.5–5.5 s per intervening gap, so it moves the typical figure by
seconds and the worst case by the whole spread.

During this window a removed member who continues to receive kind:445 events
(e.g., from a relay they already know) can decrypt locations published before
the remaining member's epoch transition lands.

What this provides (mitigations in place):

- The removed member loses access on the next epoch transition,
  bounded by `T_pcs` above — they cannot decrypt indefinitely.
- As of M5, periodic self-update is disabled, so a group with NO
  membership change does not re-key on a timer. See "Self-update: post-join
  performed, periodic disabled (M5)" below for the accepted forward-secrecy
  deviation.

What live-sync now provides (M11), inverting the prior limitation:

- **Sub-second post-removal cutoff (foreground).** With the persistent
  subscription Haven now holds in the foreground, the receive term of `T_pcs`
  tightens to seconds — a removed member's stale-epoch access ends as soon as a
  remaining member's post-removal location lands, not up to a poll interval
  later. The classic mobile-WebSocket trade (cellular NAT / iOS suspension /
  Android Doze silently break long-lived sockets; sustained foreground service
  on Android) is accepted and mitigated: the M7 catch-up sweeps + the persisted
  receive cursor make both the flag-off fallback and the backgrounded case
  **lossless** (eventual-on-next-foreground, nothing dropped), and on iOS with
  background sharing on the backgrounded receive term is one bounded burst per
  publish tick rather than a held socket, so the receive term there is the
  publish cadence (72-168 s) plus the burst, not sub-second, and Haven
  deliberately takes **no** APNs/FCM third-party push (M9 deferred). The
  `T_pcs` figures above are the retained-fallback bound.

Mitigation options not currently applied:

- Tightening the evolution poll interval from 60 s to e.g. 30 s halves
  the polling component of `T_pcs`. This is a security-meaningful but
  product-level trade-off (network-frequency vs PCS window).
- Event-driven boost: after the local user issues a removal Commit,
  poll evolution at a tighter cadence (e.g. 10–15 s) for a short window
  to confirm propagation before considering the removal effective.

### KeyPackage consumption race from invitation polling cadence

Since M11 (live-sync enabled by default) Welcome events (gift-wrapped
kind:1059 wrapping kind:444) arrive over the inbox `#p` live subscription, so
foreground invitation discovery is **live** (no periodic-arrival pattern; the
presence signal is the socket, not a poll). Two bounds on that, both landed
since: the 7-day gift-wrap lookback is now the **cold-start** window only — every
REQ made against a persisted cursor asks for `INBOX_RESUBSCRIBE_LOOKBACK_SECS`
(4 days: a Welcome is sent again until 95 hours after its wrap's `created_at`,
an hour inside this window, and NIP-59 only ever subtracts from that instant) —
and backgrounded on **iOS** the inbox REQ rides every `INBOX_BURSTS_PER_REQ`-th
publish burst rather than a held socket, so an invitation is picked up at a
publish instant. An account with nothing publish-eligible has no publish
instants, so its invitations arrive on the next foreground; both are stated under
"iOS background sharing: presence only at publish instants (P4)" below. The 2-minute figure below is the **retained short-poll fallback**
(`liveSyncEnabled = false`): there, Welcome events are polled on a
foreground timer jittered uniformly over `[90, 150] s` (2 minutes nominal) — from the inbox list only (`inboxRelaysProvider`: the stored
list kind 10050 is built from, or the compile-time seed while seeding has
failed), over the engine's cold-start window, 7 days
(`INBOX_GIFTWRAP_LOOKBACK_SECS`, read through the bridge: a device with no
stored cursor cannot know how long it was gone, so it pays for the widest
replay once; a wider `since` on
the same REQ, asking each inbox relay for more stored wraps, and no new REQ),
each relay read on a connection of its own that answers its NIP-42 challenge
("The identity's NIP-42 connections") — the resume hook in `map_shell.dart` performs an immediate
fetch on app foregrounding, and background polling is not active on either
platform — invitation discovery is foreground- or resume-driven only.

MIP-00 single-consumption KeyPackages (without the `last_resort`
extension) admit a race where two inviters consume the same KeyPackage
before the invitee can rotate. The post-Welcome rotation in MIP-02 is
designed to close this window; longer invitation polling enlarges it
proportionally because the invitee's rotation lags processing of the
Welcome.

Fallback foreground worst-case (`liveSyncEnabled = false`): ~2.5 minutes between
Welcome publish and local rotation if the user is foregrounded but not actively
resuming; cold-start latency is bounded by the resume hook (sub-30 s). Under
live-sync the Welcome is delivered live, so this consumed-KeyPackage window
shrinks to delivery + processing latency (seconds).

Mitigation and residual (M5):

- Haven makes the post-join self-update MDK records at every join (see
  "Self-update: post-join performed, periodic disabled (M5)" below), which
  rotates the joiner's Welcome-derived leaf once the circle is caught up and
  quiet; it does not run on a timer. The forward mitigation — `last_resort` KeyPackages, which are
  not single-consumption — **landed at the Dark Matter cutover**: every
  KeyPackage Haven now mints is marked `last_resort`, so a welcome consuming
  it no longer deletes its private material and the consumed-KeyPackage race
  above is structurally closed (the described residual is historical for
  pre-cutover clients).

### KeyPackage private material: where it lives and when it is deleted

A KeyPackage's private half lives in the encrypted MLS store and nowhere else,
with its `d` slot and its signed kind-30443 event in the lifecycle record MDK
keeps there. Its life is MDK's, on MDK's defaults, and Haven holds none of it
back for an unanswered invitation (owner-directed 2026-12-19). For Security
Rule 5 that means:

- **Published** with a lifetime of 30 days, into one stable random slot.
- **Replaced** 6 to 7 days after publication, or 5 to 25 seconds after a
  Welcome consumed it, by the next maintenance pass of a hold that may send.
  The replacement goes into the same slot, is signed once by the identity key
  and is offered as the same bytes to every relay of the account's own list
  until one acknowledges it; only then has it replaced anything.
- **Kept after replacement** for 24 hours from that acknowledgement, consumed
  or not, so an invitation already on its way still opens; or until its
  `not_after`, whichever comes first. A replacement that was itself superseded
  before any relay took it is kept the same way, from the acknowledgement that
  follows; if a Welcome had consumed it, from its re-staging. No later
  replacement extends it.
- **Not yet replaced:** a package, consumed or not, is kept until then, and no
  longer than its `not_after`.
- **Swept** at the start of every hold, whatever that hold may send, with no
  relay told: whatever has reached its end is deleted then.

What follows from it. With no relay acknowledging a replacement, a package is
bounded by its 30 days alone. All of these are instants of the device clock:
one set forward hastens a deletion, and one set back postpones it, except that
a replaced package is deleted at the first hold whose clock reads earlier than
the start of its grace, which ends an invitation still on its way to it. For a
package kept from its re-staging that start is its successor's own date, which
can be up to five minutes ahead of the clock, so it can go at once. An
invitation held unanswered opens until 24 hours after its package was replaced;
after that it is answered as one that needs a new invitation.

A package a relay refuses for its timestamp is offered again as the same event
only once the clock has passed the attempt that was refused and its wait, so an
account whose clock ran fast can wait out the error after the clock is put
right. One a relay took although it was dated more than five minutes ahead
cannot be replaced until five minutes before that date, and inviters whose
clocks are right refuse it meanwhile. To keep a new account out of both, no
first package is made in a tick in which some relay refused the account's own
relay list for its timestamp and none took it.

MDK asks the relays to delete, by id, a publication in this account's slot that
this device did not make and cannot outrank. A package it replaces itself is
replaced by the address, with no deletion. An own relay added later is sent the
current package at the next tick, and the relays that already hold it are sent
the same event once more. What stays on a relay is public and content-free.

An account upgraded from an earlier version keeps its slot, unless its id is
not 64 lower-case hex digits: that one is given up once, and the event left in
it is not retracted. A package that version retained is deleted 24 hours after
its replacement, and at the first pass if a Welcome had consumed it or if its
replacement is dated ahead of the clock.

One pass runs at a time in the process, and the relay-list pass and the
KeyPackage pass take turns. A database a migration retired has its keyring key
destroyed.

Proof: `a_replaced_package_is_deleted_at_the_first_pass_at_or_after_24_hours`,
`a_clock_set_back_before_a_grace_started_deletes_the_replaced_package`,
`a_clock_set_back_deletes_no_package_whose_grace_has_not_started`,
`expired_key_package_material_is_deleted_at_the_next_hold_of_any_plane`,
`the_current_package_is_deleted_at_its_not_after_and_the_slot_stays`,
`a_slot_of_another_width_is_given_up_at_the_upgrade_for_a_conformant_one`,
`a_package_a_release_retained_is_deleted_24_hours_after_its_replacement`,
`a_consumed_package_a_release_retained_is_deleted_at_the_first_pass`,
`a_background_hold_not_permitted_publishes_no_key_package`
(`nostr/mls/maintenance.rs`);
`a_deletion_names_one_key_package_of_this_account_and_is_sent_only_in_a_pass`
(`nostr/mls/key_packages.rs`);
`a_held_invitation_opens_until_24h_after_its_packages_replacement_then_needs_a_new_invite`,
`an_invitation_on_a_package_another_accept_consumed_dies_24h_after_the_replacement`,
`a_package_a_welcome_used_up_is_replaced_in_its_slot_by_fresh_material`,
`haven_declines_no_key_package_replacement_while_an_invitation_is_held`,
`a_first_key_package_waits_while_the_relays_refuse_the_own_list_for_its_stamp`,
`a_key_package_refused_for_its_stamp_is_not_made_anew_while_the_clock_is_ahead`,
`an_own_relay_added_later_takes_the_current_key_package_at_the_next_tick`,
`ticks_asked_for_together_take_turns` (`circle/manager.rs`);
`concurrent_passes_never_interleave_on_the_board_via_real_ffi`
(`haven/rust_builder/src/api.rs`);
`a_kp_republish_is_byte_identical_to_the_frozen_signed_event`,
`a_superseded_package_goes_at_its_not_after_when_that_ends_the_grace_first`,
`a_second_promotion_never_extends_a_retained_packages_grace`,
`the_tracked_key_package_is_encrypted_at_rest` (`kp_lifecycle_e2e.rs`); MDK's
`the_slot_is_republished_weekly_with_a_thirty_day_lifetime`,
`a_consumed_key_package_waits_for_its_randomized_jitter_before_republishing`,
`a_consumed_replacement_superseded_before_confirmation_keeps_its_day`
(`key_package_slot.rs`) and
`a_foreign_publication_too_far_ahead_is_deleted_by_id_and_never_blocks_refreshes`
(`own_slot.rs`). Tracker: T-KP-RETENTION.

### Epoch stall: a circle that fell behind walks its own history (T-EPOCH-STALL)

A device that missed one commit keeps receiving its circle's later traffic
and can open none of it. Haven runs MDK's epoch-stall detector
(`haven-core/src/nostr/mls/epoch_stall.rs`, ported from `marmot-app`): eight
distinct undecryptable kind-445s at one stalled epoch — or a want of room,
which arms at once — arm a walk of that circle's own history down to its
start (`RefusedRedeliveryLedger::owe_range`, walked by `Refetch::by_range` in
the next sweep, asked for on the live plane through `RefetchOwed`). A commit a
relay served late, under a timestamp no forward sweep reaches, comes back that
way (`a_circle_that_missed_a_commit_backfills_its_history_and_catches_up`).
Only a claimed foreground's ingest arms one; a plane that only finishes opens
no walk. Traffic older than this copy's Welcome is not evidence.

**The walk is bounded** (`INV-R-STALL-BACKFILL-BOUNDED`): at most one arm per
stalled epoch, then one paced re-arm an hour while the circle stays wedged —
except that a walk which brought back something it could not take in re-arms
at once (`rearm_refused_groups`, MDK parity), its next walk paced by the
refused range's doubling waits (`refetch_spacing_secs`: a minute, doubling, at
most a day; a new epoch makes it due at once) —
only inside sweeps the app already runs or the live plane's `RefetchOwed`,
and with no new REQ shape: the walk asks the circle's own `#h`, which the live
REQ already names.

**`Stalled` is the relays' verdict, never a count.** Three walks that each
reached the circle's start with every relay answering, and that brought back
nothing that moved this device, name the circle `Stalled`
(`RecoveryCause::Stalled`); the evidence survives a restart, and a join or an
epoch move ends it. An arm count never does: a flood of minted envelopes can drive arms
(`epoch_stall.rs`, `EPOCH_STALL_ESCALATION_ARM_THRESHOLD`), and reading this device a message a peer sent at
its current epoch ends the run's evidence while keeping its pacing, so a live
peer keeps a flooded circle from reading `Stalled` and the flood still walks
at most hourly — unless it fills the deferred-peel cap, whose refused walks
re-arm at once, paced by the doubling waits
(`a_flood_of_minted_envelopes_walks_history_at_most_hourly_and_a_live_peer_keeps_the_circle_unstalled`).
`Stalled` triggers no automatic action.

**Residual (OI-4, accepted).** An outsider flooding undecryptable envelopes
into a QUIET circle — no peer message read for two hours or more (three
fruitless walks, an hour's pacing apart) — can make
it read `Stalled`: the envelopes cannot be told from a real stall by design.
MDK has the same residual. The copy is non-destructive and offers no retry.

### Self-update: post-join performed, periodic disabled (M5)

Haven makes the one post-join self-update MDK records at every Welcome join
(`protocol-core/joining.md` step 14: "as soon as practical"), and disables
periodic self-update (a MIP-03 SHOULD). MDK v0.24.0 enrols every new group in
periodic rotation by default (`PeriodicMaintenancePolicy::EnabledForNewGroups`),
so every open sets `PeriodicMaintenancePolicy::Disabled` (`build_runtime`,
pinned by `every_open_turns_periodic_maintenance_and_both_upgrade_tiers_off`).

**The post-join self-update.** MDK writes an obligation at every join and its
maintenance pass discharges it; Haven decides when a pass may run and which
circles it may touch (`nostr/mls/maintenance.rs`). A pass runs only in a hold
that may send. A circle is left out of it until this session has caught up with
it, while a removal of it is owed or set aside, and while the wait after a
refusal lasts. MDK's own windows also apply: its quiet time after the end of
stored events, and the obligation's jitter. A pass makes one circle's
self-update, and the next waits a drawn 2 to 30 seconds more, a failed one
included, so that two circles' commits are not sent together
(`INV-R-PER-CIRCLE-PUBLISH-DECORRELATED`); the repair a user asks for is inside
that rule and goes first. One every relay refused is made again only after a
wait of a minute doubling to an hour. Residual: on the first foreground after
an upgrade, each circle this device joined makes its one self-update within
minutes of the others, and a relay that archives two of them can correlate
them.

Every new join therefore holds the joiner's location sends as *awaiting
relays* until a relay acknowledges the self-update (Rule 13.4), which is the
spec's "before sending application payloads when feasible".

Proof: `no_self_update_is_authored_for_a_circle_not_caught_up`,
`each_circles_self_update_is_made_one_gap_after_the_last`,
`the_gap_is_two_to_thirty_seconds_whatever_is_drawn`
(`nostr/mls/maintenance.rs`);
`maintenance_authors_nothing_for_a_circle_owing_a_removal`
(`nostr/mls/host.rs`); `a_joiners_refused_self_update_is_paced`
(`relay/live_sync/refused_changes.rs`);
`a_lost_post_join_self_update_is_made_again_and_a_repair_satisfies_it`,
`a_removed_joiner_never_self_updates` (`self_update_e2e.rs`).

**Nothing of Haven's queues one.** Haven authors a self-update at two places
only: the repair the user asks for (`repair_epoch_rotation`, through MDK's
`schedule_manual_self_update`), and the staged-and-rolled-back pair that
abandons a removal set aside unmade, which sends nothing
(`abandon_staged_removal`). Every other is MDK's post-join obligation, made by
the one maintenance pass Haven runs. A self-update an earlier version left
staged with no record has its durable evolution deleted once, at the upgrade,
before the runtime opens (`clear_unrecorded_self_updates`); a repair cleared
that way is told as undone. One a kill leaves later, before its record is
written, is restored by the engine at the open from its durable evolution and
sent again byte for byte, under a record of its own, and nobody is told,
because nothing was undone; only one whose stored evolution is incomplete is
cleared at the open, and its circle is told.
Guarded by `scripts/ci/check_self_update_sites.sh`; proved by
`self_update_e2e::no_wake_or_elapsed_time_ever_authors_a_self_update`.

**Periodic self-update stays disabled.** Rationale (Haven's own — NOT
attributed to White Noise): leaf rotation on a timer is a commit per member per
interval, each holding its circle's sends until acknowledged, for a gain the
repair and membership changes already cover; the owner keeps it off.

**Residual fork surface (closed for membership commits since M11):** concurrent
MEMBERSHIP commits by multiple admins from the same epoch were a fork risk while
add / remove / demote eagerly finalized on publish-success. The adopt-winner
convergence is the fix — since the Dark Matter migration it is **engine-owned**
(deterministic `CommitOrderingKey` branch selection inside the MDK engine
replaced Haven's hand-rolled `converge_commit` + M6 settle-window, both
deleted) — and since M11 (live-sync enabled by default) it takes production
effect: add / remove / demote finalize through the publish-then-confirm
converging path, so a same-epoch multi-admin membership race deterministically
adopts the protocol winner instead of forking. A self-update converges the
same way: it is `Ordinary`, so a tied privileged commit wins over it, and the
lower committer wins between two ordinary ones (`protocol-core/convergence.md`
358-362). A leave is a
`SelfRemove` **proposal** (not a self-finalized commit); it converges on the
receiving admins' side via the REV-1 drivers, which harden the distributed
`SelfRemove` case (see "Bounded leave-removal window under live-sync" and
"Superseded commit during multi-admin convergence" below). The **retained
short-poll fallback** (`liveSyncEnabled = false`) changes only how traffic is
received: its changes are staged, sent and confirmed by the same path, and
converge the same way.

**The repair.** Any member may tap Repair on a circle whose delivery broke:
a real self-update, rate-limited to one per circle per 24 h by the epoch-age
gate (`docs/EPOCH_ROTATION_REPAIR_PLAN.md`).

Accepted cost (forward secrecy / post-compromise security): after its
post-join self-update, a member's leaf is rotated only by its own repair or a
commit of its own that carries an update path, never on a timer. Consequences:

- If a device is compromised and its current-epoch leaf secret leaks, the
  attacker can derive every FUTURE epoch's secret until that member's leaf is
  rotated again — the exposure window is "until that member's next repair or
  the group's next re-key", not the ~1 h a periodic rotation would provide.
  The 5-epoch exporter-secret prune does NOT rotate the leaf key, so it does
  not bound this.

Accepted by the project owner; re-enabling periodic rotation remains an owner
decision.

Inverse risk (documented, bounded by M7): a burst of >5 membership changes
while a device is suspended could advance the group past
`DEFAULT_MAX_PAST_EPOCHS` (5; the engine's past-epoch retention) for that
device, leaving in-flight
kind:445 **application messages** at the aged-out epoch undecryptable. (Under
the Dark Matter engine future-epoch commits are buffered and replayed, so the
group state itself recovers; only the aged-out epoch's application messages are
lost.) M7's catch-up bounds the offline epoch lag.

### Bounded leave-removal window under live-sync (REV-1)

> **Dark Matter update (2026-07-17).** The window mechanics below describe the
> pre-migration Haven-side implementation. At the Dark Matter cutover the Haven
> settle-window layer was deleted: same-epoch concurrent commits now converge
> inside the MDK engine via deterministic `CommitOrderingKey` branch selection
> with no settle window of Haven's (MDK's pinned v1 policy settles for 1 s,
> which the open requires), and a peer's
> `SelfRemove` proposal is auto-committed by every remaining member's engine
> (`PublishWork::AutoPublish`, confirmed only on a ≥1-relay OK-ack per Rule
> 13). Driver 1 is therefore engine-owned and stronger — no windowed deferral
> exists anymore — while Driver 2 is now the leave itself, carried on at
> every wake from an intent the core holds. The bounded-window guarantee and the
> residual analysis below still hold; the "~8 s settle window" is historical.

This section applies when the live-sync engine is enabled — the **default since
M11**. Only in the retained short-poll fallback (`liveSyncEnabled = false`) are
leaves unaffected by REV-1 and this window does not exist.

Under live-sync a foreground membership commit opens an ~8 s "settle window"
during which concurrent same-epoch commits are collected so the MIP-03 winner is
deterministically adopted instead of forking (see "Superseded commit during
multi-admin convergence (M6)" below). A departing member publishes its leave as
an MLS `SelfRemove` proposal; if that proposal lands inside a remaining member's
open settle window it is deferred rather than committed immediately. Left
unconverged, a race-losing `SelfRemove` would strand the leaver in the roster.

REV-1 converges the deferred leave within a bounded window via two drivers:

- **Driver 1 — redundant non-windowed commit.** The `SelfRemove` is delivered to
  every member, but only those with an open settle window for that circle defer
  it. Any member NOT in a window processes it normally and auto-commits it —
  fully MLS-signature-verified — into a removal commit. That removal commit
  actually evicts the leaver only if it WINS the MIP-03 concurrent-commit order
  race against the non-removal commit that opened the window (the membership op
  the deferring member published early). When the non-removal commit wins —
  which needs only a single pre-windowed member, and is therefore common in the
  racing case — the leaver is not removed on this pass, and no member past the
  `SelfRemove`'s epoch can commit it (one still at that epoch can: the residual
  of item 10); convergence falls to Driver 2. (The same
  happens when EVERY member is windowed at once and none auto-commits.) Either
  way the group deterministically stays on ONE branch — no fork.

- **Driver 2 — the leave carried on at every wake (the primary converger for
  the racing case).** A leave (`Publishing::leave` / `resume_leave`) begins with
  its intent, which is written to the circle store before the engine
  is asked, and from then no location of the circle is sealed or sent on any
  plane. Rust arms no timer for `resume_leave`, so each wake carries every
  circle's leave on (`haven/lib/src/services/leaver_backstop.dart`, at most
  once a circle a wake): the foreground's health tick, start-up and resume,
  each iOS burst, each Android foreground-service cycle and each WorkManager
  wake — and, in the foreground only, a group update a poll or the live plane
  reports and the leave's follow-up (at the soonest wait the core named, or
  15 s doubling to the health tick's cadence where it named none). A wake
  honours the wait the core named for each circle except on a group update,
  which asks past it (the update may be the commit that ends the leave); the
  relay schedule stays the core's, per record, either way. Away from the
  foreground a wake makes the leave's next step only where permitted to send
  ("Scheduled background wakes (M7)"). Within an epoch the
  retry is the engine's own stored proposal; for a later epoch the engine
  mints the next one, which any receiving member auto-commits once a competing
  window has cleared — what removes the leaver in the common racing case
  above. The leave ends on this device when its copy is marked removed, at
  once when MDK holds the circle unrecoverable (it refuses every outbound
  intent on a halted group, so no proposal could ever leave), or at the first
  hold that may send, a day or more after the press, that has offered the
  leave's step (item 10). A marker an older build left in
  `SharedPreferences` (the circle's public `nostr_group_id` only) is migrated
  once at start-up: its circle is left the same way and the key is
  removed.

Net effect: a race-losing leave is retried as fast as the leaver's wakes that
may send come — driven by Driver 2 in the common racing case: seconds while its app is in
front of its user, the next Android foreground-service cycle, iOS burst or
WorkManager wake otherwise (minutes; WorkManager's floor is about fifteen) —
until the first such hold a day after the press (`LEAVE_BOUND_MS`). That bounds
the leaver's retries, not the group's convergence: in it the leaver ends the leave
on its own device whether or not any member committed its removal, and a
removal nobody committed stays in the group until an admin makes it (case (1)
below).

**Precisely-bounded residual (accepted).** The corroboration-gate carries NO
admin-side record of a departing member's intent (it deliberately never acts on
the peeked, unauthenticated `SelfRemove` sender, which closes a forged-removal
vector), so there is no automatic admin-side backstop: a stale ghost is
recoverable only by a normal manual admin removal. Crashing does not matter:
the intent is durable, and the Android foreground service and WorkManager carry
the leave on, where permitted to send, without the app being opened. Two cases
stay automatically unconverged. (1) The bound: at the first hold that may send,
past `LEAVE_BOUND_MS` (a day after the press), that finds the leave's step made
or none to make (item 10), the leaver ends the leave on its own device whether
or not any member committed it, and if its last proposal was for an epoch the
circle has since left, no member past that epoch can commit it. (2) No wake
that may send: the leaver's device takes none before the bound — switched off,
or the app not opened with background sharing off (every background carry-on
runs only under that consent) or no background call permitted to send — while
its `SelfRemove` was deferred or lost the order race. In either case a stale
roster ghost remains until an admin removes it. This is not a confidentiality
regression for peers: the ghost is a departing, trusted, non-adversarial member
who stays authorized until removed — exactly the posture of a member who had
not yet chosen to leave — so no forward-secrecy property is weakened for anyone
else. It is net-positive versus the unbounded ghost that a race-losing leave
would otherwise leave behind.

### Outer kind:445 metadata: group-governed NIP-40 expiration

> **Corrected 2026-08-13.** A "Dark Matter update (2026-07-17)" note here said
> the retention component was one "Haven has **not yet configured**", and that
> until it landed Haven 445s carried **no** expiration tag with receiver-side
> enforcement inactive. That stopped being true when retention was wired in the
> Dark Matter round-2 fix, and the note outlived it — describing a gap the code
> had closed, and forbidding a claim (`privacyWhatOthersSeeDetailExpiry`, "Haven
> asks relays to drop location messages after about four minutes") that the code
> actually makes true. The section below describes what ships.

The per-send jittered TTL this section used to document is retired: the engine's
send path takes no per-send expiration. NIP-40 expiration on kind-445 is
governed by the group-level `marmot.group.message-retention.v1` component
(0x8005), which Haven declares in `supported_app_components` and supplies at
group creation with `LOCATION_MESSAGE_RETENTION_SECS` (`src/circle/manager.rs`,
`src/location/ttl.rs`). The engine then stamps every **application** kind:445
with `expiration = inner_created_at + retention`.

`LOCATION_MESSAGE_RETENTION_SECS = 228 s` = 168 s maximum publish interval
(`kLocationPublishMaxInterval`, the ceiling of the ±40 % cadence jitter) + 2 × 30 s
network buffer. That is the data-minimizing value that still satisfies the no-gap
invariant in the publish-cadence section below — for a roster of at most
`kMaxCirclesPerBurst` (11) circles. One coalesced burst per interval publishes
every eligible circle (see "Coalesced multi-circle publish bursts
(PUB-COALESCE)"), so a member re-publishes at most every 168 s and a circle that
leads one burst and trails the next waits at most one burst spread
(`kPublishStaggerMaxSpread`, 30 s) longer: a worst-case **scheduled** gap of
198 s, leaving one whole `kTtlNetworkBufferSeconds` (30 s of the `2 × 30 s`
above) for propagation and clock skew, with the burst spread spending the
other. Past eleven circles a burst defers its tail to the next tick and
that bound stops holding — stated in full under the no-gap invariant below.

Haven does not drop an inbound event on its tag: a receiver must not judge a
message's validity by `expiration` (Marmot `transports/nostr.md:190-192`), and a
member can stamp a past one on a genuine commit every conformant peer applies.
Relays delete the event at the expiry, and the relay pool (`nostr-sdk` 0.45.6,
`relay/inner.rs:1637`) drops an
already-expired event before any subscriber sees it, judged by this device's
clock with no grace — so a device whose clock runs 228 s or more fast drops
every live location it is sent (`docs/MDK_UPSTREAM_TRACKER.md` T-NIP40-POOL).
Staleness is judged in presentation, on the MLS-authenticated inner timestamp.

**The component governs the group, so a joined circle can lack it.** It is
supplied at group CREATION, which means a circle created by anything other than
a current Haven build — an older one, or another Marmot client — carries no
retention policy, and upstream then reports `None` for the group and stamps **no
expiration at all** on this device's own application 445s. Both halves of what
the app used to tell the user invert together in that case, in opposite
directions: the four-minute claim goes false, AND an unstamped location update
is misclassified as a membership change by any relay watching the circle's `#h`
(see the discriminator below). Since 2026-08-29 neither half is stated to the
user — the sentence lived on the deleted Privacy page — so this is a property of
the wire, not of any copy. Haven closes that on the send side with
`RetentionBoundPeeler` (`src/nostr/mls/retention.rs`), the transport peeler the
session installs: it delegates every operation to the real Nostr peeler but
bounds an APPLICATION message's retention on the way through — Haven's own
window when the group declares none or zero, capped to that window when the
group declares longer, honoured as-is when the group declares shorter. The
session is constructed with exactly one peeler, and an application message
reaches the wire only through its `wrap_group_message_with_metadata` — inside
which the real peeler mints the ephemeral key, builds the tag set and signs the
kind-445 — so there is no second handle a send path could route around it by.
Commits and proposals pass through untouched.

Honouring a SHORTER declared window is a deliberate non-floor, and it is the
one direction of this bound that can cost the user something. A circle whose
creator declares, say, one second gets every Haven member's location dropped by
a NIP-40-honouring relay almost immediately. Haven does not floor it, because a
floor would mean asking relays to hold location ciphertext LONGER than the
circle declared — a privacy regression in Haven's code to compensate for a
functional choice in a group it does not administer — and it would not restore
what was lost: the same component governs every other member's client, so the
members that stranger's window is hiding stay hidden either way. Shorter is
also strictly more data-minimizing, which is the direction Rule 10 points. The
no-gap invariant below is therefore scoped to circles Haven created, where
Haven picks both the publish cadence and the window; in a joined circle the
window is the group's, and a too-short one is a visibility cost Haven cannot
repair.

It is no longer an unshown one. The circle-details sheet reports the EFFECTIVE
window for the messages this device sends into that circle — the same
`bounded_retention_secs` value the peeler stamps, never the raw declaration —
on the subtitle line beside the member count ("3 members · epoch 14 · expiry
30 sec"), exactly in seconds below a minute so a seconds-long foreign window
reads as alarming instead of being rounded away, and spelled out for screen
readers. A circle with no live MLS group shows no window at all rather than
falling back to Haven's, which would report "about four minutes" for a circle
that cannot send. What the sheet does not explain is WHY a window is short: it
reports the number, not whose client chose it. Held by
`INV-U-CIRCLE-EXPIRY-SHOWN-IS-EXPIRY-SENT` in
`docs/privacy/privacy_invariants.json`.

This is deliberately NOT an `UpdateAppComponents` repair of the joined group.
Writing the component is admin-gated upstream (`require_admin`) and a joiner is
not an admin, so the repair cannot fire where the gap appears; and staging an
epoch-advancing commit inside the join path would risk pinning the group in
`PendingPublish`, which buffers every inbound message forever — a silent loss of
the whole circle, strictly worse than the leak. The residue is stated under
"What this does not provide" below.

What this provides:

- Bounds relay-side residency to roughly two publish cycles, so stale
  ciphertext does not accumulate on relays indefinitely.
- Defense-in-depth against a relay replaying stale ciphertext.
- A single group-level value, so the TTL cannot drift per call site — the
  per-send design had one Dart caller computing it, and nothing checked it.
- A send-side bound under it, so the group-level value cannot fail OPEN: the
  worst a circle's declared policy can do to Haven's own location data is
  shorten its life. Not free — it costs a broadened fingerprint and, at the
  short end, silent invisibility; both are under "does not provide" below.

What this does **not** provide, including one property the retired design had:

- **It no longer defeats a constant-TTL fingerprint — it creates one.** The
  retired per-send design sampled the TTL to avoid identifying Haven clients
  among mixed MLS-over-Nostr traffic; a deterministic 228 s is exactly the
  fingerprint that was being avoided. Accepted: group-level retention is what
  the protocol now offers, and the alternative is no expiry at all.
- **The send-side bound BROADENS that fingerprint, and this is the cost side of
  it.** Before the bound, in a circle declaring no 0x8005, Haven emitted no
  expiration — indistinguishable from every other client in that circle. It now
  emits exactly 228 s there. So in a MIXED circle a relay can partition one
  circle's `#h` stream into "the Haven member's location updates" (`expiration −
  created_at == 228`) and everything else, which is a **per-member discriminator
  inside a single circle** — sharper than the client-wide one above, because it
  attributes traffic within a group whose membership the relay cannot otherwise
  resolve. The same partition appears wherever the group's declared window
  differs from what Haven stamps — i.e. in a circle declaring nothing, zero, or
  LONGER than 228 s. A circle declaring SHORTER is the one foreign case with no
  per-member split: Haven honours that value and stamps it exactly as every
  other client in the circle does. Accepted as the price of the two properties
  the bound buys (bounded residency, and location traffic not masquerading as
  membership traffic), but it is a real widening and is registered as
  `TTL-FINGERPRINT` rather than left to be inferred.
- **Carrying the tag at all is a public discriminator.** Only application
  messages are stamped — commits and proposals are never stamped, because
  expiring group history would break late joiners — so among the 445s THIS
  device sends, one *without* an expiration is visibly a group-control message
  rather than a location update. That class is wider than membership: an admin
  handoff and a change to the circle's relays are `UpdateAppComponents` commits
  and are un-stamped too. This **is not disclosed to the user anywhere**: the
  sentence that carried it (`privacyWhatOthersSeeDetailExpiry`, "a membership or
  settings change", scoped to "the messages your phone sends" for the reason in
  the next bullet) was deleted with the Settings → Privacy page on 2026-08-29.
  The behaviour is unchanged and stays pinned by this section and by the
  manifest's residual; it is an undisclosed residue, recorded here so a future
  disclosure surface can pick it up deliberately.
- **It bounds only what this device authors.** In a circle created without the
  component, another member's own location 445s still carry no expiration: they
  may be retained indefinitely, and they read as membership changes to any relay
  serving that circle. Haven cannot bound a message it does not send, and (see
  above) will not mutate a group it does not administer to try. The user-facing
  sentence used to sit under "what others see" without distinguishing "the
  messages Haven sends" from "the messages in this circle", which in a mixed
  circle pointed a relay at the wrong conclusion about a real position report;
  it is now scoped to the messages this device sends. What is left is the
  residue itself, disclosed nowhere in the app: another member's location 445s
  in such a circle. Recorded as the residual on
  `INV-W-445-EXPIRATION-SCOPE`.
- It does not hide publish cadence; that is the jittered scheduler's job, in
  the next section.
- Expiry is a **request**. A relay is free to ignore NIP-40 and retain the
  event; the copy says "asks", deliberately, and must never be phrased as a
  guarantee.

The clock-skew leak the retired design carried is gone with it: `expiration −
created_at` is no longer sampled, so it reveals nothing about the publisher's
offset that the outer `created_at` did not already reveal. It is **not** a
constant per circle, and describing it that way would hide the fingerprint
above. Per SENDER it takes one of three values: 228 s in any circle Haven
created; 228 s in a joined circle that declares nothing, zero, or a window
longer than 228 s (the capped case — where every non-Haven member stamps the
longer value, or none at all); and the group's own window where that is shorter
than 228 s, which is the only case in which every member of a circle agrees.

The `clippy.toml` `disallowed-methods` deny on `rand::thread_rng` governs the
randomness left in `src/location/ttl.rs`, the publish-cadence jitter, which
must go through `rand::rngs::OsRng`, which wraps `getrandom` directly without a
cached PRNG.

### Publish cadence: jittered scheduler

Haven publishes kind:445 location events on a **jittered** cadence
around a 2-minute nominal mean. Each tick is sampled uniformly from
`[72 s, 168 s]` (nominal ± 40%) via `OsRng` — see
`compute_jittered_publish_interval_secs` in `src/location/ttl.rs` and
`PUBLISH_INTERVAL_JITTER_FRACTION_BP = 4_000`. The Dart scheduler
(`haven/lib/src/services/jittered_scheduler.dart`) is a
self-rescheduling one-shot timer that asks the Rust side for a fresh
interval on every rearm.

In addition to the scheduled cadence, a **motion-triggered publish**
fires when the device has moved more than 100 m since the last publish
AND a 60-second overlap guard has elapsed. The overlap guard prevents the
motion path from exceeding the scheduled publish rate floor (72 s) by
more than 12 s.

**What that costs, stated as a mechanism and an ESTIMATE rather than as a
verdict** (this paragraph said "adding no extra battery cost" until
2026-09-09, which was untagged and wrong in the same breath). The
mechanism: the *fix* is free — the trigger reads the GPS stream already
consumed for the user's own map marker, so it adds no location
registration and no acquisition of its own. The *publish* is not free: it
is an additional kind-445, i.e. an additional radio wake that would not
otherwise have happened. Estimation model E prices radio energy per wake
(E-A2, `POWER_EFFICIENCY_PLAN.md` §6.5a), so one extra background wake
per hour is **ESTIMATED** at ≈ 0.021 %/h at `c = 1` and proportionally
less as wakes coalesce. Nothing here was measured on any handset (§2.5 —
no hardware for the duration), and the wake count itself is bounded by
the 60 s overlap guard rather than by the trigger. The shape this
paragraph used to be — an energy verdict wearing a negation, which no
`%/h` grep can see — is now caught by
`scripts/ci/check_estimate_integrity.sh` across code and CI; this file is
Markdown and outside that guard's roots, so it stays covered by
`POWER_EFFICIENCY_PLAN.md` §5.6's sweep, which is the stated scope gap.

**Activity-level correlation surface**: motion-triggered publishes
create a bimodal traffic profile that a relay observer can use to
distinguish moving users (higher publish rate) from stationary ones.
This is an accepted tradeoff for UX responsiveness. Future mitigation
options include rate-capping motion triggers at `kLocationPublishMinInterval`
or emitting decoy publishes for stationary users.

What this provides:

- Defeats per-event linking by publish rhythm. A relay can no longer
  classify an author as "a Haven client" solely by observing
  equally-spaced 2-minute arrivals.
- Raises the cost of short-window statistical averaging. At σ ≈ 28 s
  on `[72, 168]` s, an attacker needs ~200 samples (~6.6 h of
  continuous observation at the 2-minute cadence) to recover the mean
  publish rate to within ±5%. The shorter cadence reduces this window
  from ~16 h (prior 5-minute cadence) — an accepted tradeoff for the
  UX improvement.

What this does **not** provide:

- Long-run mean is still recoverable. Jitter defeats short-window
  classification, not indefinite averaging.
- It does not address the dominant remaining relay fingerprints:
  - **Stable `h` tag per circle** — unavoidable under NIP-EE as the
    routing key; documented as a known leak, not a fix target.
  - **Predictable ciphertext length.** Location payloads cluster in
    the ~300–700 B range, distinguishing them from chat events at
    the relay. Padding to a fixed block size would collapse this
    distinction and is the biggest remaining win.
- Since M11 (live-sync default) the receiver side holds a **standing REQ**
  rather than a periodic fetch *while the app is foregrounded*, so there is no
  fixed arrival cadence — the relay-visible signal is the continuous socket (see
  "Persistent receive connection (live-sync engine)" above), not a poll pattern.
  Backgrounded on iOS with sharing on there is no standing REQ: each publish tick
  opens one bounded burst, so for a circle relay the receive REQ arrives on the
  same jittered publish cadence as the `kind:445` it already carries, while an
  inbox-ONLY relay sees a REQ/CLOSE cadence that is itself a presence signal —
  both under "iOS background sharing: presence only at publish instants (P4)". In the retained
  short-poll fallback (`liveSyncEnabled = false`) the 30 s fetch cadence on the
  receiver side (`map_shell.dart`) is fixed and creates a predictable arrival
  pattern at relays; see "Post-Compromise Security window from polling cadence"
  below for the related security-side trade-off.

#### Coalesced multi-circle publish bursts (PUB-COALESCE)

Owner decision **OD3** (accepted 2026-08-29) replaced the per-circle publish
schedules with **one coalesced burst per interval that publishes every
publish-eligible circle**. Radio wakes fall from ≈ N × 30/h to ≈ 30/h on every
plane. This is an accepted deviation, registered as `PUB-COALESCE` in
`docs/privacy/privacy_invariants.json`; the invariant it replaces
(`INV-R-PER-CIRCLE-PUBLISH-DECORRELATED`) is downgraded to it rather than
deleted.

**What was given up was never held.** Per-circle decorrelation did not survive a
*shared* relay: the live-sync engine's multiplexed `#h` REQ already tells any
relay in a circle's routing set "this one socket watches circles {A, B, C}", and
every circle's `kind:445` leaves over one publish socket. What the schedules
bought was weak protection against colluding relays that ignore IP — and P6
leaves IP-level joining intact anyway. That is what was dropped.

**Cost 1 — a shared rhythm links circles across disjoint relay sets.** With one
tick sequence per device, circles held on *disjoint* relay sets emit identical
inter-burst intervals. Anyone holding two of your circles' relay archives — each
relay carrying only ONE of those circles — can match the interval sequences and
tell the two circles belong to the same phone. The linkage is therefore **not**
limited to relays that carry several of your circles.

**Cost 2 — the number of circles you are in becomes a single-relay,
duration-shaped observable.** A burst holds its connection across the *whole*
staggered publish pass, and the span grows by one stagger gap per additional
eligible circle (mean 5.5 s while the per-gap ceiling is the full 9 s, narrowing
toward 2.5 s as the burst approaches the cap; the *scheduled* pass is bounded by
`kPublishStaggerMaxSpread` = 30 s, while the *realized* one is the third
realized-gap term recorded under "The no-gap invariant" below). Which socket carries it splits by plane, and the split is the claim:

* **iOS background.** The carriers are the live pools' sockets: `resume_burst`
  dials every circle's relays *and* the inbox relays at the open,
  disconnecting only at the pause that follows the pass. Every relay among
  them can measure the span:
  one carrying a single circle of yours, and an inbox-only relay carrying none.
  Here the span is structural, not merely bounded: `live_relay_options` leaves
  `sleep_when_idle` off, so a relay of these pools — holding a standing REQ —
  never sleeps between two publishes.
* **The Android foreground service.** There is no engine socket on this plane at
  all — the service holds only a `NostrRelayService` publish pool — so the pool
  *is* the carrier. `RelayManager::shutdown` is a **collective**
  `client.disconnect()` (and then drops every relay), and the service calls it at step 9b of every delivery
  cycle and again in `onDestroy`, so a relay carrying exactly one circle in a pass sees
  connect-at-its-own-publish → disconnect-at-teardown: a tail that grows with
  the circles published *after* it and, over the CSPRNG burst permutation,
  reaches the whole pass length. That one is a **bound rather than a structural
  invariant**, and the difference is worth keeping: the publish pool DOES sleep
  when idle, so a relay silent for `PUBLISH_POOL_IDLE_TIMEOUT` (10 s) at
  its own next idle poll can sleep mid-pass and end its own observation early —
  only reachable on a long cycle whose fetch phase touches other relays, since
  the publish pass itself sits well inside one poll period. The next send
  revives it. Nothing sequences that, so it narrows the leak by luck, not by
  design.
* **The foreground.** There is no collective disconnect here.
  `publish_relay_options()` is `ping(false).reconnect(false)
  .sleep_when_idle(true).idle_timeout(10 s)`, and the idle poll is a one-minute
  crate constant evaluated inside each relay's own connection task, so each
  relay's socket sleeps independently, at the first whole minute after its own
  connect that finds it idle for 10 s: **10 to 70 s after its own last send**,
  and about 60 s for a single-circle publish, where connect and send share one
  wake. The span a
  foreground relay measures is its own, not the pass's.

Stated sharply: **the old scheme leaked N only as a *rate*, to shared relays
that already read it off the multiplexed filter; the new scheme leaks it as a
*duration*, to relays that previously could not know it at all.**
`kMaxCirclesPerAccount` (10) bounds the roster and therefore the estimator, one
circle under the `kMaxCirclesPerBurst` (11) at which the per-gap ceiling
saturates. This cost was found in review of the P5 change and is recorded here
first; nothing in the plan that authorised OD3 states it.

**Cost 3 — N also leaks through the *signed timestamps*, and this one persists.**
`PublishStagger.maxGapFor(n)` is deterministic and, in milliseconds, injective
over n = 5…11 (9 000 / 7 500 / 6 000 / 5 000 / 4 285 / 3 750 / 3 333 / 3 000; only
2, 3 and 4 collapse, all three at the 9 s ceiling), and the expected whole-burst
span rises monotonically with it: ≈5.5 s at two circles, ≈11 at three, ≈16.5 at
four, up to ≈24 s at ten — the largest burst a bounded roster can produce
(≈25 s at eleven is `maxGapFor`'s answer one circle further, which no observer
reaches while the bound holds). An observer holding kind-445
archives of two of your circles — precisely the adversary Cost 1 hands the *link*
to — reads one whole-second delta per burst. Over a handful of bursts the largest
delta estimates the burst span (monotone in n) and the lowest cluster's upper
edge estimates the per-gap ceiling. **That ceiling does not invert to a single n,
because `created_at` is whole seconds and the millisecond injectivity does not
survive the quantization**: the observable alphabet resolves the roster exactly
at five and six circles and only to a PAIR at seven/eight and nine/ten, which
share `{2…5}` and `{2,3,4}` respectively (the swept table under "What the
stagger still buys" below; eleven resolves exactly as well, and no roster
reaches it). Separating a pair needs the span term or the delta
*frequencies* rather than the ceiling, i.e. more bursts — a cost in samples, not
a bound: the count still leaks, one bit coarser on the two colliding pairs —
four of the six sizes above four that the roster bound admits. A relay
carrying several of your circles reads adjacent pairs directly and converges
faster. It is worse than Cost 2's duration in three ways: it needs no socket
observation at all (a passive archive scraper suffices), connection noise does
not defeat it, and it **persists**, because the delta is inside the signed event
and therefore in every archive of it. It compounds with Cost 1: link, then
count. `kMaxCirclesPerAccount` bounds the estimate at ten — a ceiling on the
estimate, not a mitigation. Pinned by `the per-gap ceiling is the priced table,
for every burst size` (`haven/test/services/publish_stagger_test.dart`).

**What the stagger still buys — narrower than it used to be stated, and
roster-scoped.** The CSPRNG gap between consecutive encrypts is kept and its
constants did not move. It is **not** "the archive-adversary defence": after
coalescing, the archive reader gets the link anyway from the shared inter-burst
interval sequence above. What it buys is bounded by *how many distinct
whole-second offsets a burst can print*, and `maxGapFor` prices every gap at the
burst's own size, so that alphabet **thins monotonically** with the roster:
`{2…9}` (eight values) up to four circles, `{2…8}` at five, `{2…6}` at six,
`{2…5}` at seven and eight, and `{2,3,4}` at `kMaxCirclesPerAccount` (ten), the
largest burst a bounded roster can produce. (`maxGapFor` keeps answering one
circle further, at `kMaxCirclesPerBurst`, where the alphabet is exactly `{2,3}`;
no observer reaches it while the bound holds.) Coalescing is
what caused the thinning — before it, every gap was priced at the default
`totalPublishes = 2` and the alphabet was always eight.

At small rosters the downgrade in *kind* is real. A byte-identical `created_at`
— which is what two encrypts inside one whole second produce, inside the
*signed* event — is a zero-cost **equality join** over a whole-network index
(`created_at_A == created_at_B`), decisive on a single burst and requiring no
hypothesis about who anyone is; eight admissible offsets force a **windowed
correlation** instead, in which the reader must first hypothesise that two
specific circles share a device and then test that against a matching sequence
of offsets. **At the roster bound it barely is.** A three-element alphabet is
three shifted equality joins over that same whole-network index — still
un-targeted mass linkage — so what survives at ten circles is a constant factor,
not a change in kind. Swept, as set equality per burst size, by `expected
whole-second delta alphabet, swept over every burst size the app admits`; the
older eight-value assertion is scoped to the two-circle case it actually draws.

**Not affected.** The cadence bounds (`[72, 168] s`, ±40 % CSPRNG), the TTL web,
the ephemeral per-message author key, the motion trigger and the wire format all
stand unchanged; nothing here moved a byte on the wire. The burst's per-circle
freshness is unchanged too: the tick samples the same interval each circle used
to sample for itself.

#### The no-gap invariant

> **Corrected 2026-08-13**, together with the retention section above. This
> subsection described the retired per-send jittered TTL as if it were live —
> "sampled independently", a Dart-supplied `update_interval_secs = 198 s`, a
> `[198, 396] s` residency window, and a two-timestamp joint distribution. None
> of that ships. The retention rewrite 60 lines above had left this half behind.

There is only ONE jitter now: the publish interval. The TTL is not sampled at
all — it is the group's fixed `message-retention.v1` value.

**Scope: a circle Haven created.** The arithmetic below holds where Haven picks
both sides of it. In a joined circle the window is the creator's, and the
send-side bound honours a shorter one as declared (see "Honouring a SHORTER
declared window" above), so a foreign creator can set a window under `δ_max` and
break gap-freeness for every member. That is not a Haven bug to fix by widening
— see there for why — but it is the reason this invariant cannot be stated
app-wide.

A relay must always hold at least one non-expired event from every active
publisher. For events `E_n` published at `T_n` with TTL `τ`, gap-freeness
requires `δ_n ≤ τ` for every `n`, where `δ_n = T_{n+1} − T_n`; worst case
`δ_max ≤ τ`.

**Second scope: a roster of at most eleven circles — and the app admits at most
ten.** Since `PUB-COALESCE` one burst publishes every eligible circle,
and a burst that runs out of spread budget **defers** its tail. `δ` is therefore
no longer the sampled interval alone: a circle that leads one burst and trails
the next also waits that burst's spread. Past `kMaxCirclesPerBurst` the deferral
multiplies the interval by `ceil(N / 11)` — it does not merely double it — and
the invariant would fail. It cannot be reached: the owner bounded the account
roster at `kMaxCirclesPerAccount` = 10 on 2026-09-09, one circle below the burst
cap, refused at circle creation and at invitation accept
(`haven/lib/src/services/nostr_circle_service.dart`, the one seam both reach the
core through — and the only two operations the core CREATES a `circles` row from:
`create_circle_with_config`, which upserts through `CircleStorage::save_circle`,
and `record_processed_invitation`, which runs its own `INSERT INTO circles`.
`save_circle` has three further non-test callers —
`resync_circle_relays_from_mdk`, `add_members`, `remove_members` — and each
reads the row back with `get_circle` first and returns early when there is none,
so none of them can mint one. The gate also RESERVES the admitted slot
(`_reservedRosterSlots`), because the row exists only once the core write
returns: without the reservation simultaneous accepts each read the same
pre-growth roster). So this second scope is a bound on a variable the app itself
bounds tighter, and the arithmetic below holds for every roster a user can have.
What a roster past eleven WOULD cost is kept below, unchanged, because the
deferral code is still there and lifting the bound re-opens it verbatim.

With `PUBLISH_INTERVAL_JITTER_FRACTION_BP = 4_000` around a 2-minute nominal,
the sampled interval is uniform in `[72, 168] s`, so its ceiling is 168 s. Add
the burst spread a circle can move across — at most `kPublishStaggerMaxSpread`
= 30 s, and `maxSpreadFor(11) = 30 s` exactly, which is what fixes the cap at
eleven — and `δ_max = 168 + 30 = 198 s` for any roster the burst does not
defer. The TTL is the constant `LOCATION_MESSAGE_RETENTION_SECS = 228 s`. Thus
`τ = 228 s > δ_max = 198 s` ✓, with 30 s left for propagation and clock skew —
one whole `kTtlNetworkBufferSeconds`, i.e. half of the `2 × 30 s` the constant
is built from; the burst spread is what now spends the other half. Swept over
**every** admissible burst size
rather than asserted at one point, with an anti-vacuity assertion that one more
circle than the cap breaks it, by `the no-gap invariant holds across the WHOLE
admissible range, with the disclosed propagation margin intact`
(`haven/test/services/publish_stagger_test.dart`).

**What a roster past eleven costs — out of reach since 2026-09-09, and kept
here because the code that would produce it is.** The burst slice is
strict round-robin (`_takeBurstSlice` takes `kMaxCirclesPerBurst` per tick and
rotates), so a deferred circle's worst service period is `ceil(N / 11)` bursts
rather than two at every roster: **N = 12…22 → 2** sampled intervals (144 s
best, 240 s mean, 336 s worst — and **366 s** once the burst-position
differential is added, because a circle may lead one burst and trail the one two
ticks later, a whole `kPublishStaggerMaxSpread` apart); **N = 23…33 → 3**
(216 / 360 / 504 s); **N ≥ 34 → 4 or more**, where even the *best* case (288 s)
exceeds the 228 s retention on **every** publish rather than on some. Most
deferrals therefore leave a peer's marker expired at the relay *before its
replacement is created*, and past thirty-three all of them do.

That ladder is **pinned rather than left as prose**, in two halves. The
round-robin period itself is swept over *both* sides of every rung (11, 12, 13,
22, 23, 24, 33, 34) by `a deferred circle waits ceil(N / kMaxCirclesPerBurst)
bursts` (`haven/test/providers/location_publish_scheduler_provider_test.dart`),
which drives real ticks and records which burst served each circle, so it fails
if the slice size or the rotate moves; and the seconds those periods are quoted
in are read off the cadence constants by `and past the cap, the deferral ladder
in SECONDS` (`haven/test/services/publish_stagger_test.dart`), which also pins
the two retention crossings — the best case still inside 228 s at two bursts,
and past it at four.

**One limit on that quotient**, not visible from the arithmetic and stated here
rather than left to be discovered: the cap bounds what the scheduler *hands
over*, not what a background pass publishes — while the iOS sink is installed, a
tick arriving inside a running burst folds into it
(`BackgroundBurstCoordinator._joinable`) rather than opening a socket of its
own, so one pass can carry two slices and
publish more than `kMaxCirclesPerBurst`. That is reachable only at `N ≥ 12`,
i.e. already outside the roster this invariant is scoped to.

**The period is absolute, and this subsection used to say otherwise (corrected
with the mechanism, 2026-09-09).** It described the rotation as cleared by every
`stopScheduling()` — a per-**continuous-run** period — and concluded that a
circle past the first slice on a device that backgrounds often has an
**unbounded** gap. The resets were fixed at the source: `_rotation` now outlives
`stopScheduling()`/`startScheduling()` **and** outlives an emission reporting
nothing eligible, and a roster read that fails is no emission at all
(`circlesProvider` fails, and the scheduler keeps the roster it holds), so
neither a backgrounding nor a failed roster read re-phases whose
turn it is. Three tests in
`haven/test/providers/location_publish_scheduler_provider_test.dart` hold it: `a
deferred circle is not deferred again by every resume`, `a transient empty roster
emission does not re-phase whose turn it is`, and `a roster change keeps
survivors' places in the queue`; and the guard
`scripts/ci/check_publish_rotation_fairness.sh` pins the structural half — the
rewind at exactly ONE site inside `build()`, and the survivor merge below the
empty-roster guard rather than above it.

**Absolute, but a period of TURNS — and a turn is a SELECTION, not a publish.**
The rotation advances when the tick FIRES, ahead of the chain, the publish
window and the sink, so a slice can lose its turn without publishing anything:
the window refuses it (no identity, the disclosure not accepted, a fix that
timed out), the app pauses under it, or the iOS coordinator drops a queued
burst. The health model is told — a refused window is attributed to every circle
waiting on it — the queue is not, so the circle waits its whole period over
again: one more burst at `N ≤ 11`, which puts its gap at up to 336 s against the
228 s retention, and another `ceil(N / 11)` bursts past the cap. So the ladder
above is the period between a circle's TURNS and a lower bound on the period
between its publishes, never the latter on its own.

What still rewinds the queue is `build()` — a fresh container, or the invalidate
in `IdentityNotifier.deleteIdentity` — and a process restart, which does not
persist it. Because the roster keeps `filterPublishEligibleCircles` order
(`getVisibleCircles()` orders by `updated_at DESC`), that rewind returns to the
**same** head and re-serves the same first slice: a deterministic re-service,
not a re-phase. And the tail's gap across such a boundary is bounded by how
often the app resumes rather than unbounded, because the deliberately
**uncapped** one-shot burst (`locationPublisherProvider`) fires on cold start,
on the motion trigger, on accept/create and on **a resume more than 30 s after
the last one** — `MapShell`'s resume debounce sits ABOVE its invalidate, so a
glance inside that window is not a trigger. **That cover stops being a promise
at twenty-one circles**, which is where the one-shot's own spread outlasts
`kLocationPublishOverlapGuard`: the next trigger's `invalidate` marks the burst
in flight superseded and it stops where it stands, the replacement re-shuffling
from the start, so the abandoned burst never reaches its tail. Past twenty
circles "every session publishes to every circle at least once" — which this
paragraph asserted flatly until 2026-09-09 — would be a probability, not a
promise; that too needs `N ≥ 21` and is out of reach at
`kMaxCirclesPerAccount`.

**Two baselines, because they answer differently.** Against an **uncapped
coalesced** burst the hole opened from the twenty-second circle up
(`168 + 3 × 21 = 231 s`) and the cap moves it to the **twelfth**. Against the
**actual predecessor** — per-circle schedulers, where δ was each circle's own
sampled interval, ≤ 168 s at every N, with no spread and no deferral — there was
**no hole at any roster size** and the full 60 s (`2 × kTtlNetworkBufferSeconds`)
of margin was intact. So this is a regression at **every N ≥ 12** for the hole,
with **no upper bound**, and at **every N ≥ 2** for the margin (60 s → 30 s). It
was taken deliberately (owner decision 2026-09-08, option (a)) because the cap is
what makes the burst's own span, its single shared GPS fix and
`kLocationPublishOverlapGuard` hold for **every** roster instead of only for
small ones. The hole is structural, not a defect to fix in the scheduler: `n`
events more than `kPublishStaggerMinGap` (2 s) apart cannot fit inside the 60 s
the retention leaves above the cadence ceiling once `n > 31` — a *different*
bound from the service period above, because it is about ONE burst's spread
rather than how many bursts a circle waits — so past about thirty-one circles no
arrangement of the publishes closes it at all. Closing both needed a **roster
bound or a longer retention**; the owner took the **roster bound** on
2026-09-09 (`kMaxCirclesPerAccount` = 10), which moves the whole `N ≥ 12` half
from live to latent-behind-a-bound without touching the wire. **The `N ≥ 2`
margin halving is NOT closed by it** — the burst spread still spends one
`kTtlNetworkBufferSeconds`, so this invariant runs on 30 s of propagation and
clock-skew margin where the per-circle predecessor had 60 s, at every roster
from two circles up. That is the residual this entry still carries; the
`ceil(N / 11)` ladder is no longer one. The arithmetic is on
`kMaxCirclesPerBurst` and `kMaxCirclesPerAccount`
(`haven/lib/src/services/publish_stagger.dart`), and the refusal, per entry
point, in `haven/test/services/nostr_circle_service_roster_bound_test.dart`.

Four **realized**-gap terms sit outside the scheduled bound above, and are
stated where they arise rather than folded in here. Two are **head** terms that
do not scale with the roster: the Android foreground service publishes on a
platform delivery that arrives a TTFF late (worst case 248 s on API 23–30, swept
per regime in `haven/test/services/background_fix_request_test.dart`), and the
iOS burst head — connect, backlog wait and one-shot fix — adds up to 40 s before
the burst's first publish. **Both of those head terms cross the retention, and
this paragraph used to say so for only one of them** (corrected 2026-09-09). The
heads themselves do not scale with the roster; the iOS CROSSING does, because the
head varies between bursts and so enters the realized gap as a differential *on
top of* the burst spread: `168 + 40 + spread` reaches 235 s at four circles and
238 s from five up, where the spread saturates. So iOS is inside 228 s only up to
three circles, and neither crossing is covered by the 30 s this invariant
reserves — both are realized terms outside its scheduled bound, stated on
`haven/lib/src/constants/location.dart`. The **third scales with N**, and it is the one
coalescing introduced: the pass is serial, and the stagger buys separation *on
top of* each publish rather than inside it. The foreground `_pacedPublish`
measures the gap from the previous publish's **start**, so the span is
`Σ max(gap_i, dur_i)`; the background pass awaits the gap **after** the previous
publish returns, so it is `Σ (dur_i + gap_i+1)` — strictly additive. One publish
is priced at `kBurstPublishBudget` (10 s), so at the largest burst a bounded
roster can produce the realized span reaches ≈90 s (foreground shape) or ≈120 s
(background) — ≈100 s and ≈130 s at the cap one circle further — against a
**scheduled** 30 s spread. It lands twice: once in a deferred circle's realized
gap, and once in Cost 2's duration-shaped circle-count estimator. The **fourth**
is a third head term, on Android and on one path only (added 2026-11-16): a
pause caused by Haven's own photo picker or crop editor holds the MLS session
for up to `kSystemActivityHandoffGrace` = 20 s, an owner-chosen bound counted
from the trip's first pause, before the foreground service is told to take
over, so their result can be saved (`haven/lib/src/services/system_activity_excursions.dart`).
Nothing publishes meanwhile, so the gap that spans such a pause grows by up to
20 s — until the resume publishes, or, for a user who leaves Haven from inside
the picker or editor, until the service takes over: `198 + 20 = 218 s` on the
scheduled worst case before the service's own fix head, which then has 10 s of
the 30 s margin left, so any head over 10 s crosses the retention. A task
removal (a Recents swipe) inside the grace costs more: Haven's
Flutter engine is destroyed right after `detached`, so the hand-off never
reaches the write that tells the service to take over, and the service does so
only once the foreground stamp goes stale and its watchdog next looks, 72 to
about 216 s after the pause.
All four are documented on `haven/lib/src/constants/location.dart`.

The 60 s figure is the constant's own derivation (`168 + 2 × 30`), and it is pinned
in **both** directions by `narrowing_the_retention_would_strand_a_returning
_member` and `widening_the_retention_would_outlive_the_disclosed_expiry`
(`tests/privacy_copy_ties.rs`), which read the Dart ceiling rather than
mirroring it — so widening the publish jitter without widening retention fails
loudly instead of silently reopening the gap.

`RECEIVER_EXPIRATION_GRACE_SECS = 60 s` is clock-skew slack in Haven's own
reasoning about how long a relay can still serve an event (the stored-input
sweep's horizon); it drops nothing and is **not** load-bearing for gap
coverage.

Cost: relay-side residency is a constant 228 s, shorter than the retired
design's `[198, 396] s`. The traffic cost of the 2-minute cadence is accepted
for the UX improvement (worst-case viewer staleness ~3.5 min for scheduled
publishes, sub-minute via the motion-triggered path).

The two-timestamp correlation residual this subsection used to file as a
follow-up is **narrowed, not closed**. `expiration − created_at` is no longer
sampled, so the joint distribution the retired design leaked is gone. It is not
"the same constant on every application 445": it is the same constant on every
445 THIS device sends into a circle whose declared window is absent, zero or
≥ 228 s, and the group's own value where that is shorter — which the retention
section above enumerates, and which the bound made a supported case rather than
an impossible one. A relay therefore still reads one bit per sender per circle:
which of those the sender is in. That is the `TTL-FINGERPRINT` widening, filed
there; what is genuinely closed is the *skew* leak, not the *correlation* one.

Even the narrowed form depends on the engine binding the outer `created_at` to
the inner one it derives the expiration from — pinned only incidentally, by
`seal_location_attaches_group_retention_expiration` and
`a_shorter_group_policy_reaches_the_wire_as_declared` comparing against the
OUTER `created_at` (`src/circle/manager.rs`). An engine change that decouples
the two would re-open the skew leak, and would do so silently.

### Relay-observable metadata and correlation (accepted)

Beyond event *content* (which is E2E-encrypted) and the timing mitigations
above, a curious or malicious relay still observes connection- and
protocol-level metadata. The following are **accepted** residuals — none
expose location, usernames, or key material, but they are documented so the
threat model is honest:

- **Relay-session linking.** Haven runs at least TWO long-lived `nostr-sdk`
  clients per process — the live-sync engine's receive client and the publish
  pool — plus the inbox socket's, the pool the session's own sends ride
  (`CircleManager::drive_pool`), and one more for every isolate that builds its
  own, so a shared relay can see several connections from the foreground
  isolate alone and can join them by
  source address with no protocol help (the accepted deviation `RC1` records
  this; "one client per relay" was the older, wrong framing).
  A relay that serves *both* a user's gift-wrap inbox (kind 1059 REQ
  filtered by `#p = <user pubkey>`) and that user's group messages (kind 445
  by `#h = <nostr_group_id>`) over the same connection can correlate the real
  identity pubkey with group membership by connection continuity — even
  though kind-445 events themselves carry only ephemeral author keys.
  Protocol design already separates inbox relays (1059) from circle relays
  (445), so this only bites when the *same* relay serves both roles for a
  user. Until 2026-10-31 that was the default: a new circle took the invitees'
  inbox relays, on a default install the same three seed relays as the user's
  own inbox. A circle created since then without named relays takes its relays
  from the location pool, never one on its creator's own lists and, while
  enough others are left, none an invitee lists (*The location relay pool*
  above), so on default lists the join no longer applies to it. It still
  applies to every circle created before that change, to circles other clients
  create, and wherever a member's own lists name one of the circle's relays — a
  user who later adds one to their inbox (the exclusion is applied at create,
  not retroactively), an invitee the pick had to fill from, or a member added
  later. Full mitigation needs per-fetch ephemeral connections or onion
  routing (out of scope for v1). Since M11 (live-sync enabled by default) the
  engine holds this as a **standing** connection rather than a per-fetch one
  while the app is in the **foreground**, on both platforms, so the `#p`↔`#h`
  same-socket correlation is continuous for as long as that socket is held.
  Backgrounded it is not held: on Android the pause stops the engine in either
  toggle state, and on iOS with background sharing on the engine is paused
  between publishes and the two filters ride one bounded burst per publish tick
  — the same-socket join is then per-burst rather than continuous, and the
  inbox filter rides only every `INBOX_BURSTS_PER_REQ`-th burst. Both are set
  out in the **Persistent receive connection** bullet immediately below.

- **Persistent receive connection (live-sync engine).** Haven holds a standing
  WebSocket to your configured circle/inbox relays while the app is in the
  **foreground**, on both platforms. It no longer holds one while the app is
  backgrounded, in either toggle state, on either platform — that changed on
  Android with the P1 power phase and on iOS with P4. On **iOS while background
  location sharing is enabled** (an opt-in) the CoreLocation session keeps the
  process executable, and the engine spends the background window PAUSED between
  publishes: each publish tick opens one bounded burst and closes it again, so a
  circle relay sees the device present at the burst instants and absent between
  them. At the BURST instants, not at the instants its own kind-445 reveals: one
  burst re-anchors every circle and connects the whole relay union while only
  the circles then due publish, and a burst whose publish window refuses sends
  nothing at all. That is stated in full,
  with the residuals it carries, under **"iOS background sharing: presence only
  at publish instants (P4)"** at the end of this section. The foreground socket
  is not idle: the pool pings every 55 s per relay
  (`nostr-sdk` 0.45.6, `relay/constants.rs:27` `PING_INTERVAL`), so a
  foregrounded client is a continuously present, continuously observed one. That
  55 s ping is the **engine** pool's alone, and deliberately so — it is the
  only traffic on a socket that holds standing REQs, and without it a
  dead-but-open relay would go unnoticed until the 15-minute health tick (which
  is itself foreground-only, see the P4 subsection). Since P1 the **publish**
  pool sends no keepalives at all and closes within 70 s of the last publish
  (the module-level `publish_relay_options` in `relay/manager.rs`:
  `ping(false).reconnect(false).sleep_when_idle(true)` with a 10 s idle timeout
  polled once a minute inside each relay's own connection task, so a
  socket closes 10 to 70 s after its last send, and about 60 s after it when
  the publish is a single event), and every fetch primitive leaves
  no subscription registered
  behind it, so nothing holds that socket awake between bursts. A relay in the
  publish set therefore sees a device present at the publish instants and
  absent between them, rather than continuously — pinned by
  `INV-R-PUBLISH-POOL-NO-KEEPALIVE` and
  `scripts/ci/check_engine_client_options.sh`. On **Android** the engine is
  STOPPED at the pause, in BOTH toggle states, since the P1 power phase: with
  background sharing **ON** pausing the app stops the engine before the MLS
  session is handed to the foreground service (`MapShell._handOffMlsSession`;
  after up to 20 s when Haven's own photo picker or crop editor caused the
  pause, the engine still stopped at once) and the service isolate never opens
  one; with background sharing **OFF** the
  pause path stops it through `MapShell._stopLiveSyncBounded()`, which
  deliberately does not release the Rule-14 guard because no isolate reclaims
  it, and the resume heal restarts the engine. So a backgrounded Android device
  holds no receive connection at all — where it previously went on holding one,
  and on being observed, until the OS froze the process. The publish client is
  a separate socket with a separate policy and is shut down on the same pause
  path (`MapShell._shutdownPublishPool` → `NostrRelayService.shutdown` →
  `RelayManager`, not the engine's `build_engine_client`); on the iOS burst
  branch that shutdown is the last link of the burst teardown. Wherever the
  receive connection is absent — Android backgrounded in either toggle state,
  iOS with background sharing off, or either platform once the OS suspends or
  freezes the process — background delivery falls back to the short OS-wake
  sweeps described under "Scheduled background wakes (M7)" (which receive,
  on Android carry a leave on, and make a commit only where permitted to send),
  which connect briefly and shut down. On iOS with background sharing
  **on**, delivery between bursts is the next burst, and those OS-wake sweeps
  take over only once the OS suspends the process. One case in that enumeration
  is NOT an OS-discretionary wake and is called out because it is materially
  different: in a **rollback build** (`liveSyncEnabled = false`) on iOS with
  background sharing on, there is no engine to pause, and
  `MapShell._startIosBackgroundReceiveTimer` — whose only guard is
  `if (liveSyncEnabled) return;` — arms a 90 s `Timer.periodic` that runs the
  catch-up sweep for the whole background window. That is a
  fixed-cadence background presence signal on the publish pool's own
  connections, not a wake the OS chose the timing of, and it exists only on the
  flag-off path. A
  relay learns **that you are online, and which circles you watch, for as long
  as that connection is held** — a continuous presence signal the previous
  short-poll model exposed only in bursts; this is irreducible while a live
  connection is held. Your circle subscriptions (`#h`) and your invitation
  inbox (`#p`, keyed to your stable public key) ride separate connections,
  and the inbox one answers a relay's NIP-42 challenge with your identity key
  ("The live plane's inbox socket"), but both leave from the same device
  address at the same times, so a relay that is in **both** a circle's relay
  set and your inbox relay set can still link your public key to that circle
  for the session. We
  minimize exposure by: (a) connecting **only** to relays you configured (never
  a discovery/default relay — the engine client sets no `.gossip(...)`, so
  NIP-65 gossip is off, PSI-8); (b) scoping subscriptions to exactly your
  joined circles and dropping a circle's subscription the moment you leave; (c)
  closing all subscriptions and the socket on logout; (d) deriving subscription
  IDs from a **per-session random salt never written to disk**
  (`generate_session_salt`, an ephemeral `Zeroizing<[u8; 16]>`), so a relay
  cannot link your subscriptions across app sessions (PSI-2); and (e)
  **never answering a NIP-42 challenge** on the connections that carry your
  circle subscriptions (the client holds no authenticator and its policy
  refuses the answer), so your signing
  identity is never sent to a relay over them; only the inbox socket answers
  a challenge, and it carries the `#p` REQ alone. The live engine's **receive client publishes
  nothing**: what the live session sends — the commits the engine makes for a
  departure, the post-join self-update, a leave's proposal, and anything
  recorded and sent again byte for byte — is sent by MDK's runtime through
  Haven's transport on a publish pool of its own, every kind 445 under an
  ephemeral key. Away from the foreground a drive begins one only where its
  caller was permitted to send and nothing has ended that since; otherwise a
  burst or the foreground service's cycle only finishes what was begun (a
  recorded commit sent again, unless the token has ended, or confirmed on a
  stored acknowledgement). An
  iOS burst, the foreground service's cycle and the Android OS wake each carry a
  leave on (see "Scheduled
  background wakes (M7)"); a resubscribe re-issues REQs and publishes nothing.
  The engine pool's client never holds your private
  Nostr signing key — the inbox socket's holds it only inside `Nip42Signer`,
  which signs the answer to a challenge and nothing else — and neither sends
  key material or your real MLS group
  identifier over the wire (only the pseudonymous `nostr_group_id`). To also
  hide your IP / online-presence from the relay operator, run Haven behind a
  VPN or Tor (e.g. Mullvad).

- **Stable `h`-tag traffic analysis.** `nostr_group_id` is a permanent
  per-circle identifier. A relay can track a circle's message volume,
  cadence, and approximate membership (by counting distinct ephemeral author
  keys over time). The ephemeral-key-per-message design prevents *sender*
  attribution, and the jittered publish cadence (above) blunts timing
  analysis, but the `h`-tag linkability itself is a MIP-03 constraint with no
  app-layer fix.

- **Superseded commit during multi-admin convergence.** Under concurrent-commit
  convergence (engine-owned `CommitOrderingKey` branch selection since the Dark
  Matter cutover; previously the M6 settle window — active whenever the
  live-sync engine is on, the default since M11), two admins committing from
  the same epoch each publish their commit before branch selection resolves, so
  the group deterministically adopts the winner instead of forking. The losing
  admin's commit is therefore
  briefly observable on the relay before it is superseded. This reveals only
  that *a concurrent-admin race occurred* (an extra same-epoch `kind:445` under
  the circle's stable `h` tag) — never the membership target, which lives inside
  the encrypted MLS commit, not the relay-visible tags. It is the same class of
  metadata as the stable-`h`-tag and ephemeral-author-counting residuals above.
  The same applies to the receiver-side path: multiple members' engines
  auto-committing the same peer `SelfRemove` (`PublishWork::AutoPublish`) each
  publish their commit during convergence — another superseded same-epoch commit
  on the relay, never the membership target. **What follows a process kill
  between publish and confirm on that path is the same commit sent again**: the
  runtime records every commit before its transport is called, so a later hold
  sends it again, byte for byte, and never rolls it back while a relay may hold
  it. A background hold makes one only where its caller was permitted to send:
  until then, or the first foreground drive, the eviction stays due
  (residual 4 below).

- **Incremental subscribe/unsubscribe REQ shape (live-sync engine).** When the
  live-sync engine is on, a circle added mid-session (create / accept an
  invitation) is subscribed as its OWN dedicated `kind:445` REQ — a "dynamic
  singleton" with its own subscription id and its own `since` — rather than being
  folded into an existing multiplexed `#h` bucket, so it does not collapse the
  bucket's shared `since` and replay every co-subscribed circle's history. Two
  relay-observable, strictly-transient residuals follow, neither of which exposes
  location, identity, key material, or the real MLS group id:
  - *Retained idle socket after a leave.* On leaving a circle, the engine CLOSEs
    that circle's REQ (dropping its `#h` from the wire filter — the drop-on-leave
    property is preserved), but it deliberately does NOT `remove_relay` the
    relay from the pool: a `remove_relay` could disrupt the shared pool and race
    an in-flight receiver-side convergence publish over that relay. So if the
    left circle's relay was unique to it, an idle own-relay socket (no active
    REQ) lingers until the next session teardown — logout / full-session
    restart / background-resume re-anchor — clears it via `client.shutdown()`.
    The relay learns only that an authless connection it already had stays open a
    while longer; the left circle's `#h` is no longer on the wire.
  - *Singleton REQ-count accumulation.* Until the next full session start
    re-buckets the whole set, `N` circles that share a relay set and were added
    incrementally appear as `N` separate REQs on that relay instead of one
    multiplexed bucket. Only the REQ *count* grows; the set of `#h` values the
    relay sees is unchanged, and it is still one socket per relay (no new
    connection, no amplification regression). This is the same class of metadata
    as the stable-`h`-tag residual above (PSI-8 / §H2 own-relays-only accounting)
    and self-heals on the next full `start_session` / background-resume, which
    re-folds the singletons back into their relay-set buckets.

- **Relay-list rotation trail.** When Haven unpublishes a relay-list category
  (kind 10050 inbox / kind 10002 NIP-65 KeyPackage-discovery list — the latter
  replaced the kind-10051 KeyPackage-relay list at the Dark Matter cutover) —
  e.g. after the user edits their relays — its unpublish path emits a NIP-09
  kind-5 deletion (signed by the identity key) alongside the empty replacement
  event, so a relay that retained the old list learns the change history. The
  one-time cutover retraction of the retired kind-10051 (empty replaceable +
  kind-5), which Haven no longer makes, left the same class of trail
  where it ran. This reveals nothing beyond what the
  relay-list events already exposed; the deletion is a best-effort tidy-up for
  cooperative relays (`relay::publishers::build_nip09_deletion`).

- **KeyPackage residue.** Since the Dark Matter cutover, KeyPackages are
  NIP-33-addressable kind-30443 events: a republish into the same stable `d`
  slot supersedes the previous one in place, so routine maintenance does not
  accumulate current-format KeyPackages on relays (this closes the old
  Finding-A2 accumulation gap for the new format). A slot id that is not 64
  lower-case hex digits, kept from an earlier version, is given up once at the
  upgrade: the next package goes into a fresh conformant slot, so such an
  account shows two coordinates until the relay drops the old event, which
  Haven does not retract. What stays on relays is content-free: a superseded
  package exposes an init key already bound to the identity pubkey, the old
  coordinate which version first published the account, and a retired kind-443
  event or kind-10051 list is left as it is.

- **Client fingerprint.** The relay WebSocket handshake carries `nostr-sdk`'s
  default `User-Agent` (`nostr-sdk/0.45.6`). This is **not** unique to
  Haven — every `nostr-sdk` client of that version sends the same value — but
  it narrows the anonymity set from "all WebSocket clients" to "nostr-sdk
  clients of version X". Suppressing it depends on upstream `nostr-sdk`
  support for overriding the header.

#### iOS background sharing: presence only at publish instants (P4)

Since the P4 power phase, a backgrounded iPhone with background location
sharing **on** no longer holds the live-sync engine's socket for the whole
background window. The claim, in the only form that is true — read it with the
twelve residuals below, every one of which is scoped against it:

> While backgrounded on iOS with sharing on, Haven opens a relay connection only
> at its own publish *ticks*, and between them holds no standing subscription and
> no socket it asked for.

Read "publish tick", never "publish": one tick opens **one burst**, and a burst
re-anchors *every* circle, connects the *whole* relay union, and — since
`PUB-COALESCE` — publishes every publish-eligible circle rather than the ones a
per-circle schedule made due. What a burst is still not is a per-circle event,
what it still does not do is guarantee a send at all, and what it now *adds* is
a duration that scales with the circle count: all three are residual 11 below.

Each publish tick runs one bounded **burst**, in the isolate that owns the MLS
session (Security Rule 14): where its caller was permitted to send, run one
drive that may send what a circle owes for a first time; re-issue every REQ at
its persisted cursor, wait for
the stored replay to land (`BURST_BACKLOG_WAIT_SECS`, per `(relay,
subscription)` endpoint) so a peer's commit received here is applied *before*
this device encrypts its own location, publish, fold any due KeyPackage /
relay-list maintenance onto the warm publish pool (only while permitted to send:
otherwise neither asks a relay, and a list answers `AwaitingForeground`), settle
(`COMMIT_SETTLE_WINDOW_SECS` from the last commit activity, capped by
`BURST_SETTLE_CAP_SECS`, which bounds idle follow-on activity only and never an
in-flight publish), pause the engine, drain any commit-critical publish still on
the shared publish pool (uncapped, Security Rule 13), close that pool. The pause
CLOSEs every REQ, sweeps any that a partial `unsubscribe_all` left registered, drains
what is already downloaded through a marker rather than forgetting it, waits
uncapped for every in-flight publish, and only then terminates every relay —
`client.disconnect()`, re-read and re-asserted, never `client.shutdown()` — so
that where the termination converges, the pool's per-relay connection
task and its 55 s pinger exit with it.
Each of those links except the Rule-13 wait is bounded
(`RELAY_LIFECYCLE_OP_TIMEOUT`) and logs-and-proceeds on expiry rather than
refusing to finish, and the drain is best-effort: on a dead ingest worker or an
unacked marker the router is cleared directly and the undrained backlog is
re-downloaded by the next re-anchor.

**The live pools never retry; the session re-dials** (owner-directed
2026-12-15). Every relay of the engine and inbox pools is registered with
`RelayOptions::new().reconnect(false)` (`live_relay_options`, through
`register_live` alone; `scripts/ci/check_engine_client_options.sh` check 13),
so its connection task makes one dial and exits when that connection ends: no
task sleeps on a retry and dials again behind a pause, a stop, a relay let go
or a rebuild. The session dials instead, and only ever a fresh relay object
(`dial_fresh`): an open rebuilds each relay whose connection ended
(`rebuild_ended`), and while the session is live the repair task re-dials one
whose connection ended (`RepairPlane::redial`; its first read, at the start,
finds one that ended before any monitor listened,
`a_relay_ended_before_the_monitor_listens_is_redialled`) — under the lifecycle
lock, never while paused or stopped, after `min(10 s × (1 + k/2), 60 s)` moved
by −3..=+3 s of `OsRng` jitter, `k` being the dials that failed since the
relay last connected (`redial_delay`; `redial_delay_mirrors_the_pools_schedule`,
`an_unpinned_redial_jitter_stays_within_three_seconds_either_way`). The pause
clears that schedule, so no re-dial scheduled before it is carried to the
resume, whose own open rebuilds and dials every ended relay. A relay whose
connection ended while live owes each REQ it held, group and inbox, the
`since` that REQ was last asked (`relay_floors`), recorded when the repair
task, a pause or a foreground open first finds it ended, so whatever asks it
next — the re-issue that follows its re-dial, or the next open — asks from no
later, and only that relay's own `EOSE` to a REQ asked from there or earlier
releases it (Security Rule 12; its tests are under "Circle changes and
locations: recorded by the runtime, resolved on proof"). Once a stop has raised
`shutdown` the re-dial dials nothing
(`a_redial_reached_once_a_stop_has_begun_dials_nothing`,
`a_stop_during_a_scheduled_redial_dials_nothing`). The step, the cap and the
jitter are the pool's own retry's (`calculate_retry_interval`); its `k`
counted a relay object's failed attempts over the object's whole life, where
the session's starts over each time the relay connects, so a relay with no
earlier failed dial is dialled as often as the pool's retry dialled it, and
one whose dials failed before it last connected waits from 10 s again when it
next drops, sooner than the pool's retry would have dialled it. One that
accepts and closes at once is dialled about every 10 s.

The termination therefore leaves one thing — a **dial asked for as the pause
begins** — a class of exception in its own right, alongside the foreground
handback (residual 5) and the cold launch (residual 9), and not a detail of
either. A dial already in flight is not it: `client.disconnect()` ends the
relay's attempt and writes `Idle` under one lock (`nostr-sdk` 0.45.6
`relay/inner.rs`, `stop_connection`), so a handshake that completes afterwards
is dropped unused and never reads `Connected` (`accept_connection`), though its
DNS query, SYN or handshake may already have left the device. What one round
cannot end is a dial asked for after it. `terminate_all_relays` therefore
re-asserts up to `RELAY_TERMINATE_ROUNDS` times and, on non-convergence, warns
with a **count only**; `run_monitor`'s radio-off watch cuts every socket that
comes up in the pools after that, and `LiveSyncCore::unrequested_connections`
is how many there were. A non-zero count is the honest reading of this promise,
not a contradiction of it.

A pause that has nothing to send runs that same teardown on its own, so the gap
before the first burst is covered too. The three **relay-contacting** Dart
maintenance timers — KeyPackage, relay-list and the 15-min subscription-health
tick — are foreground-only on this branch: `suspendForBackground` cancels all
three at the pause, health is gated again where it fires and the other two at
arming only. The burst *is* their repair, at 72–168 s rather than 15 min — of the
KeyPackage and the relay lists only where it is permitted to send. The
fourth timer is **not** foreground-only in that sense; it is residual 2's second
case. Pinned by `INV-R-BACKGROUND-PRESENCE-ONLY-AT-PUBLISH` and
`scripts/ci/check_engine_client_options.sh` — which gates the pause body's
*shape* (no `forget_*`, no literal `client.shutdown()`, no timer inside
`terminate_all_relays`, the FFI forwarding, the publish pool holding no REQ) and
not the order of its steps; see that invariant's `residual` for what CI does and
does not hold here.

What a relay learns depends on its role. A **circle** relay sees the device
present at every **burst** instant and absent between them. Since
`PUB-COALESCE` that presence **coincides** with the `kind:445` it carries on
essentially every burst — one burst publishes every publish-eligible circle — so
what is left over is not a fraction but two things, both of them residual 11:
the four narrow classes in which a REQ/CLOSE arrives with **no** `kind:445` for
the circle it re-anchored, and a burst **length** that scales with the circle
count. An **inbox-only** relay, one holding this
account's `kind:10050` inbox but none of its circles, carries no `kind:445` at
all: where it used to see one continuous socket it now sees a REQ/CLOSE pair
every 72–168 s (the 120 s nominal cadence, jittered by ±40 %), which is itself
the inference *"this pubkey is background-sharing right now"* for that relay
class alone. The lever is
`INBOX_BURSTS_PER_REQ`, the number of background bursts between two inbox REQs:
raising it so that `k × kLocationUpdateInterval ≥ 10 min` removes the cadence
signal at the cost of up to that much background invitation latency, which is an
accepted decision (OD4-b) currently blocked on a separate defect. At the shipped
value of that constant the inference stands, and it is accepted here rather than
mitigated.

Twelve residuals, none of them optional:

1. **72–168 s is the stationary cadence, not a ceiling, and the motion trigger
   publishes outside the burst plane.** A movement-driven publish goes out
   through the location publisher rather than through the burst coordinator and
   issues no REQ, so it is a publish instant holding no subscription and the
   sentence above survives it. Two things it does change. Its socket is the
   publish pool's, which the burst plane does not own: it is closed by the next
   burst's teardown, or failing that by the pool's own idle sleep, which is
   **10 to 70 s after the last send** by construction — a 10 s idle timeout
   polled once a minute from inside the connection task — not "within seconds". And while the user is
   moving, the floor between publishes is `kLocationPublishOverlapGuard` (60 s),
   so 72–168 s describes a stationary device and never bounds how often a
   backgrounded one connects.
2. **"No relay traffic between bursts" — never "no timer wake", and the
   periodic one is not gone either.** Two cases, both CPU-only and neither
   contacting a relay. (a) A subscription repair armed *before* the pause keeps
   the deadline it already had and fires once, up to `BACKOFF_MAX_SECS` (30 s)
   into the pause — up to the jittered `GATED_BACKOFF_MAX_SECS` (an hour) for
   an inbox REQ on the gated backoff; it finds the engine paused, re-parks,
   and arms no new deadline while paused — at most once per pause. (b) The public-profile
   anti-entropy sweep is the fourth `MaintenanceSchedulerNotifier` timer and the
   one `suspendForBackground` does **not** cancel: `_armProfileAntiEntropy` has
   no arming gate, the gate is inside `_runProfileAntiEntropyTick`, and the
   backgrounded branch *re-arms itself* before returning. So it keeps firing for
   the whole background window at ~45 min ±25 % — roughly 9–14 wakes over eight
   hours. It reaches no relay (the tick returns before
   `MemberProfileRefreshNotifier` is touched) and it opens no socket, so nothing
   above is falsified; what is falsified is "no periodic wake". Only the three
   relay-contacting timers are foreground-only, and only those three are what
   `foregroundGatedTimersArmedForTest` pins.
3. **`since` ≈ the previous burst is true of the GROUP plane only.** Each
   circle's REQ opens at its persisted cursor less
   `GROUP_RESUBSCRIBE_BUFFER_SECS`. The inbox REQ does not: every burst open is
   a re-subscribe, and a re-subscribe carries `INBOX_RESUBSCRIBE_LOOKBACK_SECS`
   (4 days), so at the shipped `INBOX_BURSTS_PER_REQ` every burst asks
   each inbox relay to replay **96 hours of gift wraps keyed on this device's own
   `#p`**, under a stable subscription id. Narrowing that window is not an
   available fix — NIP-59 backdates a wrapper by up to 48 h, a Welcome is sent
   again until 95 hours after its wrap's `created_at`, the last hour is the
   margin, and a wrap below the floor is lost *silently*, which is
   indistinguishable from an invitation that was never sent. The lever is the
   fold period, not the lookback.
4. **A crash mid-send does not wedge a circle.** Every commit is recorded by
   the runtime before a relay is asked, so a process ended between the send and
   its `OK` leaves a record that a later hold sends again, byte for byte, and
   that is never undone while a relay may hold it. A hold that may not send
   makes no commit: the eviction of a member who left comes due and stays due,
   nothing staged, until a hold that may — unless another member's eviction is
   applied first (`od4c_removal_deferral_e2e`,
   `live_plane_drive_e2e::a_started_session_and_a_burst_make_nothing_of_a_departure`).

   **What it detects.** A circle MDK halted is read as such on every circle
   read and after every restart, from MDK's persisted `unrecoverable` flag
   (`GroupReads::unrecoverable`; `CircleEngineState::Unrecoverable`;
   `RecoveryCause::Unrecoverable`;
   `od4c_removal_deferral_e2e::an_unrecoverable_circle_reads_as_such_from_the_open_by_its_pseudonymous_id`),
   and reads live again the moment an authenticated rejoin repairs it in place
   (`left_circle_e2e::a_rejoined_unrecoverable_circle_reads_live_again_in_the_same_session`).
   MDK sets the flag only on a missing retained anchor, a missing own-commit
   checkpoint or a frozen-pass integrity failure
   (`distributed_convergence.rs` 763-787, 1676-1697, 2347-2366), so it is
   authoritative: no second observation is waited for. Where the flag gates a
   commit or a roster stamp, a record that cannot be read counts as halted;
   where it is read for the user, it never fails the read, and a quarantined
   circle reads as quarantined. The pseudonymous `nostr_group_id` still
   reaches the bus as a refresh nudge when MDK announces a halt. No receive
   plane follows a halted circle, nor one MDK does not hold live in this
   process (quarantined): the sweep, a live session — whatever the app lists
   — and every NIP-77 pass leave it out (`CircleManager::routable_circles`),
   since it applies nothing it receives and its repair arrives on the inbox;
   its absence advances and ends nothing of it, so a circle the repair brings
   back is taken up from its cursor
   (`negentropy_e2e::no_plane_follows_an_unrecoverable_circle_and_its_absence_moves_nothing`).
   Its leave ends at once, as one at its bound does: MDK refuses every
   outbound intent on a halted group, so nothing could be sent for it
   (`left_circle_e2e::leaving_an_unrecoverable_circle_ends_at_once_and_sends_nothing`).

   **What remains.** (a) While an eviction stands due after a hold that may not
   send, that circle's sends are deferred, and its card says so. On a device
   whose owner rarely opens Haven that is a real gap in the circle's sharing.
   (b) A commit staged by a process that was killed before the runtime's record
   was written is told at the next open; a removal killed there holds its
   circle until it is asked again (tracker T-KILL-WINDOW).
5. **A teardown that stops at the foreground handback does not close the publish
   pool.** Each teardown link re-reads whether the foreground has taken the
   engine back and stops there rather than pausing an engine the foreground now
   owns; a teardown that stops before the pool shutdown leaves that pool open.
   Deliberate: the app is on screen and publishing over it, and forcing the
   shutdown at the handback would race the resume publish — the shutdown
   disconnects with no drain of *ordinary* publishes — and cost a cold reconnect
   at the moment the user is watching the map. It is bounded rather than
   open-ended: the next pause closes it, through the burst that pause drives or
   through the idle close it takes instead, and a teardown that outlives the
   widget still closes the pool handle captured at startup.
6. **The past-epoch outer peel rests on two of MDK's constants, both pinned.**
   The engine's epoch retention window (`DEFAULT_MAX_PAST_EPOCHS`) and the outer
   peel's `ConvergencePolicy::max_rewind_commits`, which a one-epoch-behind
   burst relies on, are each asserted equal to 5 by a unit test in
   `nostr/mls/open.rs` (`the_session_opens_with_the_pinned_policy`), so an MDK
   bump that moves either fails there.
7. **An account with nothing publish-eligible receives NOTHING while
   backgrounded.** The teardown runs at the pause instant even when no circle is
   eligible to publish — a fresh install, the last circle left, every circle
   still pending or not held live by the engine — and with no eligible circle there
   is no publish tick, so nothing reopens the engine until the next foreground.
   Gift-wrapped invitations (`kind:1059`) therefore arrive on resume rather than
   in the background, where the inherited foreground REQ used to deliver them.
   This is the intended trade — the alternative is an unbounded standing REQ for
   an account sharing with nobody, and the background-wake rules forbid a Dart
   timer to reach the inbox any other way — but it is a real change to the
   receive plane and is not presented as pure gain.
8. **The 60 s resume re-anchor throttle is bypassed on this branch.** A resume
   re-anchors whenever the engine is paused or a burst is still in flight, and
   after the teardown the engine is paused at essentially every resume here, so
   the throttle never fires. The bypass is individually correct — a paused engine
   held no REQ, so "the first re-anchor already covered that window" is false of
   it — but the cost recurs: a quick out-and-back (app switcher, lock and unlock,
   fetching a code) now costs a pause, a publish-pool reconnect and a 96 h `#p`
   gift-wrap replay each time, where before it cost nothing. Over a long
   background window the trade is clearly a win; over rapid app-switching it is a
   loss. A notification-shade pull is unaffected, because
   `AppLifecycleState.inactive` does not reach the pause path.
9. **A cold launch that backgrounds before its first engine start has been
   ISSUED comes up Live in the background.** The engine start is launched from
   the shell's startup tasks without being awaited, behind the install of the
   re-subscriber that owns it. A pause that lands while the start is in flight
   waits for it and pauses the session it produced. One that lands earlier
   finds nothing to pause, and on this branch the start then goes ahead —
   this process is the receiver, so a session is wanted — only started and
   unclaimed, with standing REQs and the 55 s pinger. Bounded by the first
   publish tick's own teardown in the ordinary case, and unbounded in residual
   7's case, where no tick is coming. The heal backstop cannot make this
   worse — the pause cancels it and only a resume arms it again — and it does
   not close it either. A session that DIES between bursts is started again
   by the next burst that finds none, straight into that burst
   (`start_session_into_burst`, decision 190), with the burst's measured
   budget.
10. **A teardown can cut a drive in flight on the publish pool.** The
    publish-pool shutdown disconnects with no drain of its own; what drains
    first is the teardown's. Three drain: the iOS idle close and the burst
    teardown await every driver entry in flight
    (`NostrRelayService.inFlightDrives`), up to the burst's capped rounds of
    drives that start meanwhile, and give up if that read fails (each read
    waits only for the drives in flight at it, each bounded by the core's
    own budget, so no chain of overlapping drives holds a teardown); the Android
    foreground service's teardown awaits a location's seal and send only
    inside its one bounded drain (`kBackgroundTeardownDrainBudget`) and every
    other driver entry unbounded after it
    (`NostrRelayService.inFlightNonLocationDrives`, decision 252) — waiting a
    location drive out would outlast the resume's handover budget and push it
    into a force-release — and it reads its stop before each step (its
    drive, each circle's leave carry-on, the roster read, the registration,
    the one-shot fix, each seal, each send, each fetch's relay request and
    each fetched event), and latches its relay service at the stop itself,
    before the drains (`NostrRelayService.latch`): from then on the service
    hands out no pool and opens none, so a step that slips past a read fails
    before it reaches a relay, and only a call that already held the pool
    runs on — any other driver entry until it ends, a location's seal or
    send only until the bounded drain gives up on it and the pool is shut
    under it (one lost sample; a commit it carried stays recorded and
    awaiting); an open already under way finishes, is handed to nobody and
    is shut with the pool. Nor does anything after the stop open a session
    or build a relay service: `_ensureAuxServices` (reached from a free
    guard's acquisition, a wiring repair and the start-up bring-up — a
    reclaim never calls it) builds none after the stop and shuts, never
    installed, one whose open straddled it, and every session open
    (`_openCircleManager`, a reclaim's included) opens none after the stop
    and hands back one whose open straddled it (Rule 14). Three do
    not drain: the iOS opt-out release (`MapShell.releaseBurstPlaneOnOptOut`),
    the pause that hands no burst the pool, and logout. Security Rule 13 is
    **upheld** in every case — the core confirms no commit without a relay's
    ack, and one a cut drive was carrying stays recorded and is sent again at
    the next wake — so the exposure is a delayed send, and for a location at
    most one sample, superseded by the next tick.
11. **A circle relay's REQ/CLOSE pair still does not coincide with this
    device's `kind:445` for its circle — in four narrow classes — and the
    burst now has a LENGTH that leaks the circle count.**
    `LiveSyncCore::resume_burst` re-anchors the whole stored live set — every
    `active.group_subs` entry — and calls `client.connect()` on the whole relay
    union, while `BackgroundBurstCoordinator._publishPass` sends to
    `_pendingCircles()`. Since `PUB-COALESCE` those two sets are the same set on
    essentially every burst: one burst publishes every publish-eligible circle,
    so a relay carrying circle B sees the REQ/CLOSE pair and this device's
    `kind:445` for B together. What remains is four classes, not a fraction.
    (a) The open precedes the publish *unconditionally*: if
    `openBurstPublishWindow` returns null — no identity, the prominent
    disclosure not accepted, location permission revoked, a one-shot GPS fix
    that timed out — or consent flips inside the pass, the pass clears the due
    set and returns, and the burst that already re-issued every REQ publishes
    **zero** `kind:445`. (b) The two sets are read from different places, and
    the subscription side is a **stored snapshot**. `resume_burst` re-anchors
    `active.group_subs`, which `subscribe_circle` and `unsubscribe_circle`
    mutate off a `circlesProvider` emission and the session's own routing
    follow mutates by itself — at every burst open, at every start, and
    whenever any plane moves a circle's row (`run_follow`). So the subscribed
    set is every **accepted** circle *as of the last foreground emission*
    (`LiveSyncResubscriber.groupsForCircles`), each listed where its row now
    routes, while the publish target is
    re-read **fresh** at seal time (`Publishing::seal_location` → `get_circle`,
    frozen into the location's record) and `filterPublishEligibleCircles` additionally excludes a
    circle the engine does not hold live (`CircleEngineState`: quarantined,
    disbanded, removed or `Unrecoverable`) — so such a circle, while it is still
    subscribed, is re-anchored on every burst and never published to at all, a
    permanent mismatch rather than a fractional one. (c) A send that fails or is
    held (the typed `SendHeld`), and the tail of a
    roster past `kMaxCirclesPerBurst`, which the burst itself defers to the next
    tick. (d) A circle-set change applied **during** the background window. A
    circle the user **left** while backgrounded is unlistened by the follow its
    leave wakes, but one dropped from the roster any other way keeps its `#h`
    REQ re-anchored until the next foreground emission. A **relay-set** or
    routing-id change applied while backgrounded no longer splits the pair: the
    burst open follows the row, and the relays the circle left keep a REQ for a
    day with no `kind:445` of this device's behind it.
    So the argument this section makes correctly for inbox-only relays ("a
    REQ/CLOSE pair is itself an inference") still applies to circle relays, now
    minus a correlation with a `kind:445` that is almost always there.
    **What coalescing added** is the burst's *duration*: the union connection is
    held across the whole staggered publish pass, so its connect→disconnect span
    grows with the number of eligible circles (saturating at
    `kMaxCirclesPerBurst`) and is a single-relay estimator of that count for
    every relay in the union — one carrying a single circle, and an inbox-only
    relay carrying none. That is registered as `PUB-COALESCE`, not as a lever:
    the levers here are `INBOX_BURSTS_PER_REQ` for the inbox plane only, and
    for the group plane nothing short of per-circle bursts, which would multiply
    connections by N, restore the per-circle wake cost OD3 removed, and is not
    proposed.
12. **A process the operating system launched in the background is not
    covered (open).** Everything in this section is about a process that was
    *paused*. On a device the lifecycle is never unset: both embedders seed it
    `detached`. But the binding reads it once, when `main()` initialises it,
    and a lifecycle message the engine receives before then replaces the seed
    with no dispatch. On iOS only a view controller in a scene's window sends
    one, and `AppDelegate` runs the engine at every launch before any scene
    connects: a background launch no scene connects to is sent none and reads
    the seed for its whole life. A later one is dispatched, every state on the way
    synthesised, to the observers registered at that instant
    (`ServicesBinding`, pinned by
    `haven/test/framework/lifecycle_synthesis_test.dart`): `detached` →
    `inactive` reaches an observer as `resumed`, `inactive`; `detached` →
    `paused` as `resumed`, `inactive`, `hidden`, `paused`. `main()` awaits its
    start-up work between initialising the binding and `runApp`, so the shell
    is normally not yet one of those observers. A shell therefore mounts under
    whatever the binding already reads, and its handlers run only for changes
    after the mount. Whatever it mounts under, the mount arms its publish
    scheduler, motion trigger, ownership heartbeat and hourly prune. Its
    start-up (`MapShell._runStartupTasks`) contacts relays only if the app
    reads `resumed` when it runs: otherwise the pool pre-warm, the KeyPackage
    publisher, a one-shot location publish to every circle where the
    location disclosure was accepted, the flag-off pollers and, five seconds
    later, a public-profile refresh and a retry of any own-profile publish
    left queued are owed to the first resume
    (`ForegroundStartUpGate`, driven through the binding in
    `haven/test/pages/foreground_start_up_gate_test.dart`). That debt is paid
    at the first resume, inside the resume's 30 s debounce too, once; and the
    lifecycle is read again after the await that opens the pool, so a pause
    landing meanwhile stops the rest of the contact and owes it, whole, to
    the next resume. Carrying on the leaves this device asked for
    (`_carryOnLeaves`) is part of that contact and reads the lifecycle again
    before each circle, so a pause stops it at the next circle — a call
    already under way runs to its end — and it also runs at every resume
    past the debounce; a burst, the Android foreground service and a
    WorkManager wake carry the rest on, claiming no foreground. What else the start-up runs
    regardless: the maintenance timers arm only in front, and the live-sync
    heal starts a session only where one is wanted.
    - Mounted under `detached`: no session is wanted
      (`MapShell.liveSyncWanted`) and no heal timer is armed; on iOS the
      mount also tells the location service it is not in front
      (`MapShell.foregroundActiveAtMount`), as no pause may ever say so. Where
      the gate takes a location launch's pause over the seed (below), the
      start a burst makes reads `paused` instead
      (`ForegroundStartUpGate.effectiveLifecycle`, until any lifecycle message
      arrives), so the iOS sharing-on burst starts its session; the
      re-subscriber and the heal still read the binding and want none. The first
      message after the mount is dispatched `resumed` first, so the resume
      handler runs with nobody looking — it opens the location cache, arms
      the foreground timers and the heal timer, re-arms the maintenance
      timers (on iOS inside that dispatch, so their arming gates pass),
      attempts a publish, runs the KeyPackage publisher and a profile
      refresh, and starts a session, which is not claimed for (the claim is
      read when the start holds its engine, and the lifecycle no longer
      reads `resumed` by then) — and pays what the start-up owed. Where
      that message is `paused`, the pause
      handler runs right behind the resume in the same dispatch, and this
      section applies, with residual 9 — the start can reach the engine after
      the pause's teardown, and the session then stands until the next
      burst's teardown. Where it is `inactive`, no pause runs: the session
      holds as in the next case, the heal timer ticks beside it, and the
      KeyPackage and relay-list ticks, gated at arming only, fire, and contact
      their relays only if their caller claims the foreground or, for the
      relay-list one, is permitted to send.
    - Mounted under `inactive` (neither the Android nor the iOS embedder sends
      `hidden`, so no binding rests on it at a mount there): the mount starts
      a session — unclaimed, staging nothing, arming no drive timer and no
      heal timer — that holds its group and inbox REQs and their sockets for
      as long as the process stays there, and the start-up's relay contact
      waits for the first resume. Nothing pauses the session while the process
      stays there, and its publishes are not bursts. They do not ask whether
      background sharing is on, since `inactive` reads as visible; in a
      process iOS reports as backgrounded the native stream refuses to start
      without it and no one-shot runs, so with sharing off there is no fix to
      seal. If the app leaves `inactive` for the background, `hidden` makes
      the departure, `paused` is dispatched and the pause handler runs then
      (iOS sends `inactive` from `viewWillAppear` whatever follows).
    - Mounted under `paused`: the shell takes the pause it was never
      dispatched (`pausedAtMount`). It stamps no foreground and, once the
      background-sharing consent has loaded (or 5 s after the iOS session
      arm began, if the platform has not answered it, with the consent still
      reading off — `kConsentArmBound`) — read earlier, the pause would take
      the branch of sharing off — runs the pause handler unless a
      lifecycle change has reached it since, so every branch's pause applies:
      on Android the heartbeat is cancelled and, with sharing on, the session
      handed to the foreground service; on iOS with sharing on the burst
      plane is installed and pauses what the start-up starts (residual 9: at
      the next burst's teardown), and a burst that then finds no session
      starts one into itself; with sharing off no session is started.
      The start-up's relay contact is owed to the first resume.

    The `inactive` cases are open on two axes only a device can settle: what
    the binding reads when the shell mounts, and where the launch settles.
    Closing them — starting a session only for a `resumed` that is not the
    synthesised one, or routing an iOS background launch with sharing on
    through the pause branch — waits on an owner decision, with one exception
    the owner decided on 2026-11-26 (OD-R1). A process iOS launched for a
    LOCATION event, with background sharing on and the current background
    disclosure accepted, takes the pause whatever state it mounted under:
    `ForegroundStartUpGate` reads the native `launchedForLocation`, then
    `MapShell.launchMayResume`, and takes the pause once those resolve unless
    a pause reached the shell first, which is handed the launch instead; the
    native side sets the flag at the process's first location delivery, which
    can land after that read, so each `locationLaunch` it then sends reads the
    launch again while no lifecycle change has reached the shell
    (`takeLaunchSession`); `admitPause` keeps a `paused` iOS then dispatches
    on top of it from running a second pause. Everything in this section
    applies to that process, its first burst included ("Scheduled background
    wakes (M7)" above). This is closed for location launches only: a location
    relaunch the current disclosure does not cover takes no pause of its own,
    and nor does a launch no location event reaches (a BGTask launch with
    sharing off, or one before its first significant-change fix), so both stay
    in the open cases above.
    Every mount state and both orderings of a dispatched pause against the
    launch's reads are driven through the binding
    (`haven/test/pages/foreground_start_up_gate_test.dart`). Host-side, the
    handlers dispatched back to back are run through `MapShell`'s statics;
    what a shell mounted under `inactive` starts and arms is read from
    source; what one mounted under `paused` does is driven through the binding
    (`haven/test/pages/foreground_start_up_gate_test.dart`), and that
    `MapShell` wires it so is pinned over the source
    (`haven/test/pages/map_shell_mount_lifecycle_test.dart`). No test, host or
    device, launches the app in the background, and that the seed is
    `detached`, that the engine replaces it until the binding first reads
    it, and that an iOS process no scene connects to is sent no lifecycle
    message, are read from the Flutter engine and framework source; the
    gate's side of both is driven through the binding
    (`foreground_start_up_gate_test.dart`: "a location launch no scene has
    connected to", "the native report of a location launch").

The complementary arm is simpler and is stated with it: on **iOS with background
sharing off**, and on **Android in both toggle states**, the pause STOPS the
engine rather than pausing it (`MapShell.shouldStopLiveSyncOnPause` =
`!(isIOS && backgroundSharingEnabled)` — "every pause except the one whose
process keeps receiving"), and stopping is the recoverable direction, since the
resume heal restarts a stopped engine where a paused one is invisible to it. The
iOS sharing-off arm is the one that rule used to miss: `!isIOS` made it false
there, so a user who had explicitly turned background sharing off still held
every per-circle REQ, the inbox REQ, the engine socket and the 55 s pinger until
the OS suspended the process.

## Public Nostr Profiles (kind 0 + Blossom)

> **Owner-directed privacy reversal (recorded 2026-07-12; made
> public-by-default 2026-07-16).** Haven is migrating from MLS-encrypted
> in-group profile sharing (display names piggybacked in location JSON, avatars
> as padded kind-445 chunk messages) to standard public Nostr profiles,
> matching the White Noise reference app. The statements this section
> previously made — that a profile picture is never published as a kind-0
> profile, never uploaded to Blossom, and never sent over HTTP — **no longer
> hold once the user saves a profile.** Design of record:
> `docs/PUBLIC_PROFILE_MIGRATION_PLAN.md`. The legacy MLS avatar system has been
> removed by the cutover. The `HAVEN_PUBLIC_PROFILES` build flag (default ON)
> now only gates whether the app *fetches and displays other members'* public
> profiles — it is never a user-facing opt-out for publishing one's own.

**Public-by-default (no consent toggle).** Publishing a public profile is
**unconditional**: saving a display name or photo publishes the kind-0 (and
uploads the photo) immediately — there is no consent flag and no publish-time
gate. That a saved profile is public on the Nostr network is disclosed to the
user in **onboarding and on the Identity settings page** (a UI concern), not
enforced by a toggle in the Rust layer. Retraction publishes —
`delete_my_public_profile`, and a pending set with nothing saved in it (a
photo removal, an owed blank), which `sync_own_profile` publishes — are a
no-op unless a profile/picture was actually published: they must never CREATE
a public footprint (blank kind-0 / kind-5) for a pubkey that has no prior
published profile (the retraction no-op gate `has_published_profile`, read
under the sync lock before any footprint, CI-enforced). A profile the storage
reset forgot is read back from the profile pool instead; when no pool relay
answers, the deletion fails rather than doing nothing
(`PROFILE_RETRACTION_UNVERIFIED`), and the removal's publish is held on the
retry ladder (`retraction_gate` → `Hold`). The removal itself
(`remove_my_profile_picture`) is local and takes no secret, no lock and no
relay.
`nip05` / `website` (DNS-verifiable dox handles) are never written by Haven's
UI.

**What becomes public.** A kind-0 metadata event (`name`,
`display_name`, `picture`) under the user's Nostr **identity** pubkey on public
relays, and the profile photo as an **unencrypted, content-addressed blob** on
a Blossom server: `blossom.primal.net`, or — only after it fails to hand back a
verified descriptor — `blossom.divine.video`, then `blossom.ditto.pub`
(`BLOSSOM_SERVERS`; the evidence each was chosen on, and what is not yet
verified live, is in `docs/BLOSSOM_SERVER_VETTING.md`). The server that takes
the photo sees the uploader's pubkey and IP; a server that timed out may have
stored it as well, so more than one operator can hold it. Anyone — not just circle members — can read both,
and the pubkey ↔ name/photo binding is **effectively permanent** (see the
permanence caveat below). Member profiles are resolved from relays by pubkey
(the MLS leaf's `BasicCredential.identity` IS the member's Nostr pubkey), and
pictures are downloaded by Rust and rendered from bytes — no URL ever crosses
the FFI, and `Image.network` stays banned.

**Protections that DO hold:**

- **EXIF/GPS strip before upload.** The image is decoded to raw pixels and
  re-encoded to a fresh JPEG (the existing `avatar/image.rs` sanitizer)
  **before** any public upload, structurally dropping EXIF/GPS/XMP/ICC/
  thumbnails. Critical for a location app — a camera selfie can embed home
  coordinates. (White Noise uploads the raw file; Haven does not.)
- **HTTPS-only Blossom.** No plaintext `http://` surface (loopback exempt in
  debug/e2e builds only); every `BLOSSOM_SERVERS` base must be an `https://`
  literal and have a row in `docs/BLOSSOM_SERVER_VETTING.md`. CI-enforced. An
  upload follows no redirect (one would carry the signed token and the body to
  a host nobody chose), and its descriptor must carry the uploaded bytes' hash
  — as `sha256` and in its URL — and size, at an `https://` URL on the
  server's own site, or the next server is asked; the same sanitized bytes go
  to every server. The kind-24242 token expires ten minutes after signing (a
  server refuses one past its expiry, so this is the clock skew an upload
  tolerates; its `x` tag confines a replay to re-uploading this one public
  blob), and the `PUT` carries `X-SHA-256`.
- **Anti-SSRF connect-time IP filtering on download.** A member's kind-0
  `picture` URL is attacker-controlled. The downloader resolves the host and
  rejects loopback / RFC-1918 / link-local (169.254/16, fe80::/10) / ULA
  (fc00::/7) / unspecified / multicast socket addresses (name-based checks are
  insufficient: DNS rebinding), follows a redirect only for a
  content-addressed URL — at most three, each target scheme-checked, an
  IP-literal target vetted against the same filter before it is dialled (the
  connector never asks the resolver about a literal) and a hostname target by
  the resolver at its own connect, with no `Referer` — prechecks
  Content-Length with a streamed size cap, verifies `sha256(raw)` against the
  REQUESTED URL's hash however many hops led to the bytes (BUD-01's
  same-hash rule for a redirect target is a server duty Haven does not rely
  on), and re-validates through the decode-bomb-defended image pipeline.
- **Identity-key-only signing.** kind-0 and kind-24242 (Blossom auth) are
  signed by the Nostr identity key — never the MLS signing key, never anything
  exporter-secret-derived. Enforced three ways: API shape (no MLS handle is
  reachable from `haven-core/src/profile/`), runtime tests
  (`event.pubkey == identity`), and the CI import-boundary check (the profile
  module must not reference `crate::circle`, `crate::nostr::mls`, `mdk`, or
  `exporter_secret` — `scripts/ci/check_profile_privacy_boundaries.sh`).
- **No group identifiers in profile paths.** Profile fetches are
  `authors` + `kind 0` only — no `h` tag, never a circle's relays; the cache
  is keyed by pubkey with no circle/group column; Blossom URLs are
  content-addressed; `published_events` rows carry no group column.
  CI-enforced (no circle/group tokens, kind-0 construction confined to the
  profile module).
- **kind-24242 never reaches a relay.** Blossom authorization events travel
  only in the HTTP `Authorization` header.
- **Fetch-side minimization.** Reads use the curated profile pool, one author
  per one-shot REQ from that author's assigned pool relay (no standing kind-0
  subscription; cached rows refreshed on tiered staleness), and never answer
  NIP-42 AUTH, so the relay cannot attribute the fetcher.

**Residual risks (honest limits):**

- **Permanence.** Kind-0 is a replaceable event, and replaceable ≠ erasable:
  relays, indexers, and archives retain revisions. Once published, the
  pubkey ↔ name/photo association cannot be reliably clawed back.
- **Viewer-IP leak to the picture host.** Viewing other members' photos
  contacts their chosen host, and each host a content-addressed URL redirects
  to (see *Network Threat Model*), including the attacker-chosen-host variant. Bounded by the anti-SSRF filter; not
  eliminated for legitimate public hosts. VPN recommended.
- **Roster-association leak.** Profile fetches reveal to each assigned pool
  relay which pubkeys a client is interested in (see *Network Threat Model*).
- **Best-effort delete, and the photo is NOT part of it.** "Delete public
  profile" republishes a blank kind-0 and emits a NIP-09 kind-5 deletion —
  both cooperative-server best-effort, and per the retraction no-op gate they
  only run when a profile was actually published. A blank some pool relay
  did not acknowledge is left owed and re-sent, byte-identical, by the
  profile sync to the relays that do not yet serve it; the kind-5 is sent
  once. The kind-5 names the account's kind-0 coordinate: a relay that
  applies it deletes every kind-0 of the account dated up to and including
  the kind-5, and then refuses those deleted events if offered again (some
  relay software also refuses any version not newer than the deletion). The
  blank is dated as any edit is, and the kind-5 a second before it, never
  after the device clock (`build_profile_retraction`), so such a relay keeps
  the blank and the profile saved next. Accepted residual, unchanged by that
  dating: a profile dated ahead of the device clock is not covered by the
  kind-5; the blank, dated after it, replaces it on every relay that takes
  the blank. **No Blossom DELETE is
  issued.** This bullet claimed one until 2026-08-13; there is no `.delete(`,
  `Method::DELETE` or `"DELETE"` anywhere under `src/profile/` or `src/avatar/`,
  and the FFI's own doc comment on `delete_my_public_profile` records the blob
  DELETE as deferred. The uploaded image therefore survives profile deletion
  indefinitely, as does any copy already fetched. The user-facing copy has
  always said so, and still does — `photoHeaderRemoveBody` ("The image file
  stays on any server it was uploaded to") and `identityAdvancedDeleteBody`
  ("your photo on any image host it was uploaded to"), reworded on 2026-11-16
  from a single host once an upload could fall back to another server; a third carrier,
  `privacyPublicProfileRemovalIsNotDeletion`, was cited here until 2026-09-09
  and no longer exists, because the owner removed the Privacy page and every
  `privacy*` key with it on 2026-08-29 (`docs/privacy/README.md` — such a key
  must not be recreated). It was this document that was wrong about the DELETE,
  in the direction that would make a maintainer read the copy as over-cautious.
  Nothing here guarantees erasure.
- **Same pubkey as your circles.** The public profile is not a separate
  persona: it binds the name/photo to the same pubkey used for circle
  invitations and KeyPackages. The onboarding and Identity-page disclosures
  state this explicitly.

**Legacy MLS avatars (removed at cutover).** The previous system — E2E-encrypted
avatars sent inline as padded kind-445 chunk messages, stored only as
SQLCipher-encrypted BLOBs, with no relay/CDN/HTTP surface — was **removed** at
the public-profile cutover, together with its
`scripts/ci/check_avatar_privacy_boundaries.sh` guard. The one still-relevant
invariant that guard enforced — the global `Image.network` ban (Flutter must
render pictures from Rust-downloaded, anti-SSRF-filtered bytes, never a URL) —
now lives in `scripts/ci/check_profile_privacy_boundaries.sh` (Check 1). For the
full historical design notes (padding/burst residuals, sticky-avatar forward
secrecy, per-circle salted blob keys, `FLAG_SECURE`), see this section in git
history prior to 2026-07-14.

### Profile-plane relay separation — accepted deviations

Haven routes kind-0 profile traffic to a curated relay pool
(`profile::relay_pool`) that is disjoint from every relay carrying the user's
kind-445 / kind-1059 traffic, and requests each member's kind-0 from the ONE
pool relay a stable salted rendezvous hash picks, and from that author's
second-ranked relay only on a miss or when the first did not answer — two at
most while the pool and the install's salt stand (`profile::assignment`; a
pool change re-ranks). A relay therefore sees either the user's encrypted
location traffic or their profile queries — never both. The pool is
host-disjoint from the account seed, the discovery plane and, since 2026-10-31,
the location pool (`tests/profile_plane_separation.rs`). The same day four
entries moved to `RETIRED_PROFILE_RELAYS`: `wss://nostr.mom`, run by nos.lol's
operator — nos.lol is on the account seed, so one operator saw both planes;
`wss://nostr.bitcoiner.social`, a second slot for offchain.pub's operator;
`wss://nostr.data.haus`, for falling reliability; and `wss://yabu.me`, which
the probe caught refusing kind-0 writes from whole networks by ASN. Their slots
went to `wss://nostr.sathoarder.com`, `wss://user.kindpag.es`,
`wss://relay.nostr.net` and `wss://relay.coinos.io`, so the pool still has
eight entries, and the startup prune removes the retired rows from upgraded
installs. Operator overlap is recorded at vetting; no test can check it. The
residuals below are owner-accepted; they are deviations of record, not open
bugs.

#### The guarantee is bounded — collisions are expected (P1)

**Achieved:** the two planes are relay-disjoint; no single REQ ever discloses a
co-membership set (one author per REQ); no relay observes a whole roster; each
pool relay sees an install-specific ~`1/N` sample of the *blended union across
all circles*, which it cannot partition back into circles.

**NOT achieved:** "no relay ever learns two members of the same circle."
Assignment hashes the pubkey, so collisions follow the birthday bound — roughly
**79 %** for a 5-member roster over an 8-relay pool. Collision-free-per-roster
assignment would require the profile module to know roster membership, which
its import boundary forbids by design (that boundary is what keeps circle
identifiers out of the profile plane). What a collision leaks is "this install
is interested in these two pubkeys" — **not** "these two pubkeys share a
circle", because the queried set is the cross-circle union. Do not restate this
guarantee more strongly than the code delivers.

#### Publish fans out to the whole pool (P2)

A peer's assignment salt is private to their install, so Haven cannot know
which pool relay a peer will read it from. Publishing the user's own kind-0 to
a subset would make them invisible to every peer assigned elsewhere, so publish
targets the **entire** usable pool. Consequence: every pool relay learns
`(our pubkey, our IP)`, and the one that also serves our reads can link our
identity to our ~`1/N` contact sample. "The entire usable pool" includes a
relay that joins it later: a coverage pass re-sends the published kind-0 to
it unchanged (see *A pool relay the profile was never sent to* above), or the
peers assigned there would read a bare key until the next edit. Reads remain unauthenticated — the fetch
path is built with no signer and structurally cannot answer a NIP-42 challenge
— so this is IP-level linkage only, never an authenticated one.

#### No kind-10002 for the profile plane (P3)

Haven deliberately publishes **no** NIP-65 relay list naming the profile pool.
Such an event is signed by the identity key and publicly fetchable, so it would
hand any observer — including a circle relay operator who already sees this
account's gift wraps and KeyPackages — a pointer joining the identity to its
profile plane, reconstructing the exact cross-plane link the pool exists to
break, and more reliably than traffic analysis could. Accepted cost:
outbox-model external clients (Damus, Amethyst) may fail to resolve a Haven
user's profile; mitigated by biasing the pool toward widely-polled indexers.
Enforced by `check_profile_privacy_boundaries.sh` (Check 10) and by
`RelayType::Profile::to_kind()` returning `None`.

#### Merge-base narrowing reverses MEDIUM-4 (P4)

The kind-0 merge base is now fetched from the pool only. Haven will therefore
stop seeing kind-0 edits another client made on relays outside the pool, so a
Haven save can drop fields set elsewhere. This is a **deliberate reversal** of
the earlier MEDIUM-4 fix (`self_merge_base_relays`, now deleted), which existed
precisely to prevent that. It is accepted because the alternative — reading the
merge base from the user's NIP-65 write relays — is the cross-plane read this
redesign eliminates. Do not "re-fix" MEDIUM-4 by widening the merge-base relay
set.

#### The assignment salt is never rotated (P5)

Rotation looks privacy-preserving and is strictly worse in aggregate: each
rotation discloses every contact to an **additional** relay, so after `k`
rotations up to `min(k, N)` relays know each contact, converging on full
disclosure. A stable per-install salt fixes each author's relay for the life of
the install, so the disclosure set never grows. Accepted cost: the assigned
relay accumulates a durable "this IP is persistently interested in this pubkey"
observation. The salt is zeroized on drop, redacted in `Debug`, and never
crosses the FFI.

It must also not outlive the identity: a second identity on the same device that
inherited the first's salt would reuse its assignment, and any pool relay serving
both could link them. Two distinct paths destroy it, and they are proven by two
distinct tests — do not read either as covering the other:

* **Profile delete** (`delete_my_public_profile`) calls `wipe_all_profiles`,
  which drops the salt row inside its own transaction. Pinned by
  `profile_relay_salt_is_cleared_by_wipe_all_profiles`.
* **Logout** does *not* reach `wipe_all_profiles` at all. It deletes the whole
  `circles-v2.db` file plus its WAL/SHM/journal sidecars (`delete_circles_db_files`
  in the FFI wipe), which takes the salt with it *because the `user_settings`
  row is the salt's only persistence* — there is no keyring entry and no sidecar
  copy. That is the load-bearing property, and it is what
  `profile_relay_salt_does_not_outlive_the_circles_db_file` pins: it mints a
  salt in a file-backed database, deletes the same file set the logout wipe
  deletes, reopens, and requires an independently minted salt.

#### IP-level linkage is out of scope (P6)

Haven ships no Tor or proxy support. A pool relay observes the user's IP on
both publish and read. The salted partition limits **what** a relay learns, not
**who** it is talking to. Any future claim of network-level unlinkability needs
transport work, not assignment work.

#### Historical contamination is unrecoverable (P7)

The contamination ledger (`circle::contamination`) is append-only precisely
because contamination is historical: a relay that routed a circle's kind-445
last month saw those events, and leaving the circle does not un-see them. But
Welcome-delivery relays were persisted **nowhere** before this change — the
cascade resolves them from the invitee's KeyPackage at send time — so relays
that received a Welcome before the upgrade cannot be folded in by
`refresh_contamination_ledger` and will not be excluded. Circle-routing and
user-relay contamination backfills correctly; the Welcome set does not.

## Dependency Auditing

Run security audits regularly:

```bash
# Install cargo-audit
cargo install cargo-audit

# Run audit
cargo audit

# Check for outdated dependencies
cargo outdated
```
