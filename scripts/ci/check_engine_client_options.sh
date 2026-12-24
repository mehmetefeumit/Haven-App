#!/usr/bin/env bash
# CI guard: the two relay pools each keep the options they need and neither
# adopts the other's; the background burst closes cleanly; the FFI bridge
# forwards the burst lifecycle to the engine rather than answering for it; and
# every relay client is built by the one constructor that verifies what a relay
# sends.
#
# Haven runs two pools with opposite duty cycles:
#
#   * the PUBLISH pool (`haven-core/src/relay/manager.rs`) connects, sends,
#     collects the OKs and then has nothing to say until the next location
#     tick. Nothing there holds a standing REQ, so a keepalive frame keeps
#     nothing alive — it is ~65 radio wakes an hour for an idle socket. Hence
#     `publish_relay_options()` = `ping(false).reconnect(false)` and
#     `sleep_when_idle(SleepWhenIdle::Enabled { .. })`.
#   * the ENGINE pool (`haven-core/src/relay/live_sync/session.rs`) exists to
#     hold a standing REQ. Its socket carries no other traffic, so a NAT box
#     that drops it produces a silent receive blackout nothing notices until
#     the 15-minute health tick — the C3 failure class. It therefore KEEPS the
#     ping and must never sleep.
#
# Copying either pool's options onto the other is a plausible "make these
# consistent" edit that costs battery in one direction and messages in the
# other, and neither direction has a runtime oracle: the wasted wakes only show
# up as battery hours later and off-device, and the blackout only shows up
# behind a NAT that drops idle sockets.
#
# # Why `verify_subscriptions` stays off (checks 1 and 2)
#
# nostr-sdk's `verify_subscriptions` re-checks every inbound EVENT against the
# filter registered for its subscription id — but `Relay::subscribe_long_lived`
# (nostr-relay-pool 0.44.3) SENDS the REQ and only THEN registers that filter.
# An event the relay replays inside that window finds no registered
# subscription and is discarded with `SubscriptionNotFound`, silently: no
# error reaches any caller, no notification is emitted, and nothing in the
# engine can tell the difference between "the relay had nothing" and "the pool
# threw away what it sent". The matching EOSE is NOT subject to the check, so
# it still lands and still anchors the sync cursor to the REQ's open time —
# past the events that were just dropped. The generation never comes back for
# them; only the next REQ's lookback does. On the inbox plane that is a
# gift-wrapped invitation (kind 1059) that does not arrive until the next
# session.
#
# The window is a task-scheduling gap, so it widens exactly when the device is
# busy and the relay answers quickly. It made
# `inbox_cursor_poisoning_e2e::a_future_dated_gift_wrap_never_pushes_the_inbox_cursor_past_the_local_clock`
# flaky in CI (runs 31216078806, 31555665220) and is reproducible locally by
# pinning that target to two cores.
#
# Nothing is given up by leaving the option off: the same identity dimensions
# of each plane's filter are re-checked in
# `live_sync::supervisor::plane_wants_event`, where the router context is
# registered BEFORE the REQ goes out and no such window exists. Re-enabling
# the option would restore the silent drop while adding nothing — hence this
# guard, which no test can replace: the drop is probabilistic, so a build with
# it re-enabled still passes the suite most of the time.
#
# Pure-grep gate (no Rust toolchain) so it runs fast and independently.
#
# Checks (each is a function returning an rc; ALL of them run, so one red run
# reports every violation instead of only the first):
#   1. `verify_subscriptions(true)` appears nowhere under haven-core/src or
#      haven/rust_builder/src, and neither does `ban_relay_on_mismatch(true)`,
#      which runs the same filter re-check (`nostr-sdk` 0.45.6
#      `relay/inner.rs:1579`).
#   2. The engine client builder still pins that option OFF explicitly, so
#      deleting the line (and inheriting a future upstream default of `true`)
#      is caught too.
#   3. `manager.rs` defines `fn publish_relay_options`, and its BODY still
#      carries `.ping(false)`, `.reconnect(false)` and
#      `.sleep_when_idle(SleepWhenIdle::Enabled { .. })`, each set once.
#   4. Every `.add_relay(` call in `manager.rs` is followed by
#      `.opts(publish_relay_options())` and by no other builder call, with
#      exactly one allowlisted exception (see below), and none is written by
#      path; and no product code in the three trees registers a relay through
#      the SDK's shortcuts (`add_read_relay`, `add_write_relay`,
#      `add_discovery_relay`, `add_gossip_relay`).
#   5. `session.rs` contains no `.ping(false)` and no `.sleep_when_idle(` CALL:
#      the engine keeps the ping its standing REQ depends on, and its socket
#      may never sleep.
#   8. `session.rs`'s `fn pause_subscriptions` BODY (the burst's close path),
#      together with, when it calls `self.pause_locked(`, `fn pause_locked`'s
#      body — the pause under a lifecycle acquisition its caller holds:
#      contains `note_delivery_gap` or the `RawSignal::Pause` marker that
#      reaches it; contains NO `forget_` token; CALLS `terminate_all_relays()`
#      and contains NO `client.shutdown()`. The radio-off step is pinned
#      THROUGH that indirection: `fn terminate_all_relays`'s own body must
#      still call `client.disconnect()`, must not call `client.shutdown()`,
#      must re-read relay status after disconnecting and re-assert in a loop,
#      and must hold no timer. Plus: no standing-REQ call is reachable from the
#      background-burst ENTRY POINT (`fn resume_burst`).
#
# # Why check 8 pins those four facts and not a call order
#
# The pause is the one place the engine closes a socket while events may still
# be in flight, and each of these is silent when broken:
#
#   * `forget_*` DROPS an un-applied hold-back. The next burst's `EOSE` then
#     advances the cursor straight over an event this device recorded as
#     un-applied, and the catch-up sweep — which re-derives its floor from that
#     same per-circle cursor — never asks for it again. `note_delivery_gap`
#     suppresses the advance and KEEPS the hold-back. Both compile; only one is
#     correct, and the difference shows up as missing peer locations, weeks
#     later, on someone else's phone.
#   * `client.shutdown()` EMPTIES the pool (`force_remove_all_relays`), so the
#     next burst's subscribe fails with the opaque `no relays`. `disconnect()`
#     leaves the relays `Terminated` with their registrations intact, which is
#     what the next burst re-opens. Again both compile.
#   * a standing REQ opened from the burst entry point is the whole regression:
#     P4 exists to remove the standing subscription between publish ticks, and a
#     `subscribe`-shaped call there restores it with no observable symptom
#     except battery, hours later and off-device.
#
# The CALL ORDER inside the pause (sweep → marker → gauge → disconnect) is NOT
# pinned here. It is a runtime property with runtime oracles — the Rust tests
# `pause_never_disconnects_while_an_auto_commit_awaits_its_ok`,
# `a_pause_marker_drains_every_queued_event_before_the_router_is_cleared` and
# `rule13_a_burst_never_pauses_with_a_pending_publish_outstanding` — and a grep
# for an order would go red on a harmless refactor while proving nothing about
# the behaviour.
#
# # Why the disconnect is pinned THROUGH `terminate_all_relays`
#
# The pause no longer disconnects inline. `nostr-relay-pool`'s
# `InnerRelay::disconnect` wakes the connection task BEFORE it stores
# `Terminated`, so a dial already in flight whose handshake completes inside
# that gap writes `Connected` over the pause, and the relay reads up until its
# task closes that socket on the termination it was handed. (No task retries:
# check 13 holds the live pools to `reconnect(false)`.) A pause that
# disconnects and returns has therefore not proved its own post-condition. So
# the pause calls `terminate_all_relays()`, which disconnects, yields, re-reads
# and re-asserts up to a bounded number of rounds.
#
# Accepting EITHER token in the pause body would have been the cheap fix, and it
# is the wrong one: it pins a NAME. A future `terminate_all_relays` that logs
# and returns would satisfy it, and the pause would stop closing sockets with
# every check still green — exactly the hole this check exists to close, moved
# one call deep. The requirement is therefore split in two: the pause must REACH
# the helper, and the helper must still BE a disconnect. The helper's body gets
# the four facts that make it one:
#
#   * it calls `client.disconnect()` and NOT `client.shutdown()`. `stop_inner`
#     calls this same helper immediately BEFORE its own `shutdown()`, so a
#     `shutdown()` moved in here would empty the pool in the PAUSE path too,
#     where the next burst still needs those registrations.
#   * it RE-READS relay status after disconnecting (`unterminated_relay_count()`,
#     or an inline `.status()` if that count is ever folded in) and re-asserts in
#     a loop. A helper that disconnects once and returns is the pre-fix
#     behaviour under a new name, and the loop plus the re-read are the only
#     things that tell the two apart in text: without the read there is nothing
#     to judge convergence by, and without the loop a relay that still reads
#     up after one round is never terminated again: `disconnect()` early-returns
#     only on an already-terminal status, so the next round reaches it.
#   * it holds NO TIMER: no `sleep(`, `sleep_until(`, `timeout(`, `timeout_at(`
#     or `Duration::`. This runs after the pause's deliberately uncapped Rule-13
#     publish-gauge wait, so the helper's own doc states the invariant as "it
#     holds no timer"; the convergence signal is the status read, and a sleep
#     substituted for it passes on an idle host (where the race does not
#     reproduce at all) while hiding it on the loaded one — a background phone,
#     permanently. Matched as CALL syntax, never as words: the helper's comments
#     explain why it yields "never a sleep", and a prose match would fire on its
#     own explanation. (Those comments are stripped by `code_view` before the
#     match, so both defences hold independently.)
#
# NOT pinned: the round COUNT, the yield's spelling, and the warn-rather-than-
# fail policy on non-convergence. All three are tuning decisions — a pause that
# refused to finish would wedge the background tick over a condition it cannot
# fix — and a grep for any of them goes red on a harmless refactor while proving
# nothing.
#   6. `haven/rust_builder/src/api.rs` makes no `.add_relay(` call except the
#      marked e2e helper (its own throwaway client, not the publish pool).
#   7. `manager.rs` opens no standing REQ: EVERY `subscribe` spelling
#      nostr-sdk 0.44.1 / nostr-relay-pool 0.44.3 expose (`subscribe`,
#      `subscribe_to`, `subscribe_with_id`, `subscribe_with_id_to`,
#      `subscribe_targeted`, on `Client`, `RelayPool` and `Relay` alike) is
#      rejected unless it is declared auto-closing. A subscription registered
#      on the publish pool would keep the now ping-less socket from ever
#      sleeping AND re-create the C3 silent-drop class on the one pool that has
#      no keepalive to detect it.
#   9. `api.rs` is a PURE FORWARDER for the whole burst lifecycle: each of the
#      nine `LiveSyncFfi` methods named in `FFI_DELEGATIONS` calls
#      `core.<same-name>()`, makes exactly ONE call on the core handle, and
#      contains no `return` but the session gate's `return Err(`. The last rule
#      is what makes it a reachability check rather than a substring one — a
#      guarded bypass leaves the required call present and dead. See check 9's
#      own block for what each forwarding buys and how each collapse is silent.
#  10. `api.rs`'s two `#[frb(sync)]` session reads (`is_running`, `is_paused`)
#      answer from `SESSION`, ask the core for the flag they name, and contain
#      no panic token — a sync FFI read unwinds into Dart, and `unwrap_used` /
#      `expect_used` are restriction lints this repo does not enable.
#  11. Every relay client is built by `relay/verified.rs` — `verified_client`,
#      or `identity_client`, the one client that answers a NIP-42 challenge
#      (owner-directed 2026-11-16) — both through its one construction,
#      `fn build`, which installs the policy that verifies each relay event's
#      id AND signature before the pool acts on it. No other source file under
#      haven-core/src, haven/rust_builder/src or tooling/soak/src names a
#      `Client`, `RelayPool` or `Relay` construction, other than the test
#      witnesses marked `// test witness` in the files and test modules listed
#      for them; nothing reads a client's database; no source but `fn build`
#      gives a relay client an authenticator, and the only one it is handed is
#      `identity_client`'s `Arc<Nip42Signer>` parameter; MDK's own adapter and
#      relay client, and the SDK client builder its adapter crate exports,
#      are named nowhere; and the adapter the MDK runtime is
#      handed is built once, over RelayManager's publish client. It is a text
#      scan: integration tests under `tests/` are not read, and a construction
#      it cannot spell is not seen. See check 11's own block for what that
#      leaves open.
#  12. The identity's NIP-42 reach: `identity_client` and the per-call identity
#      helper are named only in the files listed for them, those files send
#      nothing, the authenticated resend is named nowhere, the send path never
#      names the identity's signer or connections, a kind-22242 event is made
#      only by the signer (and tests), the signer is built only in
#      `CircleManager`, the per-call relay keeps the publish options and is
#      registered for reading only, no product code takes a relay's capability
#      handle, the live session builds its engine pool with `verified_client`
#      and its inbox socket's as the one identity client there, and the
#      profile module and the discovery plane never touch any of it. See
#      check 12's own block.
#  13. The live pools never retry: outside its tests, `relay/live_sync/`
#      registers a relay only in `register_live`, as
#      `client.add_relay(url).opts(live_relay_options())` with
#      `live_relay_options()` = `RelayOptions::new().reconnect(false)` and
#      nothing chained after either, and dials only in `dial`, one relay
#      object at a time. See check 13's own block.
#
# Every function whose body a check pins by name is defined once in the view
# that check reads: a pin reads the first definition it meets.
#
# # Why check 7 reads every spelling, and how the one legitimate call is told apart
#
# Grepping only `subscribe_to(` / `subscribe_with_id_to(` left four spellings
# open, and each of them registers exactly the same standing REQ: `Client::
# subscribe` / `subscribe_with_id` take `Option<SubscribeAutoCloseOptions>` and
# a `None` there IS the long-lived form, `RelayPool::subscribe_targeted` fans
# one out per relay, and `Relay::subscribe` does it on a single socket.
#
# But the same names are ALSO how an auto-closing REQ is issued, and this file
# makes exactly one: `read_one_relays_answer`'s per-relay page, whose
# `SubscribeOptions` carry `close_on(ExitOnEOSE)` so the pool never records it
# in the long-lived map. The distinguishing argument is a variable, not a
# literal, so no amount of call-text reading can see it — the call declares
# itself instead, with an `// auto-closing REQ` marker on its own line or in the
# comment block directly above it (same idiom as check 4's `// negative
# control` and check 6's `// e2e helper`). The marker count is pinned by
# EQUALITY: more than one means it is being used to wave a standing REQ
# through, none means the one call this check knows about is gone and the
# scanner is no longer reading anything real.
#
# # What check 4 reads
#
# In `nostr-sdk` 0.45.6 `Client::add_relay(url)` returns a builder, and the
# relay is registered when it is awaited. A bare one registers the relay with
# the SDK's defaults — ping on, retry on, no idle sleep — and a url already in
# the pool keeps the options it was first registered with. What distinguishes a
# safe registration is therefore the builder's chain, under any formatting: the
# check reads each `.add_relay(` call with the chain that follows it (joined
# across lines until the parentheses balance and while the next line continues
# the chain, on a comment-stripped view) and requires
# `.opts(publish_relay_options())` in it.
#
# The one exception is the test that MEASURES what the options turn off
# (`a_relay_registered_with_the_sdks_defaults_pings`); it is allowlisted by a
# trailing `// negative control` marker, and the marker must appear on exactly
# one line: more means it is being used to smuggle a real call past the check,
# none means the canary that justifies this whole check is gone.
#
# Carrying `.opts(publish_relay_options())` is necessary but not sufficient:
# the builder's own setters run after it, so
# `.opts(publish_relay_options()).ping(true)` satisfies the substring while
# restoring the very keepalive check 3 exists to remove, and a second `.opts(`
# replaces the first. Check 4 therefore ALSO rejects a registration whose chain
# calls any option or capability setter of the builder (`.ping(`,
# `.reconnect(`, `.sleep_when_idle(`, `.verify_subscriptions(`,
# `.ban_relay_on_mismatch(`, `.retry_interval(`, `.adjust_retry_interval(`,
# `.capabilities(`, and the earlier API's `.flags(`, `.read(`, `.write(`) or
# `.opts(` more than once.
#
# Usage:
#   check_engine_client_options.sh              # check the tree
#   check_engine_client_options.sh --self-test  # hermetic fixtures, no repo read
#
# Exit codes:
#   0  all checks pass
#   1  at least one check failed
#   2  expected paths missing (misconfiguration)

set -uo pipefail
LITERAL_FREE="$(cat "$(dirname "${BASH_SOURCE[0]}")/lib/literal_free.awk")"
readonly LITERAL_FREE

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CORE_SRC_DIR="${REPO_ROOT}/haven-core/src"
FFI_SRC_DIR="${REPO_ROOT}/haven/rust_builder/src"
SOAK_SRC_DIR="${REPO_ROOT}/tooling/soak/src"
SESSION_FILE="${CORE_SRC_DIR}/relay/live_sync/session.rs"
MANAGER_FILE="${CORE_SRC_DIR}/relay/manager.rs"
API_FILE="${FFI_SRC_DIR}/api.rs"

FAILED=0

log() {
  printf '\033[1;34m[check_engine_client_options]\033[0m %s\n' "$*"
}

# Failure sink for the function-shaped checks: each sets `_lf` and returns it,
# so the caller keeps going and `--self-test` can drive them against fixtures.
_lf=0
lfail() {
  printf '\033[1;31m[check_engine_client_options] FAIL:\033[0m %s\n' "$*" >&2
  _lf=1
}

# ---------------------------------------------------------------------------
# Comment-stripped view of a Rust file, line numbering preserved.
#
# `//` starts a comment UNLESS it is preceded by `:` — otherwise every
# `"wss://relay"` literal would truncate its own line, and a `.add_relay(` that
# followed a URL on the same line would vanish from the view, i.e. pass check 4
# for want of being seen.
# ---------------------------------------------------------------------------
code_view() {
  awk '
    {
      line = $0; out = ""; i = 1; n = length(line)
      while (i <= n) {
        if (inblock) {
          e = index(substr(line, i), "*/")
          if (e == 0) { i = n + 1 } else { i += e + 1; inblock = 0 }
        } else {
          two = substr(line, i, 2)
          prev = (i > 1) ? substr(line, i - 1, 1) : ""
          if (two == "/*") { inblock = 1; i += 2 }
          else if (two == "//" && prev != ":") { i = n + 1 }
          else { out = out substr(line, i, 1); i += 1 }
        }
      }
      print out
    }' "$1"
}

# The body of the first `fn <name>` in the file, comment-stripped and flattened
# onto one line, so a chain rustfmt split (or joined) reads the same either
# way. The name is matched whole: `fn pause_subscriptions_for_test` is not
# `fn pause_subscriptions`.
fn_body_flat() { # <fn-name> <file>
  code_view "$2" | awk -v sig="(^|[^A-Za-z0-9_])fn $1[ \t]*[(<]" "${LITERAL_FREE}"'
    $0 ~ sig { inbody = 1 }
    inbody {
      print
      lfree = literal_free($0); o = gsub(/[{]/, "&", lfree); c = gsub(/[}]/, "&", lfree)
      depth += o - c
      if (seen && depth <= 0) exit
      if (o > 0) seen = 1
    }' | tr '\n' ' ' | tr -s ' '
}

# Whether the subscribe call at <line> is declared auto-closing: the marker sits
# either on the call's own line or anywhere in the contiguous `//` comment block
# directly above it (rustfmt owns the call line's width, so a trailing marker on
# a long chain is not always available).
marked_auto_closing() { # <file> <line>
  local file="$1" n="$2" raw
  raw="$(sed -n "${n}p" "${file}")"
  [[ "${raw}" == *"// auto-closing REQ"* ]] && return 0
  while (( n > 1 )); do
    n=$((n - 1))
    raw="$(sed -n "${n}p" "${file}")"
    [[ "${raw}" =~ ^[[:space:]]*// ]] || return 1
    [[ "${raw}" == *"// auto-closing REQ"* ]] && return 0
  done
  return 1
}

# Every `.add_relay(` call in a file, as `<line-number><TAB><call text>`, where
# the call text is joined forward until its parentheses balance. Reads the
# comment-stripped view, so a call described in prose is not a call.
add_relay_calls() { # <file>
  code_view "$1" | awk '
    function depth_of(t,   i, d, c) {
      d = 0
      for (i = 1; i <= length(t); i++) {
        c = substr(t, i, 1)
        if (c == "(") d++
        else if (c == ")") d--
      }
      return d
    }
    { code[NR] = $0 }
    END {
      for (n = 1; n <= NR; n++) {
        p = index(code[n], ".add_relay(")
        if (p == 0) continue
        text = substr(code[n], p)
        m = n
        while (m < NR && (depth_of(text) > 0 || code[m + 1] ~ /^[ \t]*[.?]/)) { m++; text = text " " code[m] }
        gsub(/[ \t]+/, " ", text)
        print n "\t" text
      }
    }'
}

# ---------------------------------------------------------------------------
# 1. Nobody turns `verify_subscriptions` on, anywhere in either crate's source,
#    nor `ban_relay_on_mismatch`, which runs the same re-check.
#    Whitespace-tolerant so `verify_subscriptions( true )` cannot slip through.
# ---------------------------------------------------------------------------
check_no_verify_subscriptions_enabled() { # <dir>...
  _lf=0
  local enabled
  enabled="$(grep -rnE '(verify_subscriptions|ban_relay_on_mismatch)[[:space:]]*\([[:space:]]*true[[:space:]]*\)' "$@" 2>/dev/null)"
  if [[ -n "${enabled}" ]]; then
    printf '%s\n' "${enabled}" >&2
    lfail "(1) verify_subscriptions(true) — or ban_relay_on_mismatch(true), which runs the same filter re-check — drops the stored events a REQ replays before nostr-relay-pool registers that REQ's filter — silently, while the EOSE still advances the cursor past them. The filter is re-checked in live_sync::supervisor::plane_wants_event instead."
  fi
  return "$_lf"
}

# ---------------------------------------------------------------------------
# 2 + 5. The engine client's file: it states the `verify_subscriptions` choice
#        explicitly, and it never acquires the publish pool's power options.
# ---------------------------------------------------------------------------
check_engine_pool_options() { # <session.rs>
  local session="$1"
  _lf=0

  if ! grep -qE 'verify_subscriptions[[:space:]]*\([[:space:]]*false[[:space:]]*\)' "${session}"; then
    lfail "(2) $(basename "${session}") no longer pins verify_subscriptions(false) on the engine client — the engine must not inherit the SDK default for an option that silently drops a REQ's first stored events"
  fi

  # Read the comment-stripped view: two comments in this file name
  # `sleep_when_idle` deliberately (explaining why `Sleeping` is unreachable
  # here), and describing the option is not enabling it.
  local code hits
  code="$(code_view "${session}")"

  hits="$(printf '%s\n' "${code}" | grep -nE '\.ping[[:space:]]*\([[:space:]]*false')"
  if [[ -n "${hits}" ]]; then
    printf '%s\n' "${hits}" >&2
    lfail "(5) the engine pool turned its keepalive OFF. Its socket holds a standing REQ and carries no other traffic, so without the ping a NAT-dropped connection stays silently dead until the 15-minute health tick — the receive blackout the publish pool cannot suffer (it has no standing REQ) and this one can."
  fi

  hits="$(printf '%s\n' "${code}" | grep -nE '\.sleep_when_idle[[:space:]]*\(')"
  if [[ -n "${hits}" ]]; then
    printf '%s\n' "${hits}" >&2
    lfail "(5) the engine pool set sleep_when_idle. The engine is the always-listening half: a socket allowed to sleep between REQ generations stops delivering, and no caller learns it went away."
  fi

  _defined_once 8 file "${session}" pause_subscriptions pause_locked terminate_all_relays resume_burst

  # (8) The background burst's close path.
  local pause
  local locked=''
  pause="$(fn_body_flat 'pause_subscriptions' "${session}")"
  # The rules read the wrapper AND the body it delegates to: a shutdown or a
  # forget added beside the delegation is the same defect as one inside it.
  if [[ "${pause}" == *"self.pause_locked("* ]]; then
    locked="$(fn_body_flat 'pause_locked' "${session}")"
    [[ -n "${locked}" ]] && pause+=" ${locked}" || pause=''
  fi
  if [[ -z "${pause}" ]]; then
    lfail "(8) $(basename "${session}") defines no pause_subscriptions(), or no pause_locked() for it to call — the background burst has no close path, so the engine holds its standing REQ and its socket between publish ticks and P4's whole saving is gone."
  else
    if [[ "${pause}" != *"note_delivery_gap"* && "${pause}" != *"RawSignal::Pause"* ]]; then
      lfail "(8) pause_subscriptions() neither calls note_delivery_gap nor sends the RawSignal::Pause marker that reaches it. Without one of them the pause closes every REQ while leaving each open generation still owed an advance, so the next burst's EOSE advances the cursor over a window this one interrupted."
    fi
    if [[ "${pause}" == *"forget_"* ]]; then
      lfail "(8) pause_subscriptions() calls a forget_* on an anchor. forget DROPS the generation's un-applied hold-back, so the next burst's EOSE advances the cursor past an event this device could not apply and no plane ever re-requests it (Security Rule 12). Use note_delivery_gap, which suppresses the advance and KEEPS the hold-back."
    fi
    if [[ "${pause}" != *"terminate_all_relays("* ]]; then
      lfail "(8) pause_subscriptions() no longer calls terminate_all_relays(). That call IS the radio off: without it the sockets stay open between publish ticks — the 55 s pinger keeps waking the radio and the pause saves nothing. A bare client.disconnect() is not a substitute; a dial in flight whose handshake completes before the crate stores Terminated reads up over the pause (see terminate_all_relays' own doc)."
    fi
    if [[ "${pause}" == *"client.shutdown()"* ]]; then
      lfail "(8) pause_subscriptions() calls client.shutdown(). shutdown EMPTIES the relay pool (force_remove_all_relays), so the next burst's subscribe fails with the opaque 'no relays'. A pause must disconnect() — Terminated, registrations intact — never shut down."
    fi
  fi

  # (8) ...and the helper the pause delegates that radio-off step to must still
  #     BE a disconnect. Requiring only the CALL above would pin a name: a
  #     `terminate_all_relays` that logs and returns satisfies it while the
  #     pause silently stops closing sockets.
  local terminate
  terminate="$(fn_body_flat 'terminate_all_relays' "${session}")"
  if [[ -z "${terminate}" ]]; then
    lfail "(8) $(basename "${session}") defines no terminate_all_relays() — the pause's radio-off step is delegated to a function this scanner cannot find, so nothing below reads anything and the disconnect is pinned nowhere."
  else
    if [[ "${terminate}" != *"client.disconnect()"* ]]; then
      lfail "(8) terminate_all_relays() no longer calls client.disconnect(). The pause's radio-off step is now a name that closes no socket: the engine holds its connections between publish ticks, the 55 s pinger keeps waking the radio, and every other check here stays green."
    fi
    if [[ "${terminate}" == *"client.shutdown()"* ]]; then
      lfail "(8) terminate_all_relays() calls client.shutdown(). shutdown EMPTIES the relay pool (force_remove_all_relays), and this helper runs on the PAUSE path — so the next burst's subscribe fails with the opaque 'no relays'. Terminate must disconnect() — Terminated, registrations intact; stop_inner does the shutdown itself, after this."
    fi
    if [[ "${terminate}" != *"unterminated_relay_count("* && "${terminate}" != *".status()"* ]]; then
      lfail "(8) terminate_all_relays() never re-reads relay status after disconnecting. Disconnect-and-return is the PRE-FIX behaviour under a new name: the crate stores Terminated AFTER waking the connection task, so a dial in flight whose handshake completes in that gap writes Connected over the pause. The re-read is what tells a pool that is down from one where a socket still reads up."
    fi
    if [[ "${terminate}" != *"for "* && "${terminate}" != *"while "* && "${terminate}" != *"loop {"* ]]; then
      lfail "(8) terminate_all_relays() disconnects once instead of re-asserting in a loop. The re-assert IS the repair: disconnect() early-returns only on an already-terminal status, so a relay that still reads up after one round is terminated again on the next. One round leaves that socket to the radio-off watch alone."
    fi
    local timer
    for timer in 'sleep(' 'sleep_until(' 'timeout(' 'timeout_at(' 'Duration::'; do
      if [[ "${terminate}" == *"${timer}"* ]]; then
        lfail "(8) terminate_all_relays() waits on the clock (\`${timer}\`). It runs after the pause's deliberately uncapped Rule-13 publish-gauge wait and must hold no timer: each round yields once, and convergence is decided by the status read, never by a duration. A sleep here also passes on an idle host — where the race does not reproduce — while hiding it on a loaded one."
        break
      fi
    done
  fi

  # (8) No standing REQ from the background-burst entry point.
  local burst
  burst="$(fn_body_flat 'resume_burst' "${session}")"
  if [[ -z "${burst}" ]]; then
    lfail "(8) $(basename "${session}") defines no resume_burst() — the burst entry point this check scans is gone, so the standing-REQ scan below reads nothing."
  else
    local spelling
    # `.subscribe(` with an argument is a REQ (nostr-sdk 0.45.6 has no other
    # spelling); with none it is a broadcast channel's receiver.
    if grep -qE '\.subscribe\([^)]' <<<"$(tr -d '[:space:]' <<<"${burst}")"; then
      lfail "(8) resume_burst() opens a standing REQ directly (\`.subscribe(\`). Every REQ a burst issues must go through register_and_subscribe, which opens the cursor-anchor generation at the same instant it derives the REQ's \`since\` and records the accepted endpoints the burst waits on. A REQ issued around that path anchors nothing and is waited on by nobody."
    fi
    for spelling in 'subscribe_long_lived' 'subscribe_to(' 'subscribe_with_id(' 'subscribe_with_id_to(' 'subscribe_targeted('; do
      if [[ "${burst}" == *"${spelling}"* ]]; then
        lfail "(8) resume_burst() opens a standing REQ directly (\`${spelling}\`). Every REQ a burst issues must go through register_and_subscribe, which opens the cursor-anchor generation at the same instant it derives the REQ's \`since\` and records the accepted endpoints the burst waits on. A REQ issued around that path anchors nothing and is waited on by nobody."
      fi
    done
  fi

  return "$_lf"
}

# ---------------------------------------------------------------------------
# 3 + 4 + 7. The publish pool's file: the options exist, every registration
#            passes them, and nothing here opens a standing REQ.
# ---------------------------------------------------------------------------
check_publish_pool_options() { # <manager.rs>
  local manager="$1" base
  base="$(basename "${manager}")"
  _lf=0

  # (3) The options function still says what it says.
  local body
  _defined_once 3 file "${manager}" publish_relay_options
  body="$(fn_body_flat 'publish_relay_options' "${manager}")"
  if [[ -z "${body}" ]]; then
    lfail "(3) ${base} defines no publish_relay_options() — the publish pool would fall back to the SDK default (ping on, retry on, no idle sleep) and resume waking the radio every 55 s per relay for a socket nothing is listening on"
  else
    local want
    for want in 'ping[[:space:]]*\([[:space:]]*false' \
      'reconnect[[:space:]]*\([[:space:]]*false' \
      'sleep_when_idle[[:space:]]*\([[:space:]]*SleepWhenIdle::Enabled'; do
      if ! grep -qE "\.${want}" <<<"${body}"; then
        case "${want}" in
          ping*) lfail "(3) publish_relay_options() no longer sets .ping(false) — that keepalive is ~65 radio wakes an hour keeping alive a socket that holds no subscription" ;;
          reconnect*) lfail "(3) publish_relay_options() no longer sets .reconnect(false) — the idle monitor runs only inside a live connection task, so a DROPPED relay with reconnection on never reaches Sleeping and retries every 10-60 s forever" ;;
          *) lfail "(3) publish_relay_options() no longer sets .sleep_when_idle(SleepWhenIdle::Enabled { .. }) — the burst socket would be held open between publishes for nothing" ;;
        esac
      fi
    done
    for want in ping reconnect sleep_when_idle; do
      if (( $(grep -oE "\.${want}[[:space:]]*\(" <<<"${body}" | wc -l) > 1 )); then
        lfail "(3) publish_relay_options() sets .${want}( more than once. The options are a builder that keeps the LAST value it is given, so a second call undoes the one this check read."
      fi
    done
  fi

  # (4) Every registration passes those options; exactly one marked exception.
  local allowlisted=0 lineno call raw chain
  while IFS=$'\t' read -r lineno call; do
    [[ -n "${lineno}" ]] || continue
    raw="$(sed -n "${lineno}p" "${manager}")"
    chain="$(tr -d '[:space:]' <<<"${call}")"
    if [[ "${chain}" == *".opts(publish_relay_options())"* ]]; then
      # ...but the registration is a BUILDER, so carrying the call is not the
      # same as keeping what it sets. Any setter of the options the pinned
      # defaults decide is the regression check 3 forbids, re-introduced one
      # method call further along the chain; a second `.opts(` replaces the
      # first.
      local override
      for override in '.ping(' '.reconnect(' '.sleep_when_idle(' '.verify_subscriptions(' \
        '.ban_relay_on_mismatch(' '.retry_interval(' '.adjust_retry_interval(' '.capabilities(' \
        '.flags(' '.read(' '.write('; do
        if [[ "${chain}" == *"${override}"* ]]; then
          lfail "(4) ${base}:${lineno}: add_relay passes publish_relay_options() and then overrides it with \`${override}\`. The builder's own setters run after \`.opts(\`, so this registers a relay with options the pinned defaults never agreed to — a restored keepalive or retry, or capabilities the publish pool does not use."
        fi
      done
      if (( $(grep -o '\.opts(' <<<"${chain}" | wc -l) != 1 )); then
        lfail "(4) ${base}:${lineno}: add_relay passes publish_relay_options() and then overrides it with \`.opts(\` a second time. The builder keeps the LAST options it is given."
      fi
      continue
    fi
    if [[ "${raw}" == *"// negative control"* ]]; then
      allowlisted=$((allowlisted + 1))
      continue
    fi
    lfail "(4) ${base}:${lineno}: add_relay called without publish_relay_options(). A bare Client::add_relay registers the relay with the SDK's defaults — ping on, retry on, no idle sleep (nostr-sdk 0.45.6 relay/options.rs) — and a url already in the pool keeps the options it was first registered with. Register through client.add_relay(url).opts(publish_relay_options())."
  done < <(add_relay_calls "${manager}")

  if (( allowlisted != 1 )); then
    lfail "(4) ${base}: found ${allowlisted} '// negative control' add_relay marker(s), expected exactly 1. More than one means the marker is being used to smuggle a real registration past this check; none means a_relay_registered_with_the_sdks_defaults_pings — the test that measures what the options turn off, and therefore the reason this check exists — is gone."
  fi

  # (7) No standing REQ on the publish pool — every spelling, not just the two
  #     `*_to` ones. The auto-closing page read declares itself with a marker.
  local code hit lineno auto_closing=0
  code="$(code_view "${manager}")"

  # (4) ...and a registration written by path, with the client as an argument,
  #     is one the reader above does not see.
  if grep -qE '::add_relay[[:space:]]*\(' <<<"${code}"; then
    lfail "(4) ${base} registers a relay by a path call (\`::add_relay(\`). The registrations this check reads are method calls, so one written by path — with the SDK's defaults, or with anything else — passes unread. Register through client.add_relay(url).opts(publish_relay_options())."
  fi
  while IFS= read -r hit; do
    [[ -n "${hit}" ]] || continue
    lineno="${hit%%:*}"
    if marked_auto_closing "${manager}" "${lineno}"; then
      auto_closing=$((auto_closing + 1))
      continue
    fi
    printf '%s\n' "${hit}" >&2
    lfail "(7) ${base}:${lineno} opens a standing REQ. A subscription registered here keeps the ping-less publish socket from ever sleeping, and a REQ on a pool with no keepalive dies silently at the first NAT drop — the receive-blackout class the publish pool has no way to detect. Live subscriptions belong to the engine (live_sync::session); if this REQ really auto-closes on EOSE, say so with an '// auto-closing REQ' marker on its own line or directly above it."
  done < <(printf '%s\n' "${code}" | grep -nE '\.subscribe(_to|_with_id|_with_id_to|_targeted)?[[:space:]]*\(')

  if (( auto_closing != 1 )); then
    lfail "(7) ${base}: found ${auto_closing} '// auto-closing REQ' marker(s), expected exactly 1. More than one means the marker is being used to wave a standing REQ through; none means read_one_relays_answer's per-relay page — the only subscribe this pool may make, and the call that proves this scanner still matches anything — is gone."
  fi

  return "$_lf"
}

# ---------------------------------------------------------------------------
# 4, in every tree. The SDK's registration shortcuts are used by no product
# code. `nostr-sdk` 0.45.6's `Client` registers a relay through `add_relay`
# (a builder) and through four deprecated shortcuts and nothing else
# (`client/mod.rs`; its pool is private): `add_read_relay`, `add_write_relay`,
# `add_discovery_relay` and `add_gossip_relay`, each
# `add_relay(url).capabilities(..)` with the SDK's default options. Checks 4,
# 6, 12 and 13 read `add_relay`; none would see a shortcut outside
# `relay/live_sync/`. A test builds its witnesses its own way.
# ---------------------------------------------------------------------------
readonly _SHORTCUT_ADD='(\.|::)add_(read|write|discovery|gossip)_relay([^A-Za-z0-9_]|$)'

check_no_shortcut_registration() { # <core-src-dir> <ffi-src-dir> <soak-src-dir>
  local soak_dir="$3" file product hits
  _lf=0
  while IFS= read -r file; do
    if [[ "${file}" == "${soak_dir}/"* ]]; then
      product="$(code_view "${file}")"
    else
      product="$(_outside_test_modules "${file}")"
    fi
    hits="$(grep -oE "${_SHORTCUT_ADD}" <<<"${product}" | sed -E 's/^(\.|::)//; s/[^A-Za-z0-9_]$//' | LC_ALL=C sort -u | tr '\n' ' ')"
    [[ -n "${hits}" ]] || continue
    lfail "(4) ${file#"${REPO_ROOT}/"} registers a relay through an SDK shortcut (${hits% }). Each is \`add_relay(url).capabilities(..)\` with the SDK's default options — ping on, retry on, no idle sleep — and on a url the pool already holds it adds a capability to the relay registered there. The checks that read registrations read \`add_relay\`: register through the pool's own helper."
  done < <(grep -rlE --include='*.rs' 'add_(read|write|discovery|gossip)_relay' "$@" 2>/dev/null | sort)
  return "$_lf"
}

# ---------------------------------------------------------------------------
# 6. The FFI crate registers nothing itself. Its one bare `add_relay` builds a
#    throwaway client inside an e2e helper, marked so it can be excluded by
#    name rather than by hoping nobody adds another.
# ---------------------------------------------------------------------------
check_ffi_add_relay() { # <api.rs>
  local api="$1" base
  base="$(basename "${api}")"
  _lf=0

  local marked=0 lineno call raw
  while IFS=$'\t' read -r lineno call; do
    [[ -n "${lineno}" ]] || continue
    raw="$(sed -n "${lineno}p" "${api}")"
    if [[ "${raw}" == *"// e2e helper"* ]]; then
      marked=$((marked + 1))
      continue
    fi
    lfail "(6) ${base}:${lineno}: bare add_relay on the FFI side. Relay registration belongs to RelayManager, which passes publish_relay_options(); a Client::add_relay reached through the bridge ORs PING back onto every relay it names. If this really is a throwaway test client, mark the line '// e2e helper'."
  done < <(add_relay_calls "${api}")

  if (( marked > 1 )); then
    lfail "(6) ${base}: ${marked} lines carry the '// e2e helper' marker, expected at most 1 — the allowlist is a single documented throwaway client, not a way to opt out of the check."
  fi

  return "$_lf"
}

# ---------------------------------------------------------------------------
# 9. The bridge is a PURE FORWARDER for the whole background-burst lifecycle.
#
#    Nine `LiveSyncFfi` methods exist only to hand a call to the core method of
#    the SAME NAME. The core owns the burst state machine; the bridge owns
#    nothing, and every decision it takes instead of forwarding is invisible —
#    `rust_builder` has no test that ever constructs a `LiveSyncFfi`, and the
#    Dart tests drive a fake that never crosses the bridge, so a body replaced
#    by `Ok(())` compiles, passes clippy, passes `cargo test --lib` and passes
#    `flutter test`.
#
#    Each method gets three rules, because there are three ways to go quiet:
#
#      (a) it must CALL `core.<same-name>(`. This is the gutting case, and its
#          only symptom is off-device: a `pause_subscriptions` that never pauses
#          holds the standing REQ, the socket and the 55 s pinger between
#          publish ticks — the whole saving P4 exists for.
#      (b) it must make EXACTLY ONE call on the `core` handle. Two means the
#          bridge is choosing between core entry points, which is precisely the
#          decision it is not allowed to take.
#      (c) every `return` in it must be `return Err(` — the session gate, and
#          nothing else. A guarded bypass
#          (`if core.is_paused() { return core.resume_after_background()...; }`)
#          leaves the required call textually PRESENT and unreachable, and that
#          is worse than swapping it: every burst opens from `Paused`, so the
#          condition holds at 100% of burst opens and the correct call is dead
#          code. Rules (a) and (b) read text; only (c) makes the check about
#          reachability, which is what the promise actually is.
#
#    `?` is not a `return` and is not counted: it propagates an error, it cannot
#    skip past the forwarding with a success.
#
#    Rules (a) and (b) read the handle by NAME, so the engine `Arc` must stay
#    bound as `core` in these nine methods. That is a convention this guard
#    imposes and cannot infer — a rename fails rule (a) with "does not forward",
#    which is the right place to learn about it.
#
#    Whitespace is squeezed out before matching, so rustfmt may split or join
#    the builder chain freely without moving this check either way.
#
#    Two of the nine are also each other's most plausible wrong destination, and
#    each direction is silent in its own way. `LiveSyncCore` deliberately splits
#    `resume_after_background` (the foreground re-anchor — app resume and the
#    health tick's whole-session repair, which must always carry the inbox REQ)
#    from `open_background_burst` (the burst, which takes the
#    `INBOX_BURSTS_PER_REQ` fold and advances the counter deciding it). Rust
#    cannot tell the callers apart, so the distinction survives only in the
#    bridge. Forwarding the burst to `resume_after_background` leaves the fold
#    NEVER applied: every burst asks each inbox relay for the full bounded
#    lookback, which is the metadata cost the fold exists to remove — and
#    nothing goes red, because the receive path still works. Forwarding the
#    foreground re-anchor to the burst consumes a fold position on every app
#    resume, so an open app can go a whole fold period unable to receive an
#    invitation.
# ---------------------------------------------------------------------------

# The forwarding surface, in call order. Each name is BOTH the bridge method and
# the core method it must reach.
FFI_DELEGATIONS=(
  'resume_after_background'
  'reconnect_after_network_change'
  'open_background_burst'
  'wait_backlog_settled'
  'settle_before_pause'
  'pause_subscriptions'
  'pool_subscription_count'
  'in_flight_publishes'
  'drive_pool_connected_relays'
)

check_ffi_core_delegations() { # <api.rs>
  local api="$1" base
  base="$(basename "${api}")"
  _lf=0

  local name body calls rets errs
  _defined_once 9 file "${api}" "${FFI_DELEGATIONS[@]}"
  for name in "${FFI_DELEGATIONS[@]}"; do
    body="$(fn_body_flat "${name}" "${api}")"
    body="${body// /}"

    if [[ -z "${body}" ]]; then
      lfail "(9) ${base} exposes no ${name}(). $(_delegation_why "${name}")"
      continue
    fi

    # (c) Reachability, before anything that reads text: a body that can return
    #     early keeps the required call and never makes it.
    rets="$(grep -o 'return' <<<"${body}" | grep -c .)"
    errs="$(grep -o 'returnErr(' <<<"${body}" | grep -c .)"
    if (( rets != errs )); then
      lfail "(9) ${base}: ${name}() can return before it reaches core.${name}() — it has $(( rets - errs )) \`return\` that is not the session gate's \`return Err(\`. A forwarding method takes no decision of its own: the required call being PRESENT in the text is not the same as it being reached, and a guarded bypass runs at 100% of the calls whose condition holds."
    fi

    # (a) It must make the call this method exists to make. n == 0 lands here.
    if [[ "${body}" != *"core.${name}("* ]]; then
      lfail "(9) ${base}: ${name}() does not forward to the core's ${name}(). $(_delegation_why "${name}")"
    fi

    # (b) ...and only that one. A second call is the bridge choosing between
    #     core entry points, which is a decision the core owns.
    local n
    n="$(grep -o 'core\.[a-zA-Z0-9_]*(' <<<"${body}" | grep -c .)"
    if (( n > 1 )); then
      calls="$(grep -o 'core\.[a-zA-Z0-9_]*(' <<<"${body}" | LC_ALL=C sort -u | tr '\n' ' ')"
      lfail "(9) ${base}: ${name}() makes ${n} call(s) on the core handle (${calls}); a forwarding method makes exactly one. Choosing between core entry points here is a decision taken where nothing can observe it — no test in rust_builder constructs a LiveSyncFfi, and the Dart tests never cross the bridge."
    fi

    # The foreground re-anchor's own wrong destination gets its own message: it
    # is the direction that silently burns a fold position on every app resume.
    if [[ "${name}" == 'resume_after_background' && "${body}" == *"open_background_burst("* ]]; then
      lfail "(9) ${base}: resume_after_background() forwards to the BURST entry point. A foreground re-anchor would then consume a fold position, and an open app could go a whole fold period without an inbox REQ."
    fi
  done

  return "$_lf"
}

# What each forwarding buys, so a red run says what breaks rather than which
# grep failed. One sentence each, on the same rule as every message here: name
# the user-visible loss, not the code shape.
_delegation_why() { # <name>
  case "$1" in
    resume_after_background)
      printf '%s' "App resume and the subscription-health tick have no whole-session re-anchor left, so an open app stops repairing its own subscriptions." ;;
    reconnect_after_network_change)
      printf '%s' "Any other core call keeps every socket the old network carried, which the pool reads as Connected until a ping goes unanswered, so for up to two ping intervals after a network change nothing reaches the open app and nothing it sends leaves." ;;
    open_background_burst)
      printf '%s' "Any other core call skips the burst counter, so the INBOX_BURSTS_PER_REQ fold silently never applies and every burst re-requests the whole bounded inbox lookback." ;;
    wait_backlog_settled)
      printf '%s' "A body that answers without asking the core reports Settled for a wait that never happened, so the burst encrypts its location at the epoch it held BEFORE a peer's commit landed — peers decrypt it from a past-epoch key until a later burst converges them." ;;
    settle_before_pause)
      printf '%s' "Without the core's settle, the pause that follows can cut a commit between SEND and OK (Security Rule 13): wait_for_ok fails, publish_failed rolls the group back to the prior epoch, and the relay may already have stored and served that commit — a roster fork." ;;
    pause_subscriptions)
      printf '%s' "A burst that never pauses holds its standing REQ, its socket and the 55 s pinger between publish ticks — the entire saving P4 exists for, falsified with no observable but battery, hours later and off-device." ;;
    pool_subscription_count)
      printf '%s' "This is the direct read of the burst promise 'no standing REQ between publish ticks'; a body that answers a constant makes the e2e oracle built on it pass VACUOUSLY, which is worse than having no oracle." ;;
    in_flight_publishes)
      printf '%s' "This is the Rule-13 gauge read; a body that answers a constant makes 'no publish was cut off' assert nothing." ;;
    drive_pool_connected_relays)
      printf '%s' "This is the read of 'no NIP-77 session and no drive socket stands between bursts'; a body that answers a constant makes P2c's socket half pass VACUOUSLY." ;;
    *)
      printf '%s' "Unknown delegation — add its reason to _delegation_why alongside the name." ;;
  esac
}

# ---------------------------------------------------------------------------
# 10. The two SYNC session reads answer from the session, and cannot panic.
#
#     `is_running` and `is_paused` are `#[frb(sync)]`: they run on the Dart
#     caller's thread, so a panic in either unwinds INTO Dart rather than
#     returning an error. The invariant that forbids it is stated verbatim on
#     `SESSION` ("every access uses `.map_err(...)` and NEVER `.unwrap()`") and
#     nothing else holds it: `clippy::unwrap_used` and `expect_used` are
#     restriction lints and are not enabled, so `SESSION.read().expect("...")`
#     passes the whole gate.
#
#     Panic-freedom alone would hold vacuously for a body that answers a
#     constant, so two positive rules go with it: the read must consult
#     `SESSION` (not a cached copy that can go stale against the one owner) and
#     it must ask the core for THIS flag. Neither pins a spelling — a
#     `map_or`/`is_some_and` rewrite satisfies both — so a refactor is free and
#     only an answer that stops depending on the session fails.
#
#     `is_paused` is the read the burst coordinator makes on every tick to decide
#     whether to re-anchor: a constant `false` there re-opens standing REQs in
#     the background, which is the exact regression P4 removes.
# ---------------------------------------------------------------------------
check_ffi_sync_reads_cannot_panic() { # <api.rs>
  local api="$1" base
  base="$(basename "${api}")"
  _lf=0

  local name body panicky
  _defined_once 10 file "${api}" is_running is_paused
  for name in is_running is_paused; do
    body="$(fn_body_flat "${name}" "${api}")"
    body="${body// /}"

    if [[ -z "${body}" ]]; then
      lfail "(10) ${base} exposes no ${name}(). The burst coordinator decides whether to re-anchor from is_paused and whether to self-heal from is_running; without them it decides blind."
      continue
    fi

    if [[ "${body}" != *"SESSION.read()"* ]]; then
      lfail "(10) ${base}: ${name}() no longer answers from SESSION. There is exactly one live engine per MLS DB file (Security Rule 14) and SESSION is its one slot; a cached copy beside it answers for a session that may already be gone."
    fi

    if [[ "${body}" != *".${name}()"* ]]; then
      lfail "(10) ${base}: ${name}() never asks the core for ${name}(). A read that answers a constant is worse than a missing one: is_paused() pinned to false makes the burst coordinator re-anchor a PAUSED engine, re-opening standing REQs in the background, and every oracle built on the flag passes while it happens."
    fi

    for panicky in '.unwrap()' '.expect(' 'panic!' 'unreachable!' 'todo!'; do
      if [[ "${body}" == *"${panicky}"* ]]; then
        lfail "(10) ${base}: ${name}() contains \`${panicky}\`. A #[frb(sync)] read runs on the Dart caller's thread, so this unwinds ACROSS the FFI boundary instead of returning; SESSION's own contract says every access maps the error, never unwraps it."
      fi
    done
  done

  return "$_lf"
}

# ---------------------------------------------------------------------------
# 11. Every relay event is verified by Haven before anything acts on it.
#
#     The policy in `relay/verified.rs` calls `Event::verify()` — id AND
#     signature — on each event in the pool's admission hook, which runs
#     before the pool's database, before its id-keyed stream de-duplication
#     and before every notification (`nostr-sdk` 0.45.6
#     `relay/inner.rs:1643-1698`). The pool checks an event itself before it
#     asks (`shared.rs:40-69`); Haven's check does not rest on that one, so
#     what a relay event must pass does not move with the pool's. The policy
#     only runs on a client that was built with it, so the whole guarantee is
#     "no client is built anywhere else" — and a second construction is one
#     plausible line (`Client::builder().build()`) that passes every test,
#     because an honest relay never forges.
#
#     What is pinned:
#       * one construction: `fn build` holds the file's only client
#         construction outside its test module — above the module or below
#         it — and installs THAT policy on it
#         (`.admit_policy(VerifiedEvents { answers_auth: authenticator.is_some() })`);
#         the file names `admit_policy` exactly once. Once, because the
#         builder keeps the LAST policy it is given, so a second
#         `.admit_policy(...)` after the first silently replaces it; and
#         never as an assignment, because the builder's field is public and
#         `builder.admit_policy = None` unsets it;
#       * `verified_client` is `build(None, opts, monitor)`, `identity_client`
#         is `build(Some(signer), opts, monitor)`, and nothing else calls
#         `build`;
#       * the client is given no gossip store, no database and no websocket
#         transport of its own: the file's product code does not say
#         `gossip`, `database` or `websocket_transport` at all, so neither a
#         builder call nor an assignment to the builder's public field
#         passes. Haven's clients read their own relays only (PSI-8), and a
#         store or a transport handed to the builder is a path for relay data
#         this check has not read;
#       * the policy still calls `verify()` — id AND signature — and neither
#         half alone: a signature covers only the claimed id, so
#         `verify_signature()` passes any fields swapped under a genuine id;
#         and `impl AdmitPolicy for VerifiedEvents` opens with exactly
#         `admit_event`, admitting on `event.verify().is_ok()` and nothing
#         else, then `admit_auth` — a result dropped, or-ed, asked of some
#         kinds only or left in a method the trait does not call would each
#         still spell the call;
#       * the policy holds one flag and nothing else
#         (`struct VerifiedEvents { answers_auth: bool }`), written once, from
#         `authenticator.is_some()`, and `admit_auth` refuses unless it is
#         set: the pool asks the policy before it answers a NIP-42 challenge
#         (`relay/inner.rs:1835`), so a client built without the identity's
#         authenticator refuses to answer one whatever it is later given;
#       * the policy says nothing: no log macro and no rejection reason. It runs
#         once per frame a relay chooses to send, and anything it rendered would
#         be relay-chosen (Security Rule 15);
#       * no other file constructs a `Client`, a `RelayPool`, a `Relay` or a
#         `RelayBuilder` (`Relay::builder(url)` and `RelayBuilder::new(url)`
#         build one relay outside any client, with a policy field of its
#         own). Read over a comment-stripped view flattened onto one line
#         with no space beside punctuation, so a chain rustfmt wrapped
#         (`Client::⏎builder(`) is one token; an import alias, a type alias
#         and the `<Client>::` form are refused because the scan could not
#         follow them;
#       * no `.database()` read: the pool's database is a second source of
#         events this guard does not reason about;
#       * no authenticator on any relay client but the identity's. In
#         `nostr-sdk` 0.45.6 a client answers a NIP-42 challenge with the
#         `Authenticator` its builder was given and with nothing else: it
#         holds no signer and has no switch to flip after it is built. So
#         `.authenticator(` / `::authenticator(`, with or without a
#         turbofish, a method reference to it and a write to a builder's
#         public `authenticator` field appear nowhere in the three trees but
#         `fn build`'s one `builder.authenticator = authenticator;`, whose
#         only `Some` is `identity_client`'s parameter; the SDK's
#         `SignerAuthenticator`, which answers with any key it wraps, is
#         named nowhere; and `impl Authenticator for` appears only in
#         `relay/nip42.rs`. A path THROUGH a module named `authenticator`
#         (`nostr_sdk::authenticator::…`) is not one, and neither is a
#         comparison (`.authenticator == …`). With an authenticator the pool
#         answers a relay's NIP-42 challenge with the identity key on a
#         socket that carries a circle's routing id;
#       * the spellings of the SDK's earlier client API stay refused, so
#         nothing brings them back with a dependency change: the words
#         `set_signer` and `unset_signer`, `.signer(` / `::signer(` with or
#         without a turbofish, a method reference to either, a write to a
#         `signer` field (`.signer = …`), and any
#         `automatic_authentication(` that is not the literal `(false)`. A
#         path THROUGH a module named `signer` (`nostr::signer::…`) is not
#         one, and neither is a comparison (`.signer == …`);
#       * the identity's client (owner-directed 2026-11-16; its own inbox
#         reads, read-only since 2026-12-19) is `identity_client`, in this
#         file: its first parameter is `signer: Arc<Nip42Signer>` —
#         relay/nip42.rs's type, imported, never one declared here.
#         Nip42Signer builds and signs a kind-22242 answer under the identity
#         key and implements none of the signing or encryption traits, so
#         the TYPE is what keeps a client that holds it from signing anything
#         else; who may call it is check 12;
#       * NOT read: `tests/`. The NIP-42 control client there authenticates
#         on purpose; a macro that spells a call is not followed either;
#       * the adapter the MDK runtime is handed rides the publish client.
#         Haven implements the transport adapter itself
#         (`relay/runtime_transport.rs`, held by
#         check_publish_client_no_subscription.sh), and MDK's own adapter and
#         relay client are named nowhere — nor is the SDK client builder its
#         adapter crate exports under the `sdk` feature Haven links
#         (`network_proxy::nostr_builder`, and `FiniteRequests::install`,
#         which takes and returns one): it hands back a `ClientBuilder`, so
#         `.build()` on it is a client construction that spells no SDK type.
#         Pinned: `runtime_transport(` is
#         called once outside tests, in `nostr/mls/open.rs`, as
#         `runtime_transport(o.client, …)`; every `SessionHost::open…(` call
#         outside tests passes `….publish_client().clone()`, and there is at
#         least one; `RelayManager::publish_client` is `&self.client`; and
#         every `Self { client … }` in `relay/manager.rs` is
#         `client: verified_client(…)`, so that client has one origin. A
#         client that answers a NIP-42 challenge handed over there would put
#         what Haven publishes on an authenticated connection.
#
#     A test that needs a client of its own — a publisher, a witness of what a
#     relay broadcasts, or a pool whose scripted transport opens no socket —
#     declares it with a trailing `// test witness`. The
#     allowlist is a LOCATION and a count, not a count alone: each file that
#     may carry the marker is named below with how many lines carry it, pinned
#     by EQUALITY like the other allowlists here, and in haven-core and the FFI
#     crate a marked line must sit inside a top-level `#[cfg(test)] mod`. A
#     bare total would let one witness be deleted and its marker spent on a
#     client in product code, with the count unchanged. (The soak rig's two are
#     in rig code: that crate is a test instrument throughout and never ships —
#     `check_soak_test_only.sh`.)
#
#     NOT pinned: who calls the constructor. A further caller still gets the
#     policy; only a construction that bypasses it is a defect.
#
#     What this scan cannot see, so nobody reads more into a green run:
#       * a type alias of `SessionHost`, behind which an opening that passes
#         some other client spells no `SessionHost::open…(`;
#       * a write inside `fn build` to a builder field other than the four
#         refused by name, or to `authenticator` through an `Option` method
#         rather than an assignment;
#       * a `RelayBuilder { … }` struct literal, which reads like a return
#         type and has to spell every field, a transport included;
#       * a construction it cannot spell — `let c: Client = Default::default()`
#         or a `#[derive(Default)]` on a struct holding a `Client`, where the
#         compiler infers the type; a `macro_rules!` that takes the type as an
#         identifier; a constructor a trait provides (`trait Fresh: Default`
#         implemented for `Client`). A `Client` newtype with no `Default`,
#         constructible only by `verified_client`, would close these
#         structurally; it is not done;
#       * a client built in a crate outside the three scanned trees. MDK's
#         relay adapter is such a crate and is linked with its `sdk` feature;
#         Haven names none of its client types, and that what Haven does call
#         in it builds no client is read from its source at the pinned rev,
#         not by this scan, and has to be re-read on every MDK bump (tracker
#         `T-FORGED-COPY-SEEN`);
#       * a `RelayManager` given its client some other way than a `Self { … }`
#         literal — a field assignment after construction — and the plumbing
#         inside `nostr/mls/open.rs` between `SessionHost::open`'s `client`
#         parameter and `o.client`;
#       * integration tests under `tests/`, which build bare clients freely and
#         cannot reach the product's;
#       * text inside a string literal, which reads as code here — and the
#         reverse: the comment-stripped view is not string-aware, so a string
#         literal holding `/*` makes the code after it read as a comment until
#         the next `*/`, and a construction in between is not seen.
#     The behavioural tests are what catch a call site that stops using the
#     constructor (`forged_relay_event_e2e.rs`, `forged_group_event_e2e.rs`).
#
#     What it refuses although nothing is built, and why it stays that way:
#     the `<Client>::` token also fires on a turbofish that only NAMES the
#     type — `Arc::<Client>::new(client)`, `OnceLock::<Client>::new()`,
#     `Vec::<Relay>::new()`. It is not narrowed: `Box::<Client>::default()`
#     and `Arc::<Client>::default()` are the same spelling and DO build a
#     client with no policy, and telling `::new(` from `::default(` would also
#     pass a local generic whose `new` builds its parameter. Write the holder
#     without the turbofish (`let shared: Arc<Client> = Arc::new(client);`).
# ---------------------------------------------------------------------------
readonly TEST_WITNESS_MARKER='// test witness'
# <tree>:<path under that tree's src>:<marked lines>. `core` and `ffi` entries
# must also sit inside a top-level `#[cfg(test)] mod`.
readonly -a TEST_WITNESS_FILES=(
  'core:relay/live_sync/session.rs:3'
  'ffi:api.rs:1'
  'soak:rig/doubles.rs:1'
  'soak:scenarios/s09_cursor_poisoning.rs:1'
)
# `reqwest::Client` is the Blossom HTTP client and reads no relay; it is
# renamed out of the view before the scan rather than excused after it.
# `RelayBuilder::default()` is not in the list: the SDK's relay builder has no
# `Default` (it is built from a url), and the in-process test relay's builder
# is `LocalRelayBuilder`.
readonly _CLIENT_CONSTRUCTION='(^|[^A-Za-z0-9_])(Client::(builder|new|default)|ClientBuilder|RelayPoolBuilder|RelayPool::(builder|new|default)|Relay::(new|builder)|RelayBuilder::new|(Client|RelayPool|Relay|RelayBuilder)>::)'
readonly _MDK_RELAY_CLIENT='(^|[^A-Za-z0-9_])(NostrSdkRelayClient|NostrRelayClient|NostrTransportAdapter|network_proxy|nostr_builder|FiniteRequests)([^A-Za-z0-9_]|$)'
# A signer given to, set on or taken off a relay client, in every spelling
# check 11's block lists.
readonly _SIGNER='(^|[^A-Za-z0-9_])(un)?set_signer([^A-Za-z0-9_]|$)|\.signer(::<|\(|=[^=])|::signer(::<|[^A-Za-z0-9_:]|$)'
# An authenticator given to a relay client, in every spelling check 11's block
# lists, and the SDK's any-key authenticator by name.
readonly _AUTHENTICATOR='\.authenticator(::<|\(|=[^=])|::authenticator(::<|[^A-Za-z0-9_:]|$)|(^|[^A-Za-z0-9_])SignerAuthenticator([^A-Za-z0-9_]|$)'
readonly _CLIENT_ALIAS='(^|[^A-Za-z0-9_])(Client|ClientBuilder|RelayPool|RelayPoolBuilder|Relay|RelayBuilder) as |=([A-Za-z0-9_]+::)*(Client|RelayPool|Relay|RelayBuilder);'

# stdin, flattened onto one line with no space beside punctuation.
_tight() {
  tr '\n' ' ' | sed -E 's/[[:space:]]+/ /g; s/ ?([^A-Za-z0-9_ ]) ?/\1/g; s/reqwest::Client/reqwest::Http/g'
}

# A top-level `#[cfg(test)] mod`: an item starting in column 0 that is a `mod`
# with `#[cfg(test)]` among the attributes directly on it, through its closing
# brace in column 0. Both readers below take the comment-stripped view, so a
# block comment that spells such a module opens none. ANY line that starts in
# column 0 and is neither an attribute nor a closing brace or parenthesis is
# taken for the item the attributes belonged to — not only one that starts
# with a letter — so a `#[cfg(test)]` on `::std::thread_local! { … }` is spent
# there and does not make the next `mod` a test module. A `)]` in column 0 is
# the end of an attribute rustfmt wrapped, and spends nothing.
readonly _TEST_MODULE_AWK='
  /^#\[cfg\(test\)\]/ { armed = 1; next }
  /^#!?\[/ { if (!inside && want == 0) print; next }
  /^[^[:space:]})]/ { inside = (armed && $0 ~ /^(pub(\([a-z]+\))? )?mod [A-Za-z_0-9]+ \{/); armed = 0 }
  want == 0 && !inside { print }
  want == NR { found = inside }
  /^\}/ { inside = 0; armed = 0 }
  END { if (want != 0) exit found ? 0 : 1 }'

# Whether <line> of <file> sits inside a top-level `#[cfg(test)] mod`.
_in_test_module() { # <file> <line>
  code_view "$1" | awk -v want="$2" "${_TEST_MODULE_AWK}"
}

# <file> without its top-level `#[cfg(test)] mod`s: everything that ships,
# whether it stands above a test module or below one.
_outside_test_modules() { # <file>
  code_view "$1" | awk -v want=0 "${_TEST_MODULE_AWK}"
}

# A body pin reads the first `fn <name>` it meets, so a second definition of a
# pinned name is a body no check has read. <scope> is the view the pin's reader
# takes: `file` (fn_body_flat, tests included) or `product`
# (_product_fn_tight, outside the test modules).
_defined_once() { # <check> <scope> <file> <fn-name>...
  local check="$1" scope="$2" file="$3" view name n where=''
  shift 3
  if [[ "${scope}" == product ]]; then
    view="$(_outside_test_modules "${file}")"
    where=' outside its tests'
  else
    view="$(code_view "${file}")"
  fi
  for name in "$@"; do
    n="$(grep -cE "(^|[^A-Za-z0-9_])fn ${name}[[:space:]]*[(<]" <<<"${view}")"
    if (( n > 1 )); then
      lfail "(${check}) $(basename "${file}") defines fn ${name} ${n} times${where}, expected once. The pin on its body reads the first definition it meets, so the other is a body this check has not read — and may be the one that is called."
    fi
  done
}

# The arguments of every call of <callee ERE> in a tight view (stdin), one call
# per line, read to the parenthesis that closes it.
_call_args() { # <callee ERE>
  awk -v callee="$1" '{
    s = $0
    while (match(s, callee "\\(")) {
      s = substr(s, RSTART + RLENGTH); depth = 1; out = ""
      for (k = 1; k <= length(s) && depth > 0; k++) {
        ch = substr(s, k, 1)
        if (ch == "(") depth++
        else if (ch == ")") depth--
        if (depth > 0) out = out ch
      }
      print out
    }
  }'
}

check_relay_events_verified() { # <core-src-dir> <ffi-src-dir> <soak-src-dir>
  local core_dir="$1" ffi_dir="$2" soak_dir="$3" verified="$1/relay/verified.rs"
  _lf=0

  if [[ ! -f "${verified}" ]]; then
    lfail "(11) relay/verified.rs is gone. It holds the one relay-client constructor and the policy that verifies every relay event; without it nothing below reads anything."
    return "$_lf"
  fi

  # The file outside its tests: the policy and the one construction.
  local product
  product="$(_outside_test_modules "${verified}" | _tight)"

  local constructor
  constructor="$(_product_fn_tight 'build' "${verified}")"
  if [[ -z "${constructor}" ]]; then
    lfail "(11) relay/verified.rs defines no build(). That function is the one place a relay client is built, so that none can be built without the policy."
  else
    if [[ "${constructor}" != *"Client::builder().admit_policy(VerifiedEvents{answers_auth:authenticator.is_some(),})"* ]]; then
      lfail "(11) build() no longer installs the policy on the client it builds (\`Client::builder().admit_policy(VerifiedEvents { answers_auth: authenticator.is_some() })\`). The policy is the check on a relay's events that Haven holds itself; a client built without it rests on the pool's own check alone — and no test with an honest relay can tell."
    fi
    if ! grep -qE '^fn build\(authenticator:Option<Arc<dyn Authenticator>>,' <<<"${constructor}" \
      || [[ "${constructor}" != *"builder.authenticator=authenticator;"* ]]; then
      lfail "(11) build() no longer gives the client exactly the authenticator it is handed (\`builder.authenticator = authenticator;\`, its first parameter). What answers a relay's NIP-42 challenge is decided by build()'s two callers and nowhere else."
    fi
  fi
  if (( $(grep -o 'admit_policy' <<<"${product}" | wc -l) != 1 )); then
    lfail "(11) relay/verified.rs does not name admit_policy exactly once outside its tests. The builder keeps the LAST policy it is given and its field is public, so a second \`.admit_policy(...)\` or an assignment after the first replaces VerifiedEvents while the first call still reads as installed."
  fi
  local disarm
  for disarm in 'gossip' 'admit_policy=' 'database' 'websocket_transport'; do
    if [[ "${product}" == *"${disarm}"* ]]; then
      lfail "(11) relay/verified.rs disarms the policy (\`${disarm}\`). A gossip store, a database or a websocket transport given to the client — by the builder's call or by assigning its public field — is a path for relay data this check has not read; and assigning the builder's admit_policy field replaces or unsets what build() installs."
    fi
  done
  if (( $(grep -oE "${_CLIENT_CONSTRUCTION}" <<<"${product}" | wc -l) != 1 )); then
    lfail "(11) relay/verified.rs must hold exactly one client construction outside its test module — build()'s. A second one, above the tests or below them, is a client built without the policy, in the one file this check does not scan for them."
  fi

  # The two constructors: the anonymous one, and the one that answers a NIP-42
  # challenge (owner-directed, 2026-11-16) with the authenticator it is handed —
  # one that signs the answer to a challenge and nothing else.
  local anonymous identity
  anonymous="$(_product_fn_tight 'verified_client' "${verified}")"
  identity="$(_product_fn_tight 'identity_client' "${verified}")"
  if [[ -z "${anonymous}" ]]; then
    lfail "(11) relay/verified.rs defines no verified_client(). It builds the engine, publish and every other anonymous client; without it they have no constructor this check can hold."
  elif [[ "${anonymous}" != 'fn verified_client('*')->Client{build(None,opts,monitor)}' ]]; then
    lfail "(11) verified_client() is not exactly \`build(None, opts, monitor)\`. It builds the engine, publish and every other anonymous client: with an authenticator there the pool answers a relay's NIP-42 challenge with the identity key on a socket that carries a circle's routing id."
  fi
  if [[ -z "${identity}" ]]; then
    lfail "(11) relay/verified.rs defines no identity_client(). It is the one place a client that answers a NIP-42 challenge is built; without it the inbox reads have no constructor this check can hold."
  else
    if ! grep -qE '^fn identity_client\(signer:Arc<Nip42Signer>,' <<<"${identity}"; then
      lfail "(11) identity_client()'s first parameter is no longer \`signer: Arc<Nip42Signer>\`. The type is the scope: Nip42Signer builds and signs a kind-22242 answer under the identity key and nothing else, while any other authenticator would answer with a key whose scope this check cannot see."
    fi
    if [[ "${identity}" != *')->Client{build(Some(signer),opts,monitor)}' ]]; then
      lfail "(11) identity_client() is not exactly \`build(Some(signer), opts, monitor)\`. Its own \`signer\` parameter is the one authenticator a relay client of Haven's holds, on the one construction that carries the policy."
    fi
  fi
  if (( $(grep -oE '(^|[^.A-Za-z0-9_])build\(' <<<"${product}" | wc -l) != 3 )); then
    lfail "(11) relay/verified.rs calls build() from somewhere other than verified_client() and identity_client(), once each. A third caller is a client whose authenticator this check has not read."
  fi
  if (( $(grep -oE "${_AUTHENTICATOR}" <<<"${product}" | wc -l) != 1 )) \
    || grep -qE "${_SIGNER}" <<<"${product}" \
    || [[ "${product}" == *"automatic_authentication("* ]]; then
    lfail "(11) relay/verified.rs gives a relay client an authenticator or a signer outside build()'s one assignment. The file holds exactly one \`builder.authenticator = authenticator;\`, whose only \`Some\` is identity_client()'s parameter."
  fi
  if [[ "${product}" != *"use super::nip42::Nip42Signer;"* || "${product}" == *"struct Nip42Signer"* ]]; then
    lfail "(11) relay/verified.rs's Nip42Signer is not relay/nip42.rs's. identity_client() is held by the TYPE it takes; a type of the same name declared or imported from elsewhere carries none of that signer's refusals."
  fi

  _defined_once 11 product "${verified}" build verified_client identity_client admit_event admit_auth
  local policy auth named=0
  policy="$(_product_fn_tight 'admit_event' "${verified}")"
  if [[ "${policy}" != *"event.verify()"* ]]; then
    named=1
    lfail "(11) the policy's admit_event() no longer calls event.verify(). verify() checks the id AND the signature, and it is the check on a relay's events that Haven holds itself."
  fi
  if [[ "${policy}" == *"verify_signature"* || "${policy}" == *"verify_id"* ]]; then
    named=1
    lfail "(11) the policy's admit_event() checks half an event. A signature covers the claimed id alone, so verify_signature() passes any author, content, kind, tag or timestamp swapped under a genuine id; verify_id() alone passes any signature. Only verify() is both."
  fi
  auth="$(_product_fn_tight 'admit_auth' "${verified}")"
  if [[ "${auth}" != *"{let status=if self.answers_auth{AdmitStatus::Success}else{AdmitStatus::Rejected{reason:None}};Box::pin(async move{Ok(status)})}" ]]; then
    named=1
    lfail "(11) the policy's admit_auth() no longer refuses unless the client holds the identity's authenticator (\`if self.answers_auth { Success } else { Rejected { reason: None } }\`). The pool asks it before it answers a NIP-42 challenge, so it is what keeps an anonymous client from answering one whatever it is later given."
  fi
  # The two methods as they are, first in the trait's own impl, each deciding
  # on its one test and nothing else.
  if (( named == 0 )) && [[ "${product}" != *"impl AdmitPolicy for VerifiedEvents{fn admit_event<'a>(&'a self,_relay_url:&'a RelayUrl,_subscription_id:&'a SubscriptionId,event:&'a Event,)->Admission<'a>{let status=if event.verify().is_ok(){AdmitStatus::Success}else{AdmitStatus::Rejected{reason:None}};Box::pin(async move{Ok(status)})}fn admit_auth<'a>(&'a self,_relay_url:&'a RelayUrl)->Admission<'a>{let status=if self.answers_auth{AdmitStatus::Success}else{AdmitStatus::Rejected{reason:None}};Box::pin(async move{Ok(status)})}"* ]]; then
    lfail "(11) the policy no longer opens exactly as \`impl AdmitPolicy for VerifiedEvents\` with admit_event() as \`if event.verify().is_ok() { Success } else { Rejected { reason: None } }\` and admit_auth() after it. admit_event() admits on verify()'s result alone, for every event, in the method the pool calls: a verify() whose result is dropped, or-ed with anything, asked of some kinds only, or left in a method of another name admits what it reads as refusing — and the trait's own admit_event() admits everything."
  fi
  if [[ "${product}" != *"struct VerifiedEvents{answers_auth:bool,}"* ]] \
    || (( $(grep -o 'answers_auth' <<<"${product}" | wc -l) != 3 )); then
    lfail "(11) VerifiedEvents is no longer a struct holding the one flag \`answers_auth: bool\`, written by build() and read by admit_auth() alone. It must hold no other state: anything it kept would be state a relay can reach, one frame at a time."
  fi
  local said
  for said in 'log::' 'println!' 'eprintln!' 'dbg!' 'tracing::' 'reason:Some' 'AdmitStatus::rejected('; do
    if [[ "${product}" == *"${said}"* ]]; then
      lfail "(11) relay/verified.rs says something about an event it refused (\`${said}\`). The policy runs once per frame a relay chooses to send; whatever it logs or gives as a reason is relay-chosen text, at a rate the relay chooses (Security Rule 15). A refused event is dropped as if withheld."
    fi
  done

  # Everywhere else: no construction, no alias, no database read.
  local file rel marked view hits entry root tree want
  while IFS= read -r file; do
    [[ "${file}" == "${verified}" ]] && continue
    rel="${file#"${REPO_ROOT}/"}"
    marked="$(grep -nF -- "${TEST_WITNESS_MARKER}" "${file}" | cut -d: -f1 | tr '\n' ' ')"

    # Which allowlisted witness file this is, if any.
    tree='' want=0
    for entry in "${TEST_WITNESS_FILES[@]}"; do
      case "${entry%%:*}" in
        core) root="${core_dir}" ;;
        ffi) root="${ffi_dir}" ;;
        *) root="${soak_dir}" ;;
      esac
      entry="${entry#*:}"
      if [[ "${file}" == "${root}/${entry%:*}" ]]; then
        tree="${root}" want="${entry##*:}"
      fi
    done
    if (( $(wc -w <<<"${marked}") != want )); then
      lfail "(11) ${rel} carries $(wc -w <<<"${marked}") '${TEST_WITNESS_MARKER}' marker(s), expected exactly ${want}. The marker is allowed in the files TEST_WITNESS_FILES names and nowhere else: more, or one in another file, means it is being used to wave a client through; fewer means a witness this check knows about is gone. Change the list only with the test that needs it."
    fi

    # A marker must sit on a line that constructs something, or the pinned
    # count could be met by decoration; and in a crate that ships, inside a
    # test module, or it could be spent on a product client.
    local n
    for n in ${marked}; do
      if ! code_view "${file}" | sed -n "${n}p" | _tight | grep -qE "${_CLIENT_CONSTRUCTION}"; then
        lfail "(11) ${rel}:${n} carries '${TEST_WITNESS_MARKER}' on a line that builds no client. The marker excuses one construction on its own line and nothing else."
      fi
      if [[ -n "${tree}" && "${tree}" != "${soak_dir}" ]] && ! _in_test_module "${file}" "${n}"; then
        lfail "(11) ${rel}:${n} carries '${TEST_WITNESS_MARKER}' outside a top-level #[cfg(test)] mod. In a crate that ships the marker excuses a TEST's own client; on a line of product code it would excuse a client built without the policy."
      fi
    done

    view="$(code_view "${file}" \
      | awk -v skip="${marked}" 'BEGIN { n = split(skip, a, " "); for (i = 1; i <= n; i++) s[a[i]] = 1 } !(NR in s)' \
      | _tight)"

    hits="$(grep -oE "${_CLIENT_CONSTRUCTION}" <<<"${view}" | sort -u | tr '\n' ' ')"
    if [[ -n "${hits}" ]]; then
      lfail "(11) ${rel} builds a relay client of its own (${hits}). Only relay/verified.rs may: a client built anywhere else carries no policy, so what it reads from a relay is not held to Haven's check. Call verified_client(); a test's own publisher or witness is declared with a trailing '${TEST_WITNESS_MARKER}'."
    fi
    if grep -qE "${_CLIENT_ALIAS}" <<<"${view}"; then
      lfail "(11) ${rel} renames a relay client type (an \`as\` import or a type alias of Client / RelayPool / Relay / RelayBuilder). This scan reads constructions by the type's own name, so a renamed one would be built unseen."
    fi
    if [[ "${view}" == *".database()"* ]]; then
      lfail "(11) ${rel} reads a client's database (\`.database()\`). The pool's database is a second source of relay events; Haven reads a relay only through a fetch or a notification of a client verified_client() built."
    fi
    if grep -qE "${_AUTHENTICATOR}" <<<"${view}"; then
      lfail "(11) ${rel} gives a relay client an authenticator (\`.authenticator(\` / \`::authenticator(\` / \`.authenticator =\` / SignerAuthenticator). No relay client of Haven's holds one but the client relay/verified.rs's identity_client() builds around the NIP-42 signer: with one the pool answers a relay's NIP-42 challenge with it — on the publish client that is the identity key, bound by its signature to a circle's routing id, the device's address and the time."
    fi
    if [[ "${view}" == *"impl Authenticator for"* && "${file}" != "${core_dir}/relay/nip42.rs" ]]; then
      lfail "(11) ${rel} implements the SDK's Authenticator. relay/nip42.rs's Nip42Signer is the one type that answers a relay's NIP-42 challenge, with a kind-22242 event and nothing else."
    fi
    if grep -qE "${_SIGNER}" <<<"${view}"; then
      lfail "(11) ${rel} gives a relay client a signer (\`set_signer\` / \`.signer(\` / \`::signer(\` / \`.signer =\`). No relay client of Haven's holds a key: the one client that answers a relay's NIP-42 challenge is built by relay/verified.rs's identity_client(), around an authenticator that signs that answer and nothing else. Events are signed where they are built, never by a client."
    fi
    if (( $(grep -o 'automatic_authentication(' <<<"${view}" | wc -l) != $(grep -o 'automatic_authentication(false)' <<<"${view}" | wc -l) )); then
      lfail "(11) ${rel} sets a relay client's \`automatic_authentication\` to something other than the literal \`false\`. Every relay client of Haven's but identity_client()'s refuses a relay's NIP-42 challenge, and nothing may switch that."
    fi
    if grep -qE "${_MDK_RELAY_CLIENT}" <<<"${view}"; then
      lfail "(11) ${rel} names MDK's relay client or adapter, or its SDK client builder (NostrSdkRelayClient / NostrRelayClient / NostrTransportAdapter / network_proxy / nostr_builder / FiniteRequests). The first three act on whichever client they are handed and verify nothing themselves; the builder hands back the SDK's own ClientBuilder — a relay client built outside relay/verified.rs, with no policy of Haven's on it. The MDK runtime is handed Haven's own adapter (relay/runtime_transport.rs), over the publish client verified_client() built."
    fi
  done < <(grep -rlE --include='*.rs' 'Client|RelayPool|Relay|database|signer|automatic_authentication|uthenticator|NostrTransportAdapter|network_proxy|nostr_builder|FiniteRequests' "$@" 2>/dev/null | sort)

  # The adapter the MDK runtime is handed rides the publish client: built once,
  # over the client the session was opened with, and every session is opened
  # with RelayManager's.
  local manager="${core_dir}/relay/manager.rs" opening="${core_dir}/nostr/mls/open.rs"
  local mgr_product shipped calls built=0 opened=0 statement
  while IFS= read -r file; do
    rel="${file#"${REPO_ROOT}/"}"
    if [[ "${file}" == "${soak_dir}/"* ]]; then
      shipped="$(code_view "${file}" | _tight)"
    else
      shipped="$(_outside_test_modules "${file}" | _tight)"
    fi
    calls=$(( $(grep -o 'runtime_transport(' <<<"${shipped}" | wc -l) - $(grep -o 'fn runtime_transport(' <<<"${shipped}" | wc -l) ))
    if [[ "${file}" == "${opening}" ]]; then
      built="${calls}"
      if (( calls != 1 )) || [[ "${shipped}" != *"runtime_transport(o.client,"* ]]; then
        lfail "(11) nostr/mls/open.rs must build the runtime's transport exactly once outside its tests, over the client the session was opened with (\`runtime_transport(o.client, …)\`). The adapter sends every commit, Welcome and location on the client it is handed."
      fi
    elif (( calls > 0 )); then
      lfail "(11) ${rel} calls runtime_transport( outside a test module. The runtime's transport is built once, in nostr/mls/open.rs, over the publish client; a second one built here rides a client this check has not read."
    fi
    while IFS= read -r statement; do
      [[ -n "${statement}" ]] || continue
      opened=$(( opened + 1 ))
      if [[ "${statement}" != *".publish_client().clone()"* ]]; then
        lfail "(11) ${rel} opens a session without handing it RelayManager's publish client (a \`SessionHost::open…(\` call that does not pass \`….publish_client().clone()\`). Whatever client it is handed is the one every commit, Welcome and location is sent on; the identity's would put them on a connection that answered a NIP-42 challenge."
      fi
    done < <(_call_args 'SessionHost::open[a-z_]*' <<<"${shipped}")
  done < <(grep -rlE --include='*.rs' 'runtime_transport|SessionHost' "$@" 2>/dev/null | sort)
  if (( built == 0 )) && { [[ ! -f "${opening}" ]] || ! grep -q 'runtime_transport' "${opening}"; }; then
    lfail "(11) nostr/mls/open.rs is gone, or no longer names runtime_transport. It is where the runtime's transport is built over the publish client; without it this check cannot tell which client the adapter rides."
  fi
  if (( opened == 0 )); then
    lfail "(11) no \`SessionHost::open…(\` call outside a test module. The session's one opening is where the publish client is handed over; without it this check reads nothing and the handover is pinned nowhere."
  fi
  if [[ -f "${manager}" ]]; then
    mgr_product="$(_outside_test_modules "${manager}" | _tight)"
    if (( $(grep -o 'Self{client' <<<"${mgr_product}" | wc -l) != $(grep -o 'Self{client:verified_client(' <<<"${mgr_product}" | wc -l) )) \
      || [[ "${mgr_product}" != *'Self{client:verified_client('* ]]; then
      lfail "(11) relay/manager.rs builds a value whose \`client\` is not \`verified_client(…)\`. publish_client() hands \`self.client\` to the session's transport, so every \`Self { client … }\` in this file has to spell where that client came from."
    fi
    if [[ "${mgr_product}" != *'fn publish_client(&self)->&Client{&self.client}'* ]]; then
      lfail "(11) relay/manager.rs's publish_client() is no longer \`&self.client\`. It is the client the session's transport sends on, and the one this file builds with verified_client()."
    fi
  fi

  # A witness file that is gone, or no longer names a client at all, was never
  # visited above.
  for entry in "${TEST_WITNESS_FILES[@]}"; do
    case "${entry%%:*}" in
      core) tree="${core_dir}" ;;
      ffi) tree="${ffi_dir}" ;;
      *) tree="${soak_dir}" ;;
    esac
    entry="${entry#*:}"
    if ! grep -qF -- "${TEST_WITNESS_MARKER}" "${tree}/${entry%:*}" 2>/dev/null; then
      lfail "(11) ${entry%:*} carries no '${TEST_WITNESS_MARKER}' marker, expected exactly ${entry##*:}. A witness this check knows about is gone; change TEST_WITNESS_FILES with the test that removed it."
    fi
  done

  return "$_lf"
}

# ---------------------------------------------------------------------------
# 12. The identity's NIP-42 reach stays where the owner put it.
#
#     Owner-directed (2026-11-16, matching White Noise; narrowed 2026-12-19):
#     Haven answers a relay's NIP-42 challenge with the identity key for its
#     own inbox reads — nowhere else, and nothing Haven publishes is sent on a
#     connection that answered one: `auth-required:` to an anonymous send is
#     that relay's final refusal. Check 11 holds the one constructor; this
#     holds who may reach it. Each piece is one plausible line that every test
#     of an honest relay passes: a profile lookup on an identity client signs
#     the user in to a relay the user never chose (and makes
#     `memberPickerStrangerLookupNote`'s "the request carries no signature"
#     false), a circle REQ on one binds the identity to the circle's routing
#     id, a send on one binds it to what is sent, and a second construction of
#     the signer is a second copy of the key.
#
#     What is pinned, over each file's comment-stripped view:
#       * `identity_client` is named outside relay/verified.rs only in
#         IDENTITY_CLIENT_FILES — the per-call connections and the live
#         session's inbox socket — and outside their tests those files send
#         nothing on any client (`.send_event(`, `.send_msg(`, `.batch_msg(`,
#         `ClientMessage::Event`);
#       * the per-call helper (`with_identity_relay`) only in
#         IDENTITY_CALL_FILES — its own module, and the inbox reads;
#       * the authenticated resend is named nowhere, tests included
#         (`send_signed_once_authenticated`, `send_once_authenticated`,
#         `publish_authenticated`, `AuthSendOutcome`, `auth_send_ceiling`,
#         `IdentityUse`, `.authenticating(`);
#       * the path every commit, Welcome and location leaves by — every file
#         under `nostr/mls/`, `relay/runtime_transport.rs` and
#         `relay/fanout.rs` — never names the signer, the constructor, the
#         helper or the module that holds them;
#       * a kind-22242 event (`Kind::Authentication`, `ClientAuthentication`,
#         `EventBuilder::auth(`, the number) only in AUTH_EVENT_FILES or inside
#         a top-level `#[cfg(test)] mod`: the signer builds the answer, and
#         nothing else in the product has a reason to make one;
#       * `Nip42Signer::new(` outside test modules only in circle/manager.rs,
#         from the session's own keys;
#       * the profile module and the discovery plane never name the signer,
#         the constructor, the helpers or the module that holds them;
#       * relay/identity.rs registers one relay, with the publish pool's
#         options as they are and for reading only
#         (`.opts(publish_relay_options()).capabilities(RelayCapabilities::READ)`),
#         and names no other capability: the SDK sends no `EVENT` to a relay
#         registered without WRITE;
#       * no file takes a relay's capability handle outside a test
#         (`.capabilities()` with no argument, `::capabilities(`,
#         `AtomicRelayCapabilities`): its `add` and `store` give a
#         registered relay a direction it was not registered with — in
#         `nostr-sdk` 0.45.6 the only way besides a second registration
#         (`pool/mod.rs`) — so read-only stays decided where the relay is
#         registered. `leaf_node().capabilities()`, an MLS leaf's list, is
#         set aside by that spelling;
#       * in relay/live_sync/session.rs `build_engine_client` is exactly
#         `verified_client(live_pool_options(), Some(Monitor::new(64)))` and
#         takes no signer; `build_inbox_client` is exactly
#         `identity_client(signer, live_pool_options(), Some(Monitor::new(64)))`
#         and is called once; and `identity_client(` appears nowhere else
#         there outside the tests. The inbox socket's pool answers a
#         challenge (owner-directed 2026-11-16); the engine's never does.
#     A name, not a call: a function passed by name reaches the same code. Not
#     read: `tests/`, and a re-export under another name. Not seen: the live
#     inbox pool's relays are registered by `register_live` with the SDK's
#     default capabilities, so that nothing is sent on them rests on the
#     no-send pin above, not on a capability; and which of the two clients
#     the session then uses for what.
# ---------------------------------------------------------------------------
readonly -a IDENTITY_CLIENT_FILES=('relay/identity.rs' 'relay/live_sync/session.rs')
readonly -a IDENTITY_CALL_FILES=('relay/identity.rs' 'relay/manager.rs')
# recording_front.rs is compiled only with `test-utils`: the gating front that
# checks the AUTH frames it is sent.
readonly -a AUTH_EVENT_FILES=('relay/nip42.rs' 'relay/recording_front.rs')
# With every file under nostr/mls/, the path what Haven publishes leaves by.
readonly -a ANONYMOUS_SEND_FILES=('relay/runtime_transport.rs' 'relay/fanout.rs')
readonly _IDENTITY_CLIENT_NAME='(^|[^A-Za-z0-9_])identity_client([^A-Za-z0-9_]|$)'
readonly _IDENTITY_CALL_NAME='(^|[^A-Za-z0-9_])with_identity_relay([^A-Za-z0-9_]|$)'
readonly _AUTH_RESEND='(^|[^A-Za-z0-9_])(send_signed_once_authenticated|send_once_authenticated|publish_authenticated|AuthSendOutcome|auth_send_ceiling|IdentityUse)([^A-Za-z0-9_]|$)|\.authenticating\('
readonly _AUTH_EVENT='Kind::Authentication|ClientAuthentication|EventBuilder::auth\(|(^|[^0-9A-Za-z_])22242([^0-9A-Za-z_]|$)'
readonly _IDENTITY_ANY='(^|[^A-Za-z0-9_])(Nip42Signer|nip42_signer|identity_client|with_identity_relay|IdentityRelay)([^A-Za-z0-9_]|$)|relay::(identity|nip42)([^A-Za-z0-9_]|$)'
readonly _CLIENT_SEND='\.(send_event|send_event_to|send_event_builder|send_msg|batch_msg)\(|ClientMessage::(Event|event)([^A-Za-z0-9_]|$)'

# Whether <file> is <core-dir>/<one of the remaining args>.
_core_file_in() { # <file> <core-dir> <rel>...
  local file="$1" dir="$2" rel
  shift 2
  for rel in "$@"; do
    [[ "${file}" == "${dir}/${rel}" ]] && return 0
  done
  return 1
}

check_identity_scope() { # <core-src-dir> <ffi-src-dir> <soak-src-dir>
  local core_dir="$1" ffi_dir="$2" soak_dir="$3"
  _lf=0
  local file rel view product
  while IFS= read -r file; do
    rel="${file#"${REPO_ROOT}/"}"
    view="$(code_view "${file}")"
    if [[ "${file}" == "${soak_dir}/"* ]]; then
      product="${view}"
    else
      product="$(_outside_test_modules "${file}")"
    fi

    if [[ "${file}" != "${core_dir}/relay/verified.rs" ]] \
      && grep -qE "${_IDENTITY_CLIENT_NAME}" <<<"${view}" \
      && ! _core_file_in "${file}" "${core_dir}" "${IDENTITY_CLIENT_FILES[@]}"; then
      lfail "(12) ${rel} names identity_client. The client that answers a NIP-42 challenge with the identity key is built for the per-call connections (relay/identity.rs) and the live session's inbox socket, and nowhere else: anything else on it is signed in to its relay as the user. Change IDENTITY_CLIENT_FILES only with the owner's decision that needs it."
    fi
    if grep -qE "${_IDENTITY_CALL_NAME}" <<<"${view}" \
      && ! _core_file_in "${file}" "${core_dir}" "${IDENTITY_CALL_FILES[@]}"; then
      lfail "(12) ${rel} names an identity connection helper (with_identity_relay). It authenticates as the user, and is for the account's own inbox reads alone. Change IDENTITY_CALL_FILES only with the owner's decision that needs it."
    fi
    if grep -qE "${_AUTH_RESEND}" <<<"${view}"; then
      lfail "(12) ${rel} names the authenticated resend (send_signed_once_authenticated / send_once_authenticated / publish_authenticated / AuthSendOutcome / auth_send_ceiling / IdentityUse / .authenticating(). Nothing Haven publishes is sent on a connection that answered a NIP-42 challenge (owner-directed 2026-12-19): \`auth-required:\` is a relay's final refusal, and the identity's connections only read."
    fi
    if { [[ "${file}" == "${core_dir}/nostr/mls/"* ]] || _core_file_in "${file}" "${core_dir}" "${ANONYMOUS_SEND_FILES[@]}"; } \
      && grep -qE "${_IDENTITY_ANY}" <<<"${view}"; then
      lfail "(12) ${rel} reaches the identity's NIP-42 signer or connections from the send path. Every commit, Welcome and location leaves through this file family, and nothing Haven publishes is sent on a connection that answered a NIP-42 challenge."
    fi
    if grep -qE "${_AUTH_EVENT}" <<<"${product}" \
      && ! _core_file_in "${file}" "${core_dir}" "${AUTH_EVENT_FILES[@]}"; then
      lfail "(12) ${rel} makes a NIP-42 authentication event (Kind::Authentication / ClientAuthentication / EventBuilder::auth( / 22242) outside the signer. relay/nip42.rs builds the answer to a challenge; product code has no other reason to make one."
    fi
    if grep -q 'Nip42Signer::new(' <<<"${product}" \
      && [[ "${file}" != "${core_dir}/circle/manager.rs" ]]; then
      lfail "(12) ${rel} builds a Nip42Signer. It is built once, in CircleManager::new from the session's own keys, and handed out as nip42_signer(): a second construction is a second copy of the identity's secret."
    fi
    if [[ "${file}" == "${core_dir}/profile/"* || "${file}" == "${core_dir}/relay/discovery.rs" ]] \
      && grep -qE "${_IDENTITY_ANY}" <<<"${view}"; then
      lfail "(12) ${rel} reaches the identity's NIP-42 signer or connections. A profile lookup or a discovery read is never signed in: the user-visible promise is that it carries no signature and cannot answer a relay's challenge (memberPickerStrangerLookupNote)."
    fi
  done < <(grep -rlE --include='*.rs' 'identity_client|with_identity_relay|_authenticated|AuthSendOutcome|auth_send_ceiling|IdentityUse|authenticating|Authentication|EventBuilder::auth|22242|Nip42Signer|nip42_signer|IdentityRelay|relay::identity|relay::nip42' "${core_dir}" "${ffi_dir}" "${soak_dir}" 2>/dev/null | sort)

  # The files that build the identity's client send nothing on any client: a
  # send there could ride a connection that answered a challenge.
  local hits
  for rel in "${IDENTITY_CLIENT_FILES[@]}"; do
    [[ -f "${core_dir}/${rel}" ]] || continue
    hits="$(_outside_test_modules "${core_dir}/${rel}" | _tight | grep -oE "${_CLIENT_SEND}" | sed -E 's/[^A-Za-z0-9_]$//' | LC_ALL=C sort -u | tr '\n' ' ')"
    if [[ -n "${hits}" ]]; then
      lfail "(12) ${rel} sends on a relay client outside its tests (${hits}). It builds the identity's client, and nothing Haven publishes is sent on a connection that answered a NIP-42 challenge: these files' clients only read."
    fi
  done

  # The per-call connection's one relay: the publish pool's options (no
  # reconnect, no ping) as they are, and for reading only. A reconnecting
  # identity socket re-authenticates for as long as its task lives; one that
  # can write can carry an EVENT.
  local identity_rs="${core_dir}/relay/identity.rs" statement registered=0
  if [[ -f "${identity_rs}" ]]; then
    product="$(_outside_test_modules "${identity_rs}" | _tight)"
    while IFS= read -r statement; do
      [[ -n "${statement}" ]] || continue
      registered=$(( registered + 1 ))
      if [[ "${statement}" != *").opts(publish_relay_options()).capabilities(RelayCapabilities::READ).await"* ]] \
        || (( $(grep -o '\.opts(' <<<"${statement}" | wc -l) != 1 )) \
        || (( $(grep -o '\.capabilities(' <<<"${statement}" | wc -l) != 1 )) \
        || grep -qE '\.(reconnect|ping|sleep_when_idle|verify_subscriptions|ban_relay_on_mismatch|retry_interval|adjust_retry_interval|flags|read|write)\(' <<<"${statement}"; then
        lfail "(12) relay/identity.rs registers its relay with options other than the publish pool's, read-only: an \`.add_relay(\` is not \`.opts(publish_relay_options()).capabilities(RelayCapabilities::READ)\` as it is. A reconnecting identity socket keeps re-authenticating as the user; one that can write can carry an EVENT on a connection that answered a NIP-42 challenge."
      fi
    done < <(grep -oE '(\.|::)add_relay\([^;]*;' <<<"${product}")
    if (( registered != 1 )); then
      lfail "(12) relay/identity.rs registers its relay with options other than the publish pool's, read-only: found ${registered} \`.add_relay(\` statement(s) outside its tests, expected exactly one — a per-call identity client holds the one relay that is read."
    fi
    if (( $(grep -o 'RelayCapabilities::' <<<"${product}" | wc -l) != $(grep -oE 'RelayCapabilities::READ([^A-Za-z0-9_]|$)' <<<"${product}" | wc -l) )); then
      lfail "(12) relay/identity.rs registers its relay with options other than the publish pool's, read-only: it names a capability other than RelayCapabilities::READ. The SDK sends no EVENT to a relay registered without WRITE, which is what keeps a send off an authenticated connection."
    fi
  fi

  # ...and read-only is decided there and nowhere after: the handle a relay
  # hands out (`Relay::capabilities()`) can `add`, `store` or `remove` a
  # direction on a live connection. `leaf_node().capabilities()` is an MLS
  # leaf's list, another type.
  local handle
  while IFS= read -r file; do
    if [[ "${file}" == "${soak_dir}/"* ]]; then
      product="$(code_view "${file}" | _tight)"
    else
      product="$(_outside_test_modules "${file}" | _tight)"
    fi
    handle="$(grep -oE '([A-Za-z0-9_]+\(\))?\.capabilities\(\)|::capabilities\(|AtomicRelayCapabilities' <<<"${product}" | grep -vxF 'leaf_node().capabilities()' | LC_ALL=C sort -u | tr '\n' ' ')"
    if [[ -n "${handle}" ]]; then
      lfail "(12) ${file#"${REPO_ROOT}/"} takes a relay's capability handle outside a test (${handle% }). A connection's directions are set once, where it is registered; through the handle a later \`add\`, \`store\` or \`remove\` changes them, and an identity connection registered for reading could then carry an EVENT on a connection that answered a NIP-42 challenge."
    fi
  done < <(grep -rlE --include='*.rs' 'capabilities' "${core_dir}" "${ffi_dir}" "${soak_dir}" 2>/dev/null | sort)

  # The live session's two pools: the engine's is anonymous, and the inbox
  # socket's is the one identity client there, built once.
  local session_rs="${core_dir}/relay/live_sync/session.rs" engine inbox
  if [[ -f "${session_rs}" ]]; then
    _defined_once 12 product "${session_rs}" build_engine_client build_inbox_client
    product="$(_outside_test_modules "${session_rs}" | _tight)"
    engine="$(_product_fn_tight 'build_engine_client' "${session_rs}")"
    inbox="$(_product_fn_tight 'build_inbox_client' "${session_rs}")"
    if [[ "${engine}" != 'fn build_engine_client()->Client{verified_client(live_pool_options(),Some(Monitor::new(64)))}' ]]; then
      lfail "(12) relay/live_sync/session.rs: build_engine_client() is no longer exactly \`verified_client(live_pool_options(), Some(Monitor::new(64)))\`, taking no signer. The engine pool carries every circle's REQs: built by identity_client() it answers a relay's NIP-42 challenge as the user, on a socket that carries each circle's routing id."
    fi
    if [[ "${inbox}" != 'fn build_inbox_client(signer:Arc<Nip42Signer>)->Client{identity_client(signer,live_pool_options(),Some(Monitor::new(64)))}' ]] \
      || (( $(grep -oE '(^|[^A-Za-z0-9_])identity_client\(' <<<"${product}" | wc -l) != 1 )) \
      || (( $(grep -oE '(^|[^A-Za-z0-9_])build_inbox_client\(' <<<"${product}" | wc -l) != 2 )); then
      lfail "(12) relay/live_sync/session.rs: the inbox socket's client is no longer the one identity client there — build_inbox_client() exactly \`identity_client(signer, live_pool_options(), Some(Monitor::new(64)))\`, called once, and identity_client( nowhere else outside the tests. A second is a second pool signed in to its relays as the user."
    fi
  fi
  return "$_lf"
}

# ---------------------------------------------------------------------------
# 13. The live pools never retry, and dial only fresh relay objects.
#
#     The engine and inbox pools register every relay with
#     `RelayOptions::new().reconnect(false)` and Haven re-dials, always on a
#     fresh object. With the pool's retry on, the connection task a pause or a
#     stop wakes before the crate stores `Terminated` can sleep on its retry
#     and dial again behind it, so a paused or stopped session holds a socket;
#     and `connect()` on a used object can be lost to its exiting task or
#     aborted by a termination latched on it, while a pool-wide connect dials
#     every object in the pool. Each regression is one plausible line that
#     every test of an honest relay passes: a bare `Client::add_relay` (it
#     registers with the SDK's defaults, the retry ON), `RelayOptions::new()`
#     without the override, a chained `.reconnect(true)`, or the
#     `client.connect().await` the session used to make.
#
#     What is pinned, over the comment-stripped view of every `.rs` file under
#     `relay/live_sync/` outside its top-level `#[cfg(test)] mod`s (tests build
#     witnesses of their own):
#       (a) `fn live_relay_options` is defined once, in session.rs, and its
#           body is exactly `RelayOptions::new().reconnect(false)`: any other
#           builder call can undo the override or another default;
#       (b) no method is chained after a `live_relay_options()` call — check
#           4's builder trap, on this pool;
#       (c) `.add_relay`, `.add_relays`, `.add_read_relay`, `.add_write_relay`,
#           `.add_discovery_relay` and `.add_gossip_relay` (or `::` before
#           them) appear once, in
#           `fn register_live`, whose whole body is
#           `let _ = client.add_relay(url).opts(live_relay_options()).await;`
#           — the registration is a builder whose own setters run after
#           `.opts(`, so nothing may follow it; a url already in a pool keeps
#           the options it was registered with, so this is the one way in;
#       (d) `.connect`, `.try_connect`, `.connect_relay`, `.try_connect_relay`,
#           `.connect_with_timeout` and the registration builder's
#           `.and_connect` (or `::` before them) appear once, in
#           `fn dial(relay: &Relay)`, as `relay.connect()`.
#     Check 5 already refuses `.ping(false)` and `.sleep_when_idle(` anywhere in
#     session.rs, and check 4 holds the publish pool's registrations; neither
#     reads what this one does.
#     Not seen: whether the object handed to `dial` is fresh (`dial_fresh`'s and
#     `redial_one`'s status tests, held by the tests that count reused dials); a
#     registration or connect made through a helper defined outside
#     `relay/live_sync/` or through a macro; text in a string literal that spells
#     a call; and a `#[cfg(test)]` item that is not a `mod`, which reads as
#     product code.
# ---------------------------------------------------------------------------
readonly _LIVE_ADD='(\.|::)(add_relay|add_relays|add_read_relay|add_write_relay|add_discovery_relay|add_gossip_relay)([^A-Za-z0-9_]|$)'
readonly _LIVE_CONNECT='(\.|::)(connect|try_connect|connect_relay|try_connect_relay|connect_with_timeout|and_connect)([^A-Za-z0-9_]|$)'

# The first definition of `fn <name>` in <file> outside its test modules,
# comment-stripped and flattened by `_tight`, from `fn` to its closing brace.
# The name is matched whole, so `dial` is never `dial_fresh`. Empty if none.
_product_fn_tight() { # <fn-name> <file>
  local view start
  view="$(code_view "$2")"
  while IFS=: read -r start _; do
    _in_test_module "$2" "${start}" && continue
    sed -n "${start},\$p" <<<"${view}" | awk "${LITERAL_FREE}"'
      {
        print
        lfree = literal_free($0); o = gsub(/[{]/, "&", lfree); c = gsub(/[}]/, "&", lfree)
        depth += o - c
        if (o > 0) seen = 1
        if (seen && depth <= 0) exit
      }' | _tight | sed -E "s/^.*(fn $1[(<])/\\1/"
    return
  done < <(grep -nE "(^|[^A-Za-z0-9_])fn $1[[:space:]]*[(<]" <<<"${view}")
}

# The distinct spellings of <ERE> in stdin, e.g. "`.add_relays` `.connect`",
# after one occurrence of <allowed> (the helper's own call) is set aside.
_extra_spellings() { # <ERE> <allowed>
  grep -oE "$1" | sed -E 's/[^A-Za-z0-9_]$//' \
    | awk -v allowed="$2" '$0 == allowed && !spent { spent = 1; next } { print }' \
    | LC_ALL=C sort -u | sed 's/.*/`&`/' | tr '\n' ' ' | sed 's/ $//'
}

check_live_pools_never_retry() { # <live-sync-dir> <session.rs>
  local dir="$1" session="$2"
  _lf=0

  local options register dial
  _defined_once 13 product "${session}" register_live dial
  options="$(_product_fn_tight 'live_relay_options' "${session}")"
  register="$(_product_fn_tight 'register_live' "${session}")"
  dial="$(_product_fn_tight 'dial' "${session}")"

  # (a) The options: once, and nothing but the override.
  if [[ -z "${options}" ]]; then
    lfail "(13) $(basename "${session}") defines no live_relay_options() outside its tests. It is the one set of options a live pool registers a relay with; without it this check reads nothing and the retry is pinned off nowhere."
  elif [[ "${options}" != *".reconnect(false)"* ]] || (( $(grep -o '\.reconnect(' <<<"${options}" | wc -l) != 1 )); then
    lfail "(13) live_relay_options() no longer turns the pool's retry off (\`.reconnect(false)\`, once). RelayOptions reconnects by default, and a connection task the pause or the stop wakes before the crate stores Terminated then sleeps on its retry and dials again behind it: a paused or stopped session holding a socket."
  elif [[ "${options}" != 'fn live_relay_options()->RelayOptions{RelayOptions::new().reconnect(false)}' ]]; then
    lfail "(13) live_relay_options() is no longer exactly RelayOptions::new().reconnect(false). Every other option of the live pools is RelayOptions' default, what Client::add_relay composed before; a further builder call can undo the override or another default (check 5 keeps the ping on, and nothing may sleep)."
  fi

  # (c)/(d) The one registration and the one dial, each in its own helper.
  if [[ -z "${register}" ]]; then
    lfail "(13) $(basename "${session}") defines no register_live() outside its tests. It is the one way a relay enters a live pool; without it the registration this check allows has no place to be."
  elif [[ "${register}" != 'fn register_live(client:&Client,url:&str){let _=client.add_relay(url).opts(live_relay_options()).await;}' ]]; then
    lfail "(13) register_live() no longer registers through \`client.add_relay(url).opts(live_relay_options())\` and nothing else, once. A bare Client::add_relay registers the relay with the pool's retry ON, a builder call after \`.opts(\` overrides what it set, and any other options argument is options this check has not read."
  fi
  if [[ -z "${dial}" ]]; then
    lfail "(13) $(basename "${session}") defines no dial() outside its tests. It is the one place a live pool's relay is dialled, one fresh object at a time; without it this check cannot tell that dial from a pool-wide connect."
  elif ! grep -qE '^fn dial\(relay:&(nostr_sdk::(prelude::)?)?Relay\)' <<<"${dial}" \
    || [[ "${dial}" != *"relay.connect()"* ]] \
    || (( $(grep -oE "${_LIVE_CONNECT}" <<<"${dial}" | wc -l) != 1 )); then
    lfail "(13) dial() no longer dials the one relay object it is handed (\`fn dial(relay: &Relay)\` calling \`relay.connect()\`, once). A connect on a client or a pool dials every object it holds, used ones included."
  fi

  # Everywhere in the live-sync code: the helpers' own calls and nothing else.
  local file rel product tight defs=0 add_ok connect_ok extra chained
  while IFS= read -r file; do
    rel="${file#"${REPO_ROOT}/"}"
    product="$(_outside_test_modules "${file}")"
    tight="$(_tight <<<"${product}")"
    add_ok='' connect_ok=''
    [[ "${file}" == "${session}" ]] && add_ok='.add_relay' connect_ok='.connect'

    defs=$(( defs + $(grep -cE '(^|[^A-Za-z0-9_])fn live_relay_options[[:space:]]*[(<]' <<<"${product}") ))

    # (b) The builder trap: carrying the call is not keeping what it returns.
    chained="$(grep -oE 'live_relay_options\(\)\.[A-Za-z_][A-Za-z0-9_]*' <<<"${tight}" | sed 's/^live_relay_options()//' | LC_ALL=C sort -u | sed 's/.*/`&`/' | tr '\n' ' ' | sed 's/ $//')"
    if [[ -n "${chained}" ]]; then
      lfail "(13) ${rel} chains a builder call after live_relay_options() (${chained}). The options are a builder, so this registers a relay with options other than the pinned ones — \`.reconnect(true)\` restores the retry the live pools must not run."
    fi

    extra="$(_extra_spellings "${_LIVE_ADD}" "${add_ok}" <<<"${product}")"
    if [[ -n "${extra}" ]]; then
      lfail "(13) ${rel} registers a relay in a live pool outside register_live() (${extra}). A bare Client::add_relay registers with the pool's retry ON, and a url already in the pool keeps the options it was first registered with: register_live(client, url) is the one way in."
    fi
    extra="$(_extra_spellings "${_LIVE_CONNECT}" "${connect_ok}" <<<"${product}")"
    if [[ -n "${extra}" ]]; then
      lfail "(13) ${rel} dials a live pool outside dial() (${extra}). A pool-wide or by-url connect dials every object it reaches, used ones included: such a dial can be lost to the object's exiting task or aborted by a termination latched on it. Rebuild an ended object (rebuild_ended) and dial the fresh one through dial()."
    fi
  done < <(find "${dir}" -type f -name '*.rs' 2>/dev/null | LC_ALL=C sort)

  if (( defs > 1 )); then
    lfail "(13) the live-sync code defines live_relay_options() ${defs} times outside its tests, expected once, in $(basename "${session}"). A second definition is a second set of options a live pool can be registered with, read by nothing here."
  fi

  return "$_lf"
}

# ---------------------------------------------------------------------------
# THE REGISTRY. One list, driven by BOTH the production run and `--self-test`.
#
# It used to be two: the production block enumerated the checks, and the
# self-test's own runner enumerated them again. Deleting a check from the
# production block therefore left every self-test fixture green — the fixtures
# proved the checks WORK, never that they RUN — and a real regression rode into
# the tree with both CI steps at rc 0. With one list a check unwired from
# production is unwired from the fixtures too, and the fixtures for it go red.
#
# The other half of that hole (a check written and never wired ANYWHERE) is
# closed by the self-test's wiring fixture, which asserts that every `check_*`
# function defined in this file is invoked from here.
# ---------------------------------------------------------------------------
run_all_checks() { # <core-src-dir> <ffi-src-dir> <manager.rs> <session.rs> <api.rs> <soak-src-dir>
  local core_dir="$1" ffi_dir="$2" manager="$3" session="$4" api="$5" soak_dir="$6" rc=0
  check_no_verify_subscriptions_enabled "${core_dir}" "${ffi_dir}" || rc=1
  check_publish_pool_options "${manager}" || rc=1
  check_no_shortcut_registration "${core_dir}" "${ffi_dir}" "${soak_dir}" || rc=1
  check_engine_pool_options "${session}" || rc=1
  check_ffi_add_relay "${api}" || rc=1
  check_ffi_core_delegations "${api}" || rc=1
  check_ffi_sync_reads_cannot_panic "${api}" || rc=1
  check_relay_events_verified "${core_dir}" "${ffi_dir}" "${soak_dir}" || rc=1
  check_identity_scope "${core_dir}" "${ffi_dir}" "${soak_dir}" || rc=1
  check_live_pools_never_retry "${core_dir}/relay/live_sync" "${session}" || rc=1
  return "${rc}"
}

if [[ "${1:-}" != "--self-test" ]]; then
  for p in "${CORE_SRC_DIR}" "${FFI_SRC_DIR}" "${SOAK_SRC_DIR}"; do
    [[ -d "${p}" ]] || { echo "ERROR: ${p} not found" >&2; exit 2; }
  done
  for p in "${SESSION_FILE}" "${MANAGER_FILE}" "${API_FILE}"; do
    [[ -f "${p}" ]] || { echo "ERROR: ${p} not found" >&2; exit 2; }
  done

  log "Checking both pools' options, the burst close path, the bridge's forwarding and the one verifying client constructor ..."
  run_all_checks "${CORE_SRC_DIR}" "${FFI_SRC_DIR}" "${MANAGER_FILE}" "${SESSION_FILE}" \
    "${API_FILE}" "${SOAK_SRC_DIR}" || FAILED=1
fi

# ---------------------------------------------------------------------------
# --self-test: hermetic fixtures for the function-shaped checks above.
#
# Every fixture runs the WHOLE check set over a small tree that mirrors today's
# shapes, and asserts on the message as well as the rc — a guard that fails for
# the wrong reason is a guard that will pass for the wrong reason later. Both
# anti-vacuity directions are covered: the clean tree must PASS (including the
# two `sleep_when_idle` comments, which describe the option rather than setting
# it), and every mutation must name the check it broke.
#
# The count is pinned by EQUALITY, not a floor: a floor lets a deleted fixture
# hide under the slack.
# ---------------------------------------------------------------------------
self_test() {
  local -r SELF_TEST_FIXTURES=239
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  local core="${tmp}/core" ffi="${tmp}/ffi" soak="${tmp}/soak"
  local manager="${core}/relay/manager.rs"
  local session="${core}/relay/live_sync/session.rs"
  local verified="${core}/relay/verified.rs"
  local api="${ffi}/api.rs"
  local doubles="${soak}/rig/doubles.rs"
  local identity_rs="${core}/relay/identity.rs"
  local blossom="${core}/profile/blossom.rs"
  local opening="${core}/nostr/mls/open.rs"
  local transport="${core}/relay/runtime_transport.rs"

  _clean_tree() {
    rm -rf "${core}" "${ffi}" "${soak}"
    mkdir -p "${core}/relay/live_sync" "${core}/profile" "${core}/circle" "${core}/nostr/mls" "${ffi}" "${soak}/rig" "${soak}/scenarios"

    cat >"${verified}" <<'RS'
//! A comment naming Client::builder() and verify_signature() constructs and
//! checks nothing.
use nostr_sdk::authenticator::Authenticator;

use super::nip42::Nip42Signer;

#[derive(Debug)]
struct VerifiedEvents {
    answers_auth: bool,
}

impl AdmitPolicy for VerifiedEvents {
    fn admit_event<'a>(
        &'a self,
        _relay_url: &'a RelayUrl,
        _subscription_id: &'a SubscriptionId,
        event: &'a Event,
    ) -> Admission<'a> {
        // `verify`, never `verify_signature`.
        let status = if event.verify().is_ok() {
            AdmitStatus::Success
        } else {
            AdmitStatus::Rejected { reason: None }
        };
        Box::pin(async move { Ok(status) })
    }

    fn admit_auth<'a>(&'a self, _relay_url: &'a RelayUrl) -> Admission<'a> {
        let status = if self.answers_auth {
            AdmitStatus::Success
        } else {
            AdmitStatus::Rejected { reason: None }
        };
        Box::pin(async move { Ok(status) })
    }
}

fn build(
    authenticator: Option<Arc<dyn Authenticator>>,
    opts: VerifiedOptions,
    monitor: Option<Monitor>,
) -> Client {
    let mut builder = Client::builder().admit_policy(VerifiedEvents {
        answers_auth: authenticator.is_some(),
    });
    builder.authenticator = authenticator;
    builder.monitor = monitor;
    builder.build()
}

pub fn verified_client(opts: VerifiedOptions, monitor: Option<Monitor>) -> Client {
    build(None, opts, monitor)
}

pub fn identity_client(
    signer: Arc<Nip42Signer>,
    opts: VerifiedOptions,
    monitor: Option<Monitor>,
) -> Client {
    build(Some(signer), opts, monitor)
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn a_pool_client_without_the_policy_hands_back_a_forgery() {
        let events = fetched(&Client::builder().build()).await;
    }
}
RS

    cat >"${identity_rs}" <<'RS'
pub async fn with_identity_relay(signer: Arc<Nip42Signer>, url: &RelayUrl) -> Result<(), NotDialled> {
    let client = identity_client(Arc::new(signer.answering_once()), VerifiedOptions::default(), None);
    client
        .add_relay(url.as_str())
        .opts(publish_relay_options())
        .capabilities(RelayCapabilities::READ)
        .await
        .map_err(|_| NotDialled)?;
    client.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    async fn a_read_only_relay_refuses_an_event(conn: &IdentityRelay, event: &Event) {
        let sent = conn.relay.send_msg(ClientMessage::Event(Cow::Borrowed(event))).await;
        assert!(sent.is_err());
    }
}
RS

    cat >"${core}/relay/nip42.rs" <<'RS'
use nostr_sdk::authenticator::Authenticator;

pub struct Nip42Signer {
    public_key: PublicKey,
}

impl Nip42Signer {
    fn answer(&self, relay: &RelayUrl, challenge: &str) -> Result<Event, Error> {
        ClientAuthentication::new(challenge, relay.clone()).finalize(&self.keys())
    }
}

impl Authenticator for Nip42Signer {
    fn make_auth_event<'a>(&'a self, relay_url: &'a RelayUrl, challenge: &'a str) -> Answer<'a> {
        let answer = self.answer(relay_url, challenge);
        Box::pin(async move { answer })
    }
}
RS

    cat >"${core}/circle/manager.rs" <<'RS'
impl CircleManager {
    pub fn new(data_dir: &Path, keys: &Keys, latch: Arc<SendsLatch>) -> Self {
        let relays = Arc::new(RelayManager::new());
        let host = SessionHost::open(
            data_dir,
            keys,
            relays.publish_client().clone(),
            latch,
        );
        Self { host, relays, nip42_signer: Arc::new(Nip42Signer::new(keys)) }
    }

    pub fn nip42_signer(&self) -> Arc<Nip42Signer> {
        Arc::clone(&self.nip42_signer)
    }
}
RS

    # The session's opening and the adapter it builds over the publish client.
    cat >"${opening}" <<'RS'
impl SessionHost {
    pub fn open(data_dir: &Path, keys: &Keys, client: Client, latch: Arc<SendsLatch>) -> Self {
        open_host(Opening { data_dir, keys, client, latch })
    }
}

fn open_host(o: Opening<'_>) -> SessionHost {
    let transport = runtime_transport(o.client, storage.clone(), o.latch);
    SessionHost::over(transport)
}

#[cfg(test)]
mod tests {
    fn host(dir: &Path) -> SessionHost {
        SessionHost::open_unencrypted(dir, &Keys::generate(), client())
    }
}
RS

    cat >"${transport}" <<'RS'
/// Nothing here is sent as the identity: no signer, no identity connection.
pub fn runtime_transport(client: Client, store: Store, latch: Arc<SendsLatch>) -> RuntimeTransport {
    assemble(OneRelay::new(client), store, latch)
}

#[cfg(test)]
mod tests {
    fn rig() -> RuntimeTransport {
        runtime_transport(client(), store(), latch())
    }
}
RS

    # The Blossom HTTP client and an in-process test relay: neither is a relay
    # client, and both spell a token the scan looks for.
    cat >"${core}/profile/blossom.rs" <<'RS'
fn http() -> reqwest::Client {
    reqwest::Client::builder().build().unwrap_or_default()
}

// A profile lookup is never signed in: no identity_client, no Nip42Signer.

#[cfg(test)]
mod tests {
    async fn relay() -> LocalRelay {
        nostr_relay_builder::prelude::LocalRelay::new(RelayBuilder::default())
    }
}
RS

    cat >"${doubles}" <<'RS'
impl TestRelay {
    pub async fn start(tag: RelayTag) -> Self {
        let witness = Client::builder().build(); // test witness
        witness.subscribe(Filter::new(), None).await.expect("witness subscribes");
    }
}
RS

    cat >"${soak}/scenarios/s09_cursor_poisoning.rs" <<'RS'
async fn witness_on(url: &str) -> Client {
    let witness = Client::builder().build(); // test witness
    witness
}
RS

    cat >"${manager}" <<'RS'
const PUBLISH_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(10);

/// Prose naming ping(false) and sleep_when_idle must satisfy nothing.
fn publish_relay_options() -> RelayOptions {
    RelayOptions::default()
        .ping(false)
        .reconnect(false)
        .sleep_when_idle(SleepWhenIdle::Enabled {
            timeout: PUBLISH_POOL_IDLE_TIMEOUT,
        })
}

impl RelayManager {
    pub fn new() -> Self {
        Self {
            client: verified_client(VerifiedOptions::default(), None),
            clock: device_clock(),
        }
    }

    pub(crate) const fn publish_client(&self) -> &Client {
        &self.client
    }

    // A comment naming NostrSdkRelayClient::new(other) hands nothing over.
    async fn fresh_publish_target(client: &Client, url: &RelayUrl) -> Option<Relay> {
        match client.add_relay(url).opts(publish_relay_options()).await {
            Ok(newly_added) => log::debug!("add_relay: {newly_added}"),
            Err(_) => return None,
        }
        client.relay(url).await.ok().flatten()
    }

    async fn own_inbox(&self, signer: &Arc<Nip42Signer>, url: &RelayUrl) -> Read {
        with_identity_relay(Arc::clone(signer), url).await
    }

    async fn read_one_relays_answer(relay: &Relay, filter: Filter) {
        // auto-closing REQ: the REQ closes on EOSE, so nothing is registered in
        // the pool's long-lived subscription map.
        let req = relay.subscribe(filter).with_id(id.clone());
        let _ = req.close_on(policy).await;
    }
}

#[cfg(test)]
mod tests {
    const UNDIALLED_RELAY: &str = "wss://relay.example";

    #[tokio::test]
    async fn a_relay_registered_with_the_sdks_defaults_pings() {
        let manager = RelayManager::new();
        let added = manager.client.add_relay(UNDIALLED_RELAY).await; // negative control
        added.expect("register the relay");
    }
}
RS

    cat >"${session}" <<'RS'
fn build_inbox_client(signer: Arc<Nip42Signer>) -> Client {
    identity_client(signer, live_pool_options(), Some(Monitor::new(64)))
}

fn build_engine_client() -> Client {
    verified_client(live_pool_options(), Some(Monitor::new(64)))
}

/// Every relay of the engine and inbox pools.
fn live_relay_options() -> RelayOptions {
    RelayOptions::new().reconnect(false)
}

/// The one way a relay enters either live pool.
async fn register_live(client: &Client, url: &str) {
    let _ = client.add_relay(url).opts(live_relay_options()).await;
}

/// Dials each fresh relay object: never `connect()` on one used before.
async fn dial_fresh(client: &Client) {
    for relay in client.relays().await.values() {
        if relay.status() == RelayStatus::Initialized {
            dial(relay);
        }
    }
}

/// Every dial of the live pools goes through here.
fn dial(relay: &nostr_sdk::Relay) {
    #[cfg(test)]
    if relay.status() != RelayStatus::Initialized {
        REUSED_DIALS.set(REUSED_DIALS.get() + 1);
    }
    relay.connect();
}

/// Replaces each relay object whose connection ended with a fresh one.
async fn rebuild_ended(client: &Client) -> Vec<RelayUrl> {
    let ended: Vec<RelayUrl> = client
        .relays()
        .await
        .into_iter()
        .filter(|(_, relay)| has_ended(relay.status()))
        .map(|(url, _)| url)
        .collect();
    for url in &ended {
        let _ = client.force_remove_relay(url.clone()).await;
        register_live(client, url.as_str()).await;
    }
    ended
}

impl LiveSyncCore {
    fn assemble(circle: &CircleManager) -> Self {
        let client = build_engine_client();
        let inbox = build_inbox_client(circle.nip42_signer());
        Self::over(client, inbox)
    }

    async fn start(&self, relays: &[String], inbox_relays: &[String]) {
        for relay in relays {
            register_live(&self.client, relay.as_str()).await;
        }
        for relay in inbox_relays {
            register_live(&self.inbox, relay.as_str()).await;
        }
    }

    /// The background burst's close path.
    pub async fn pause_subscriptions(&self) -> LiveSyncResult<()> {
        let lifecycle = self.lifecycle.lock().await;
        self.pause_locked(&lifecycle).await
    }

    async fn pause_locked(&self, _lifecycle: &TokioMutexGuard<'_, ()>) -> LiveSyncResult<()> {
        self.paused.store(true, Ordering::Release);
        let _ = bounded(RELAY_LIFECYCLE_OP_TIMEOUT, self.client.unsubscribe_all()).await;
        let mut drained = false;
        if !self.wedged.load(Ordering::Acquire) {
            let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
            let queued = bounded(RELAY_LIFECYCLE_OP_TIMEOUT, tx.send(RawSignal::Pause { ack: ack_tx }))
                .await
                .is_ok_and(|sent| sent.is_ok());
            drained = queued && bounded(RELAY_LIFECYCLE_OP_TIMEOUT, ack_rx).await.is_ok();
        }
        if !drained {
            self.router.write().await.clear();
            self.processor.note_delivery_gap();
        }
        self.processor.wait_publishes_drained().await;
        self.terminate_all_relays().await;
        self.repair.clear();
        Ok(())
    }

    /// Radio off, PROVEN: disconnect, let a woken connection task write its
    /// status, re-read, re-assert.
    async fn terminate_all_relays(&self) {
        let mut unterminated = 0usize;
        for _ in 0..RELAY_TERMINATE_ROUNDS {
            self.client.disconnect().await;
            // A yield, never a sleep(Duration::from_millis(50)): this runs after
            // the pause's uncapped Rule-13 wait, and convergence is decided by
            // the status read rather than by the clock.
            tokio::task::yield_now().await;
            unterminated = self.unterminated_relay_count().await;
            if unterminated == 0 {
                return;
            }
        }
        log::warn!("[live_sync] radio off: {unterminated} relay(s) still hold a task");
    }

    /// The background burst's entry point.
    async fn resume_burst(&self, inbox_every: u32) -> LiveSyncResult<()> {
        let _lifecycle = self.lifecycle.lock().await;
        self.paused.store(false, Ordering::Release);
        if self.pool_subscription_count().await > 0 {
            log::warn!("[live_sync] burst open: pre-connect unsubscribe_all timed out");
        }
        rebuild_ended(&self.client).await;
        dial_fresh(&self.client).await;
        self.client.wait_for_connection(SUBSCRIBE_CONNECT_WAIT).await;
        self.register_and_subscribe(&group_subs, &inbox_sub, now, phase, inbox_phase)
            .await?;
        Ok(())
    }

    /// Dials `url` again in `plane`'s pool on a fresh object.
    async fn redial_one(&self, plane: PlaneKind, url: &RelayUrl) {
        let client = match plane {
            PlaneKind::Group => &self.client,
            PlaneKind::Inbox => &self.inbox,
        };
        let _ = client.force_remove_relay(url).await;
        register_live(client, url.as_str()).await;
        let Ok(fresh) = client.relay(url).await else {
            return;
        };
        dial(&fresh);
    }

    /// `Sleeping` is deliberately in no bucket: `build_engine_client` never
    /// enables `sleep_when_idle` (it defaults off), so the engine pool cannot
    /// produce a `Sleeping` relay.
    fn bucket(status: RelayStatus) -> Option<Bucket> {
        match status {
            // `sleep_when_idle` so `Sleeping` cannot occur.
            RelayStatus::Sleeping => None,
            _ => Some(Bucket::Other),
        }
    }
}

#[cfg(test)]
mod tests {
    async fn a_circle_added_mid_session_is_delivered() {
        let publisher = Client::builder().build(); // test witness
        let _ = publisher.add_relay(url.as_str()).await;
        publisher.connect().await;
    }

    async fn a_burst_still_receives() {
        let publisher = Client::builder().build(); // test witness
        let _ = publisher.add_relay(url.as_str()).await;
    }

    fn dialling_through(dial: &ScriptedDial) -> Client {
        let builder = Client::builder(); // test witness
        builder.websocket_transport(dial.clone()).build()
    }

    #[test]
    fn relay_options_leave_the_filter_recheck_off() {
        assert_eq!(
            format!("{:?}", live_relay_options()),
            format!(
                "{:?}",
                RelayOptions::new()
                    .reconnect(false)
                    .verify_subscriptions(false)
            ),
        );
    }
}
RS

    cat >"${api}" <<'RS'
pub struct RelayManagerFfi {
    inner: RelayManager,
}

impl LiveSyncFfi {
    /// The FOREGROUND re-anchor. Always carries the inbox REQ.
    pub async fn resume_after_background(&self) -> Result<(), String> {
        let core = SESSION
            .read()
            .map_err(|_| "session lock poisoned".to_string())?
            .as_ref()
            .map(Arc::clone);
        match core {
            Some(core) => core
                .resume_after_background()
                .await
                .map_err(|e| e.to_string()),
            None => Err("no active live-sync session".to_string()),
        }
    }

    /// Re-dials every live socket after the default network changed.
    pub async fn reconnect_after_network_change(&self) -> Result<(), String> {
        let core = SESSION
            .read()
            .map_err(|_| "session lock poisoned".to_string())?
            .as_ref()
            .map(Arc::clone);
        match core {
            Some(core) => core
                .reconnect_after_network_change()
                .await
                .map_err(|e| e.to_string()),
            None => Err("no active live-sync session".to_string()),
        }
    }

    /// The BACKGROUND entry point. Takes the inbox fold.
    pub async fn open_background_burst(&self) -> Result<(), String> {
        let Some(core) = live_session_core()? else {
            return Err("no active live-sync session".to_string());
        };
        core.open_background_burst()
            .await
            .map_err(|e| e.to_string())
    }

    /// Waits out this burst's stored replay before the location is encrypted.
    pub async fn wait_backlog_settled(&self) -> Result<BacklogOutcomeFfi, String> {
        let Some(core) = live_session_core()? else {
            return Err("no active live-sync session".to_string());
        };
        Ok(core.wait_backlog_settled().await.into())
    }

    /// Rule 13: hold the sockets open until the commit traffic quiesces.
    pub async fn settle_before_pause(&self) -> Result<(), String> {
        let Some(core) = live_session_core()? else {
            return Err("no active live-sync session".to_string());
        };
        core.settle_before_pause().await;
        Ok(())
    }

    /// The burst's close path.
    pub async fn pause_subscriptions(&self) -> Result<(), String> {
        let Some(core) = live_session_core()? else {
            return Err("no active live-sync session".to_string());
        };
        core.pause_subscriptions().await.map_err(|e| e.to_string())
    }

    /// Presence-only: the direct read of the burst promise.
    pub async fn pool_subscription_count(&self) -> Result<u32, String> {
        let Some(core) = live_session_core()? else {
            return Err("no active live-sync session".to_string());
        };
        Ok(u32::try_from(core.pool_subscription_count().await).unwrap_or(u32::MAX))
    }

    /// Presence-only: the Rule-13 gauge.
    pub async fn in_flight_publishes(&self) -> Result<u32, String> {
        let Some(core) = live_session_core()? else {
            return Err("no active live-sync session".to_string());
        };
        Ok(u32::try_from(core.in_flight_publishes()).unwrap_or(u32::MAX))
    }

    /// Presence-only: the drive pool's connected relays.
    pub async fn drive_pool_connected_relays() -> Result<u32, String> {
        let Some(core) = live_session_core()? else {
            return Err("no active live-sync session".to_string());
        };
        core.drive_pool_connected_relays()
            .await
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
            .ok_or_else(|| "no drive pool in this live-sync session".to_string())
    }

    #[frb(sync)]
    #[must_use]
    pub fn is_running(&self) -> bool {
        SESSION
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|c| c.is_running()))
            .unwrap_or(false)
    }

    #[frb(sync)]
    #[must_use]
    pub fn is_paused(&self) -> bool {
        SESSION
            .read()
            .ok()
            .and_then(|g| g.as_ref().map(|c| c.is_paused()))
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    /// Fetches every event of `kind` from a single relay via its own throwaway
    /// client — never the publish pool.
    pub(super) async fn fetch_by_kind(relay: &str) -> Vec<nostr::Event> {
        let client = nostr_sdk::Client::builder().build(); // test witness
        client.add_relay(relay).await.expect("add relay"); // e2e helper
        client.connect().await;
        Vec::new()
    }
}
RS
  }

  # ONE list, shared with the production run — see `run_all_checks`. A check
  # unwired there is unwired here, so its fixtures go red instead of continuing
  # to certify a check that no longer runs.
  _run_all() {
    run_all_checks "${core}" "${ffi}" "${manager}" "${session}" "${api}" "${soak}"
  }

  _fixture() { # <label> <want-rc> <want-msg-substring> <mutation...>
    local label="$1" want_rc="$2" want_msg="$3"
    shift 3
    _clean_tree
    "$@"

    local out got=0
    out="$(_run_all 2>&1)" || got=$?
    checked=$(( checked + 1 ))

    if [[ "${got}" -ne "${want_rc}" ]]; then
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%d, got rc=%d)\n' "${label}" "${want_rc}" "${got}" >&2
      printf '%s\n' "${out}" >&2
      fails=1
      return
    fi
    if [[ -n "${want_msg}" && "${out}" != *"${want_msg}"* ]]; then
      printf '  \033[1;31mFAIL\033[0m %s (rc=%d, but no message matched %q)\n' "${label}" "${got}" "${want_msg}" >&2
      printf '%s\n' "${out}" >&2
      fails=1
      return
    fi
    printf '  \033[1;32mPASS\033[0m %s (rc=%d)\n' "${label}" "${got}"
  }

  _noop() { :; }
  _sed() { sed -i "$1" "$2"; }
  # The fixture's pause folded back into one function: the wrapper's two lines
  # and the variant's signature go.
  _pause_inline() {
    sed -i -e '/^        let lifecycle = self.lifecycle.lock().await;$/,/^    async fn pause_locked(/c\        let _lifecycle = self.lifecycle.lock().await;' "$1"
  }
  _append() { printf '%s\n' "$2" >>"$1"; }
  _prepend() { printf '%s\n' "$2" | cat - "$1" >"$1.new" && mv "$1.new" "$1"; }

  # 1. The shapes in the tree today pass, all four checks at once — including
  #    `terminate_all_relays`'s IN-BODY comment, which spells `sleep(` and
  #    `Duration::` in prose while the helper waits on neither. That is the
  #    anti-vacuity direction for the timer pin: if it ever reads raw source
  #    instead of the comment-stripped view, it fires on the very explanation of
  #    why the helper yields, and this fixture is what catches it.
  _fixture 'the tree shape passes' 0 '' _noop

  # 2. Anti-vacuity for check 5: the file's two deliberate comments name
  #    `sleep_when_idle` (and one now spells the call form) and must not fail.
  _fixture 'a comment naming sleep_when_idle(true) still passes' 0 '' \
    _append "${session}" '// Never `.sleep_when_idle(true)` here: the engine listens continuously.'

  # 3. The option this guard was created for, turned back on.
  _fixture 'verify_subscriptions(true) fails' 1 '(1) verify_subscriptions(true)' \
    _sed 's/verify_subscriptions(false)/verify_subscriptions(true)/' "${session}"

  _fixture 'ban_relay_on_mismatch(true), the same re-check by another name, fails' 1 '(1) verify_subscriptions(true)' \
    _append "${session}" 'fn strict() -> RelayOptions { RelayOptions::new().ban_relay_on_mismatch(true) }'

  # 4. ...and deleting the pin instead of flipping it is the same regression,
  #    one upstream default change away.
  _fixture 'deleting the verify_subscriptions pin fails' 1 '(2)' \
    _sed '/verify_subscriptions(false)/d' "${session}"

  # 5-6. The publish pool's keepalive, restored either by editing the options
  #      or by deleting the function that holds them.
  _fixture 'ping(true) inside publish_relay_options fails' 1 '(3) publish_relay_options() no longer sets .ping(false)' \
    _sed 's/\.ping(false)/.ping(true)/' "${manager}"

  _fixture 'a missing publish_relay_options fails' 1 'defines no publish_relay_options()' \
    _sed 's/^fn publish_relay_options/fn burst_relay_opts/' "${manager}"

  _fixture 'an idle sleep switched off inside publish_relay_options fails' 1 '(3) publish_relay_options() no longer sets .sleep_when_idle(SleepWhenIdle::Enabled' \
    _sed '/\.sleep_when_idle(SleepWhenIdle::Enabled {/,/})/c\        .sleep_when_idle(SleepWhenIdle::Disabled)' "${manager}"

  _fixture 'a keepalive set a second time inside publish_relay_options fails' 1 '(3) publish_relay_options() sets .ping( more than once' \
    _sed 's/^        \.reconnect(false)$/        .reconnect(false)\n        .ping(keepalive)/' "${manager}"

  # 7. The crate trap: a bare Client::add_relay registers with the SDK's defaults.
  _fixture 'a bare client.add_relay( in manager.rs fails' 1 'add_relay called without publish_relay_options()' \
    _append "${manager}" '    async fn dial(c: &Client, r: &RelayUrl) { let _ = c.add_relay(r.as_str()).await; }'

  # 8-9. The engine adopting the publish pool's options — the C3 blackout.
  _fixture 'a .ping(false) call in session.rs fails' 1 '(5) the engine pool turned its keepalive OFF' \
    _sed 's/\.verify_subscriptions(false)/.verify_subscriptions(false)\n        .ping(false)/' "${session}"

  _fixture 'a .sleep_when_idle(true) call in session.rs fails' 1 '(5) the engine pool set sleep_when_idle' \
    _sed 's/\.verify_subscriptions(false)/.verify_subscriptions(false)\n        .sleep_when_idle(true)/' "${session}"

  # 10 + 13-16. A standing REQ re-introduced on the publish pool, in each of
  #             the five spellings the pinned crates expose. Only `subscribe_to`
  #             was caught before; the other four registered exactly the same
  #             long-lived REQ and passed.
  _fixture 'subscribe_to( in manager.rs fails' 1 '(7)' \
    _append "${manager}" '    async fn sub(&self) { let _ = self.client.subscribe_to(relays, filter, None).await; }'

  _fixture 'subscribe( in manager.rs fails' 1 '(7)' \
    _append "${manager}" '    async fn sub(&self) { let _ = self.client.subscribe(filter, None).await; }'

  _fixture 'subscribe_with_id( in manager.rs fails' 1 '(7)' \
    _append "${manager}" '    async fn sub(&self) { let _ = self.client.subscribe_with_id(id, filter, None).await; }'

  _fixture 'subscribe_with_id_to( in manager.rs fails' 1 '(7)' \
    _append "${manager}" '    async fn sub(&self) { let _ = self.client.subscribe_with_id_to(relays, id, filter, None).await; }'

  _fixture 'subscribe_targeted( in manager.rs fails' 1 '(7)' \
    _append "${manager}" '    async fn sub(&self) { let _ = self.client.pool().subscribe_targeted(relays, id, filter, opts).await; }'

  # 17. The auto-closing marker used to wave a standing REQ through.
  _fixture 'a second // auto-closing REQ marker fails' 1 "expected exactly 1" \
    _append "${manager}" '    async fn sub(&self) { let _ = self.client.subscribe(filter, None).await; } // auto-closing REQ'

  # 18. The builder trap: the required call is present, and then undone — by
  #     a setter after it on the same line, on the next line of a wrapped
  #     chain, by a second `.opts(`, or by another capability set.
  _fixture 'a .ping(true) after the options on a registration fails' 1 'overrides it with `.ping(`' \
    _sed 's/\.opts(publish_relay_options())/.opts(publish_relay_options()).ping(true)/' "${manager}"

  _fixture 'a .reconnect(true) on the next line of a wrapped registration fails' 1 'overrides it with `.reconnect(`' \
    _sed 's/^        match client.add_relay(url).opts(publish_relay_options()).await {$/        match client\n            .add_relay(url)\n            .opts(publish_relay_options())\n            .reconnect(true)\n            .await\n        {/' "${manager}"

  _fixture 'a second .opts( on a registration fails' 1 'overrides it with `.opts(` a second time' \
    _sed 's/\.opts(publish_relay_options())/.opts(publish_relay_options()).opts(RelayOptions::default())/' "${manager}"

  _fixture 'a capability set on a registration fails' 1 'overrides it with `.capabilities(`' \
    _sed 's/\.opts(publish_relay_options())/.opts(publish_relay_options()).capabilities(RelayCapabilities::WRITE)/' "${manager}"

  _fixture 'a registration rustfmt wrapped across lines still passes' 0 '' \
    _sed 's/^        match client.add_relay(url).opts(publish_relay_options()).await {$/        match client\n            .add_relay(url)\n            .opts(publish_relay_options())\n            .await\n        {/' "${manager}"

  # 11. The FFI side registering a relay of its own.
  _fixture 'an unmarked add_relay in api.rs fails' 1 '(6)' \
    _append "${api}" '    async fn dial(c: &Client, r: &str) { let _ = c.add_relay(r).await; }'

  # 12. The allowlist marker used to wave a second bare call through.
  _fixture 'a second // negative control marker fails' 1 "expected exactly 1" \
    _append "${manager}" '    async fn dial(c: &Client, r: &str) { let _ = c.add_relay(r).await; } // negative control'

  # 19-21. The background burst's close path (check 8). Each of these compiles,
  #        each is silent when wrong, and each costs the user something
  #        different: a lost backlog, a dead next burst, or the standing REQ P4
  #        exists to remove.

  # 19. `forget_*` instead of `note_delivery_gap`: DROPS the un-applied
  #     hold-back, so the next burst's EOSE advances the cursor over an event
  #     this device could not apply and no plane ever re-requests it.
  _fixture 'a forget_* in the pause path fails' 1 '(8) pause_subscriptions() calls a forget_*' \
    _sed 's/self.processor.note_delivery_gap();/self.processor.forget_inbox_subscription();/' "${session}"

  # 20. `shutdown()` in the pause: EMPTIES the pool, so the next burst's
  #     subscribe fails with the opaque "no relays". Added ALONGSIDE the
  #     delegated radio-off step rather than replacing it, so this fixture still
  #     fails for its own reason: the pause reaches `terminate_all_relays()`,
  #     every helper rule holds, and only the pause's shutdown rule fires.
  _fixture 'client.shutdown() in the pause path fails' 1 '(8) pause_subscriptions() calls client.shutdown()' \
    _sed 's@        self.repair.clear();@        self.client.shutdown().await;\n        self.repair.clear();@' "${session}"

  # 21. A standing REQ opened straight from the burst entry point — the P4
  #     regression itself, and the one with no runtime symptom but battery.
  _fixture 'a standing REQ in the burst path fails' 1 '(8) resume_burst() opens a standing REQ' \
    _sed 's|self.client.wait_for_connection(SUBSCRIBE_CONNECT_WAIT).await;|self.client.subscribe_with_id_to(relays, sub_id, filter, None).await?;|' "${session}"

  _fixture 'a standing REQ in the burst path, in the SDK'"'"'s one spelling, fails' 1 '(8) resume_burst() opens a standing REQ directly (`.subscribe(`)' \
    _sed 's|self.client.wait_for_connection(SUBSCRIBE_CONNECT_WAIT).await;|self.client\n            .subscribe(targets)\n            .with_id(sub_id)\n            .await?;|' "${session}"

  _fixture 'a broadcast receiver taken in the burst path still passes' 0 '' \
    _sed 's|self.client.wait_for_connection(SUBSCRIBE_CONNECT_WAIT).await;|let mut halt = self.cancel_tx.subscribe();|' "${session}"

  # 21a. The pause's body inline in pause_subscriptions, with no lock-holding
  #      variant, is the same close path and passes.
  _fixture 'a pause body inline in pause_subscriptions passes' 0 '' \
    _pause_inline "${session}"

  # 21b. A pause_subscriptions that delegates to a pause_locked() the file does
  #      not define: every rule would read an EMPTY body and certify nothing.
  _fixture 'a pause delegating to a missing pause_locked fails' 1 \
    'or no pause_locked() for it to call' \
    _sed 's@    async fn pause_locked(@    async fn pause_now(@' "${session}"

  # 21c. A shutdown beside the delegation, in the wrapper itself.
  _fixture 'a client.shutdown() in the pause wrapper fails' 1 '(8) pause_subscriptions() calls client.shutdown()' \
    _sed 's@^        self.pause_locked(&lifecycle).await$@        self.client.shutdown().await;\n        self.pause_locked(\&lifecycle).await@' "${session}"

  # 38-44. The radio-off step, now reached through `terminate_all_relays()`.
  #        Fixture 38 is the call itself; 39-44 are what the helper must still
  #        DO, because a check that only required the call would pin a name and
  #        let a helper that closes nothing through.

  # 38. The indirection undone: a bare `client.disconnect()` back in the pause.
  #     This is the defect the helper was written for — the crate stores
  #     `Terminated` AFTER waking the connection task, so a dial whose
  #     handshake completes in that gap reads up over the pause, and nothing
  #     re-reads to see it. It compiles, it reads as correct, and its only
  #     symptom is battery.
  _fixture 'a bare client.disconnect() back in the pause fails' 1 \
    '(8) pause_subscriptions() no longer calls terminate_all_relays()' \
    _sed 's@        self.terminate_all_relays().await;@        self.client.disconnect().await;@' "${session}"

  # 39. The helper renamed out of existence: the pause's call text is untouched
  #     and every rule below it reads an EMPTY body — the vacuity direction, in
  #     which a helper this scanner cannot find certifies nothing.
  _fixture 'a missing terminate_all_relays fails' 1 \
    'defines no terminate_all_relays()' \
    _sed 's@    async fn terminate_all_relays@    async fn terminate_relays_now@' "${session}"

  # 40. The name kept and the disconnect dropped: the pause still "turns the
  #     radio off" and closes no socket. Nothing else in this file can see it.
  _fixture 'a terminate_all_relays that disconnects nothing fails' 1 \
    '(8) terminate_all_relays() no longer calls client.disconnect()' \
    _sed 's@            self.client.disconnect().await;@            self.paused.store(true, Ordering::Release);@' "${session}"

  # 41. `shutdown()` added INSIDE the helper, with the disconnect left in place
  #     — the shape a reader waves through (`disconnect(); shutdown();` looks
  #     thorough) and the one that empties the pool on the PAUSE path, where the
  #     next burst still needs those registrations.
  _fixture 'client.shutdown() inside terminate_all_relays fails' 1 \
    '(8) terminate_all_relays() calls client.shutdown()' \
    _sed 's@            tokio::task::yield_now().await;@            self.client.shutdown().await;\n            tokio::task::yield_now().await;@' "${session}"

  # 42. The VERIFY half deleted: it still disconnects, still yields, still
  #     loops — and judges convergence on nothing, so the loop cannot tell a
  #     terminated pool from one where a socket still reads up.
  _fixture 'a terminate_all_relays that never re-reads status fails' 1 \
    '(8) terminate_all_relays() never re-reads relay status' \
    _sed '/unterminated = self.unterminated_relay_count().await;/d' "${session}"

  # 43. The RE-ASSERT half deleted: one disconnect, one read, return. That is
  #     the pre-fix behaviour under the new name — and the second round is the
  #     whole repair, because it terminates again a relay the first round left
  #     reading up.
  _fixture 'a terminate_all_relays that disconnects once fails' 1 \
    '(8) terminate_all_relays() disconnects once instead of re-asserting' \
    _sed 's@        for _ in 0..RELAY_TERMINATE_ROUNDS {@        {@' "${session}"

  # 44. The yield replaced by a wait on the clock — the "give it a moment" fix.
  #     It runs after the pause's deliberately uncapped Rule-13 publish-gauge
  #     wait, and it passes on an idle host (where the race does not reproduce
  #     at all) while hiding it on a loaded one.
  _fixture 'a sleep inside terminate_all_relays fails' 1 \
    '(8) terminate_all_relays() waits on the clock (`sleep(`)' \
    _sed 's@            tokio::task::yield_now().await;@            tokio::time::sleep(RELAY_TERMINATE_SETTLE).await;@' "${session}"

  # 22-23. The bridge collapsing the two entry points onto one core method
  #        (check 9). Both compile, both keep receiving, and both are invisible
  #        at runtime — one never applies the inbox fold, the other burns a fold
  #        position on every app resume.
  _fixture 'the burst forwarding to the foreground re-anchor fails' 1 \
    '(9) api.rs: open_background_burst() does not forward' \
    _sed 's|        core.open_background_burst()|        core.resume_after_background()|' "${api}"

  _fixture 'the foreground re-anchor forwarding to the burst fails' 1 \
    '(9) api.rs: resume_after_background() forwards to the BURST' \
    _sed 's|            .resume_after_background()|            .open_background_burst()|' "${api}"

  # 23b. The network change collapsed onto the re-anchor: it compiles, the app
  #      keeps receiving once the pool's ping notices the dead sockets, and up
  #      to two ping intervals after every change go silent.
  _fixture 'the network change forwarding to the re-anchor fails' 1 \
    '(9) api.rs: reconnect_after_network_change() does not forward' \
    _sed 's|            .reconnect_after_network_change()|            .resume_after_background()|' "${api}"

  # 24. The guarded bypass — the mutation that beat check 9 while it was a
  #     substring test. The required call is still THERE and is now dead code:
  #     every burst opens from `Paused`, so `is_paused()` holds at 100% of burst
  #     opens and the inbox fold never applies again. Strictly worse than the
  #     swap fixture 22 catches, and it read as green.
  _fixture 'a guarded bypass around the burst call fails' 1 \
    '(9) api.rs: open_background_burst() can return before it reaches' \
    _sed 's@^        core.open_background_burst()@        if core.is_paused() { return core.resume_after_background().await.map_err(|e| e.to_string()); }\n        core.open_background_burst()@' "${api}"

  # 25-29. Each forwarding replaced by an answer the bridge invents. All five
  #        compile, pass clippy, pass `cargo test --lib` (nothing in
  #        rust_builder constructs a LiveSyncFfi) and pass `flutter test` (the
  #        Dart tests use a fake and never cross the bridge).

  # 25. The engine never pauses: standing REQ, socket and 55 s pinger held
  #     between publish ticks — P4's entire saving, with no observable but
  #     battery, hours later and off-device.
  _fixture 'a gutted pause_subscriptions fails' 1 \
    '(9) api.rs: pause_subscriptions() does not forward' \
    _sed 's@core.pause_subscriptions().await.map_err(|e| e.to_string())@Ok(())@' "${api}"

  # 26. `Settled` for a wait that never happened: the burst encrypts at the
  #     epoch it held before a peer's commit landed.
  _fixture 'a gutted wait_backlog_settled fails' 1 \
    '(9) api.rs: wait_backlog_settled() does not forward' \
    _sed 's@Ok(core.wait_backlog_settled().await.into())@Ok(BacklogOutcomeFfi::Settled)@' "${api}"

  # 27. No settle: the pause that follows can cut a commit between SEND and OK
  #     (Security Rule 13) and fork the roster.
  _fixture 'a gutted settle_before_pause fails' 1 \
    '(9) api.rs: settle_before_pause() does not forward' \
    _sed '/core.settle_before_pause().await;/d' "${api}"

  # 28-29. The two presence-only oracles answering a constant. This is the
  #        vacuity direction: an e2e assertion of "no standing REQ between
  #        ticks" built on a hard-coded 0 passes forever, which is worse than
  #        having no oracle at all.
  _fixture 'pool_subscription_count answering a constant fails' 1 \
    '(9) api.rs: pool_subscription_count() does not forward' \
    _sed 's@Ok(u32::try_from(core.pool_subscription_count().await).unwrap_or(u32::MAX))@Ok(0)@' "${api}"

  _fixture 'in_flight_publishes answering a constant fails' 1 \
    '(9) api.rs: in_flight_publishes() does not forward' \
    _sed 's@Ok(u32::try_from(core.in_flight_publishes()).unwrap_or(u32::MAX))@Ok(0)@' "${api}"

  _fixture 'drive_pool_connected_relays answering a constant fails' 1 \
    '(9) api.rs: drive_pool_connected_relays() does not forward' \
    _sed 's@        core.drive_pool_connected_relays()@        Some(0_usize)@' "${api}"

  # 30. Reachability ISOLATED: the required call is present and unchanged, the
  #     core-call count is still exactly one, and only the early `return Ok(())`
  #     is wrong. Nothing but rule (c) can catch this.
  _fixture 'a non-error early return before the forwarding fails' 1 \
    '(9) api.rs: settle_before_pause() can return before it reaches' \
    _sed 's@^        core.settle_before_pause().await;@        if self.circle.is_empty() { return Ok(()); }\n        core.settle_before_pause().await;@' "${api}"

  # 31. The call-count rule ISOLATED: the required call is present AND reached
  #     on one branch, with no early return anywhere — the bridge has simply
  #     started deciding when to pause. Only rule (b) sees it.
  _fixture 'a second core call in a forwarding method fails' 1 \
    '(9) api.rs: pause_subscriptions() makes 2 call(s) on the core handle' \
    _sed 's@^        core.pause_subscriptions().await.map_err(|e| e.to_string())@        if core.is_paused() { Ok(()) } else { core.pause_subscriptions().await.map_err(|e| e.to_string()) }@' "${api}"

  # 32. The forwarding renamed out of existence: the Dart side loses the close
  #     path entirely, and a scanner that only looked at the methods it found
  #     would report nothing.
  _fixture 'a missing pause_subscriptions delegation fails' 1 \
    '(9) api.rs exposes no pause_subscriptions()' \
    _sed 's@pub async fn pause_subscriptions@pub async fn close_burst@' "${api}"

  # 33-34. The two #[frb(sync)] reads made panicky. Both pass clippy: unwrap_used
  #        and expect_used are restriction lints and are not enabled, and these
  #        run on the Dart caller's thread, so the unwind crosses the FFI.
  _fixture 'is_paused reading the lock with .expect fails' 1 \
    '(10) api.rs: is_paused() contains `.expect(`' \
    _sed '/fn is_paused/,/^    }/ s@\.ok()@.expect("session lock poisoned")@' "${api}"

  _fixture 'is_running reading the lock with .unwrap fails' 1 \
    '(10) api.rs: is_running() contains `.unwrap()`' \
    _sed '/fn is_running/,/^    }/ s@\.unwrap_or(false)@.unwrap()@' "${api}"

  # 35. Panic-freedom holds vacuously for a read that no longer reads: answering
  #     from a cached copy beside SESSION answers for a session that may already
  #     be gone (Security Rule 14 gives SESSION exactly one owner).
  _fixture 'is_paused answering from a cached copy fails' 1 \
    '(10) api.rs: is_paused() no longer answers from SESSION' \
    _sed '/fn is_paused/,/^    }/ s@SESSION@self.cached_pause_state@' "${api}"

  # 36. ...and the other vacuity direction: it still takes the lock, and then
  #     ignores what is in it. `is_paused` pinned to false makes the burst
  #     coordinator re-anchor a PAUSED engine — standing REQs back in the
  #     background, with every oracle built on the flag green throughout.
  _fixture 'is_paused answering a constant fails' 1 \
    '(10) api.rs: is_paused() never asks the core for is_paused()' \
    _sed '/fn is_paused/,/^    }/ s@c.is_paused()@true@' "${api}"

  # 45-46. The construction without the policy, with some other policy, or
  #        with a policy that answers a challenge whatever the client holds: a
  #        client that acts on a relay's forgery or authenticates as nobody
  #        decided, with every test of an honest relay still green.
  _fixture 'deleting .admit_policy( fails' 1 '(11) build() no longer installs the policy' \
    _sed '/^    let mut builder = Client::builder().admit_policy(VerifiedEvents {$/,/^    });$/c\    let mut builder = Client::builder();' "${verified}"

  _fixture 'installing some other policy fails' 1 '(11) build() no longer installs the policy' \
    _sed 's/\.admit_policy(VerifiedEvents {$/.admit_policy(AdmitEverything {/' "${verified}"

  _fixture 'a policy told it answers a challenge on every client fails' 1 '(11) build() no longer installs the policy' \
    _sed 's/answers_auth: authenticator.is_some(),/answers_auth: true,/' "${verified}"

  # 47-48. Half a check. Each compiles, and each passes an honest relay.
  _fixture 'verify() replaced by verify_signature() fails' 1 '(11) the policy'"'"'s admit_event() checks half an event' \
    _sed 's/event\.verify()\.is_ok()/event.verify_signature()/' "${verified}"

  _fixture 'verify() replaced by verify_id() fails' 1 '(11) the policy'"'"'s admit_event() checks half an event' \
    _sed 's/event\.verify()\.is_ok()/event.verify_id()/' "${verified}"

  # 49-51. The policy growing state or a voice, or answering a challenge it
  #        was built to refuse.
  _fixture 'a policy with a second field fails' 1 '(11) VerifiedEvents is no longer a struct holding the one flag' \
    _sed 's/^    answers_auth: bool,$/    answers_auth: bool,\n    refused: AtomicU64,/' "${verified}"

  _fixture 'the flag written outside build fails' 1 '(11) VerifiedEvents is no longer a struct holding the one flag' \
    _sed 's/^#\[cfg(test)\]/fn arm(policy: \&mut VerifiedEvents) { policy.answers_auth = true; }\n\n#[cfg(test)]/' "${verified}"

  _fixture 'an admit_auth that admits every challenge fails' 1 '(11) the policy'"'"'s admit_auth() no longer refuses' \
    _sed 's/^        let status = if self.answers_auth {$/        let status = if self.answers_auth || true {/' "${verified}"

  _fixture 'an admit_auth left to the trait'"'"'s default fails' 1 '(11) the policy'"'"'s admit_auth() no longer refuses' \
    _sed '/^    fn admit_auth</,/^    }$/d' "${verified}"

  _fixture 'a log line in the policy fails' 1 '(11) relay/verified.rs says something about an event it refused (`log::`)' \
    _sed 's/^        let status = if event/        log::debug!("refused {}", event.id);\n        let status = if event/' "${verified}"

  _fixture 'a rejection reason fails' 1 '(11) relay/verified.rs says something about an event it refused (`reason:Some`)' \
    _sed '0,/reason: None/s//reason: Some(event.id.to_hex())/' "${verified}"

  # 52-53. The constructor's own file: gone, or holding a second construction.
  _fixture 'a missing verified.rs fails' 1 '(11) relay/verified.rs is gone' \
    rm "${verified}"

  _fixture 'a second construction beside the constructor fails' 1 '(11) relay/verified.rs must hold exactly one client construction' \
    _sed 's/^#\[cfg(test)\]/pub fn plain_client() -> Client { Client::builder().build() }\n\n#[cfg(test)]/' "${verified}"

  # 53b. ...and below the test module, where a view that stops at the first
  #      `#[cfg(test)]` never looks.
  _fixture 'a second construction below the test module fails' 1 '(11) relay/verified.rs must hold exactly one client construction' \
    _append "${verified}" 'pub fn plain_client() -> Client { Client::builder().build() }'

  # 54-59. A client built somewhere else, in each crate and each spelling.
  _fixture 'a second Client::builder() in manager.rs fails' 1 'manager.rs builds a relay client of its own' \
    _sed 's/^            client: verified_client(VerifiedOptions::default(), None),$/            client: Client::builder().build(),/' "${manager}"

  _fixture 'a construction rustfmt wrapped across lines fails' 1 'session.rs builds a relay client of its own' \
    _append "${session}" 'fn lookup_client() -> Client {
    Client::
        builder()
        .build()
}'

  _fixture 'a fully qualified Client::new in api.rs fails' 1 'api.rs builds a relay client of its own' \
    _append "${api}" 'fn signing_client(keys: Keys) -> nostr_sdk::Client { nostr_sdk::Client::new(keys) }'

  _fixture 'a RelayPool built in the soak rig fails' 1 'doubles.rs builds a relay client of its own' \
    _append "${doubles}" 'fn pool() -> RelayPool { RelayPool::new(RelayPoolOptions::default()) }'

  _fixture 'a bare Relay::new fails' 1 'manager.rs builds a relay client of its own' \
    _append "${manager}" 'fn one(url: RelayUrl) -> Relay { Relay::new(url) }'

  # One relay outside any client, with a policy field of its own.
  _fixture 'a relay built through Relay::builder fails' 1 'session.rs builds a relay client of its own' \
    _append "${session}" 'fn one(url: RelayUrl) -> Relay { Relay::builder(url).build() }'

  _fixture 'a relay built through RelayBuilder::new fails' 1 'api.rs builds a relay client of its own' \
    _append "${api}" 'fn one(url: RelayUrl) -> Relay { nostr_sdk::relay::RelayBuilder::new(url).build() }'

  _fixture 'an aliased RelayBuilder import fails' 1 'renames a relay client type' \
    _append "${session}" 'use nostr_sdk::relay::RelayBuilder as One;'

  _fixture 'the <Client>::default() form fails' 1 'session.rs builds a relay client of its own' \
    _append "${session}" 'fn fallback() -> Client { <Client>::default() }'

  # 60-61. A rename the scan could not follow.
  _fixture 'an aliased import fails' 1 '(11) '"${manager#"${REPO_ROOT}/"}"' renames a relay client type' \
    _append "${manager}" 'use nostr_sdk::Client as Sdk;'

  _fixture 'a type alias fails' 1 'renames a relay client type' \
    _append "${api}" 'type Sdk = nostr_sdk::Client;'

  # 62. The pool's database as a second read path.
  _fixture 'a .database() read fails' 1 '(11) '"${manager#"${REPO_ROOT}/"}"' reads a client'"'"'s database' \
    _append "${manager}" '    async fn cached(&self) -> Events { self.client.database().query(Filter::new()).await.unwrap_or_default() }'

  # 63-65. The witness allowlist: an unmarked witness, a marker too many, and a
  #        marker that marks nothing.
  _fixture 'an unmarked test client fails' 1 'api.rs builds a relay client of its own' \
    _sed 's@ // test witness@@' "${api}"

  _fixture 'a witness marker in a file that has no witnesses fails' 1 'manager.rs carries 1 '"'"'// test witness'"'"' marker(s), expected exactly 0' \
    _append "${manager}" '    fn publisher() -> Client { Client::builder().build() } // test witness'

  _fixture 'a marker on a line that builds nothing fails' 1 'on a line that builds no client' \
    _append "${manager}" '    const PUBLISHERS: usize = 1; // test witness'

  # 66-68. The allowlist is a location, not a count. One witness deleted and
  #        its marker spent on a product client — in the same file, where the
  #        file's count is unchanged, and in another file, where the total is —
  #        and a witness file that is gone altogether.
  _spend_a_marker_in() { # <file that receives the product client>
    sed -i '0,/        let publisher = Client::builder().build(); \/\/ test witness/{//d}' "${session}"
    if [[ "$1" == "${session}" ]]; then
      sed -i '0,/^#\[cfg(test)\]/s//fn lookup_client() -> Client { Client::builder().build() } \/\/ test witness\n\n#[cfg(test)]/' "${session}"
    else
      printf '%s\n' 'fn lookup_client() -> Client { Client::builder().build() } // test witness' >>"$1"
    fi
  }

  _fixture 'a marker moved onto a product client in the same file fails' 1 'outside a top-level #[cfg(test)] mod' \
    _spend_a_marker_in "${session}"

  _fixture 'a marker moved onto a product client in another file fails' 1 'session.rs carries 2 '"'"'// test witness'"'"' marker(s), expected exactly 3' \
    _spend_a_marker_in "${manager}"

  _fixture 'a witness file that is gone fails' 1 'rig/doubles.rs carries no '"'"'// test witness'"'"' marker' \
    rm "${doubles}"

  # 68b. A test module that exists only inside a block comment. rustfmt leaves
  #      a comment's inner lines in column 0, so read from the raw file the
  #      product method below it would sit "inside a test module".
  _spend_a_marker_behind_a_comment() {
    sed -i '0,/        let publisher = Client::builder().build(); \/\/ test witness/{//d}' "${session}"
    sed -i '0,/^#\[cfg(test)\]/s//impl Lookup {\n\/*\n#[cfg(test)]\nmod fake {\n*\/\n    fn client() -> Client { Client::builder().build() } \/\/ test witness\n}\n\n#[cfg(test)]/' "${session}"
  }

  _fixture 'a marker behind a commented-out test module fails' 1 'outside a top-level #[cfg(test)] mod' \
    _spend_a_marker_behind_a_comment

  # 68c. A `#[cfg(test)]` that belongs to an item starting with something other
  #      than a letter. It is spent on that item; the plain `mod` after it ships.
  _spend_a_marker_after_a_spent_attribute() {
    sed -i '0,/        let publisher = Client::builder().build(); \/\/ test witness/{//d}' "${session}"
    sed -i '0,/^#\[cfg(test)\]/s//#[cfg(test)]\n::std::thread_local! { static SEEN: Cell<bool> = const { Cell::new(false) }; }\nmod lookup {\n    pub fn client() -> Client { Client::builder().build() } \/\/ test witness\n}\n\n#[cfg(test)]/' "${session}"
  }

  _fixture 'a marker in a module after a spent #[cfg(test)] fails' 1 'outside a top-level #[cfg(test)] mod' \
    _spend_a_marker_after_a_spent_attribute

  # 68d. Anti-vacuity for 68c: an attribute rustfmt wrapped ends on a `)]` in
  #      column 0, between `#[cfg(test)]` and its `mod`. That line is no item,
  #      so the module under it is still the test module and its witnesses
  #      still stand inside one.
  _fixture 'a test module under a wrapped attribute still passes' 0 '' \
    _sed '0,/^#\[cfg(test)\]/s//#[cfg(test)]\n#[allow(\n    clippy::too_many_lines,\n    clippy::cognitive_complexity\n)]/' "${session}"

  # 69-71b. Ways to disarm the policy inside the construction while the
  #         `.admit_policy(VerifiedEvents { … })` call is still there to be read.
  _fixture 'a gossip store on the client fails' 1 '(11) relay/verified.rs disarms the policy (`gossip`)' \
    _sed 's/^    builder.monitor = monitor;$/    builder.monitor = monitor;\n    let builder = builder.gossip(NostrGossipMemory::unbounded());/' "${verified}"

  _fixture 'a gossip store assigned to the builder'"'"'s field fails' 1 '(11) relay/verified.rs disarms the policy (`gossip`)' \
    _sed 's/^    builder.monitor = monitor;$/    builder.monitor = monitor;\n    builder.gossip = Some(NostrGossipMemory::unbounded().into_nostr_gossip());/' "${verified}"

  _fixture 'a database given to the client fails' 1 '(11) relay/verified.rs disarms the policy (`database`)' \
    _sed 's/^    builder.monitor = monitor;$/    builder.monitor = monitor;\n    builder.database = store;/' "${verified}"

  _fixture 'a websocket transport given to the client fails' 1 '(11) relay/verified.rs disarms the policy (`websocket_transport`)' \
    _sed 's/^    builder.monitor = monitor;$/    builder.monitor = monitor;\n    builder.websocket_transport = transport;/' "${verified}"

  _fixture 'a second admit_policy after the first fails' 1 '(11) relay/verified.rs does not name admit_policy exactly once' \
    _sed 's/^    builder.monitor = monitor;$/    builder.monitor = monitor;\n    let builder = builder.admit_policy(AdmitEverything);/' "${verified}"

  _fixture 'assigning the builder'"'"'s admit_policy field fails' 1 '(11) relay/verified.rs disarms the policy (`admit_policy=`)' \
    _sed 's/^    builder.monitor = monitor;$/    builder.monitor = monitor;\n    builder.admit_policy = None;/' "${verified}"

  # The adapter the MDK runtime is handed: built over anything but the client
  # the session was opened with, built a second time, a session opened with
  # anything but the publish client, or MDK's own relay client brought back.
  _fixture 'the runtime'"'"'s transport built over some other client fails' 1 '(11) nostr/mls/open.rs must build the runtime'"'"'s transport exactly once' \
    _sed 's/runtime_transport(o.client, /runtime_transport(spare_client(), /' "${opening}"

  _fixture 'a second transport built in open.rs fails' 1 '(11) nostr/mls/open.rs must build the runtime'"'"'s transport exactly once' \
    _sed 's/^#\[cfg(test)\]/fn second(o: Opening<'"'"'_>) -> RuntimeTransport { runtime_transport(o.client, store(), o.latch) }\n\n#[cfg(test)]/' "${opening}"

  _fixture 'a transport built in another file'"'"'s product code fails' 1 'session.rs calls runtime_transport( outside a test module' \
    _append "${session}" 'fn second(client: Client) -> RuntimeTransport { runtime_transport(client, store(), latch()) }'

  _fixture 'a transport built in the soak rig fails' 1 'doubles.rs calls runtime_transport( outside a test module' \
    _append "${doubles}" 'fn second(client: Client) -> RuntimeTransport { runtime_transport(client, store(), latch()) }'

  _fixture 'a missing open.rs fails' 1 '(11) nostr/mls/open.rs is gone' \
    rm "${opening}"

  _fixture 'a session opened over some other client fails' 1 'circle/manager.rs opens a session without handing it RelayManager'"'"'s publish client' \
    _sed 's/^            relays.publish_client().clone(),$/            inbox_client.clone(),/' "${core}/circle/manager.rs"

  _fixture 'a session opened over some other client in the FFI crate fails' 1 'api.rs opens a session without handing it RelayManager'"'"'s publish client' \
    _append "${api}" 'fn reopen(dir: &Path, keys: &Keys, client: Client) -> SessionHost {
    SessionHost::open_unencrypted(dir, keys, client)
}'

  _fixture 'a tree that opens no session fails' 1 '(11) no `SessionHost::open…(` call outside a test module' \
    _sed 's/SessionHost::open($/SessionHost::start(/' "${core}/circle/manager.rs"

  _fixture 'publish_client handing out some other client fails' 1 '(11) relay/manager.rs'"'"'s publish_client() is no longer' \
    _sed 's/^        &self.client$/        \&self.spare/' "${manager}"

  _fixture 'MDK'"'"'s relay client brought back in manager.rs fails' 1 'manager.rs names MDK'"'"'s relay client or adapter' \
    _append "${manager}" 'fn sdk(client: Client) -> NostrSdkRelayClient { NostrSdkRelayClient::new(client) }'

  _fixture 'MDK'"'"'s relay client named in another file fails' 1 'session.rs names MDK'"'"'s relay client or adapter' \
    _append "${session}" 'fn sdk(client: Client) -> NostrSdkRelayClient { NostrSdkRelayClient::new(client) }'

  _fixture 'MDK'"'"'s own adapter named where the transport is built fails' 1 'open.rs names MDK'"'"'s relay client or adapter' \
    _append "${opening}" 'fn theirs(c: Arc<dyn NostrRelayClient>) -> NostrTransportAdapter { NostrTransportAdapter::new(c) }'

  _fixture 'a RelayManager built around a client it was given fails' 1 '(11) relay/manager.rs builds a value whose `client` is not `verified_client' \
    _sed 's/^impl RelayManager {/impl RelayManager {\n    pub fn over(client: Client) -> Self {\n        Self { client }\n    }\n/' "${manager}"

  # A signer on a relay client: set after the build, given to a builder, or
  # taken away again (which only something that set one would do).
  _fixture 'a signer set on the publish client fails' 1 'manager.rs gives a relay client a signer' \
    _sed 's/^impl RelayManager {/impl RelayManager {\n    pub async fn arm(\&self, keys: Keys) {\n        self.client.set_signer(keys).await;\n    }\n/' "${manager}"

  _fixture 'a signer given to a builder in another file fails' 1 'session.rs gives a relay client a signer' \
    _append "${session}" 'fn signing(builder: Builder, keys: Keys) -> Builder {
    builder
        .signer(keys)
}'

  _fixture 'a signer taken off a client in the FFI crate fails' 1 'api.rs gives a relay client a signer' \
    _append "${api}" 'async fn disarm(c: &Handle) { c.unset_signer().await }'

  _fixture 'a comment naming set_signer( and a designer( call still pass' 0 '' \
    _append "${session}" '// Never `client.set_signer(keys)` here.
fn styled(d: &Design) -> Look { d.designer().look() }'

  # The spellings a `set_signer(` / `.signer(` text match walks past.
  _fixture 'a signer set through a turbofish fails' 1 'session.rs gives a relay client a signer' \
    _append "${session}" 'async fn arm(c: &Handle, keys: Keys) { c.set_signer::<Keys>(keys).await }'

  _fixture 'a signer given through a path-qualified builder call fails' 1 'session.rs gives a relay client a signer' \
    _append "${session}" 'fn signing(builder: Builder, keys: Keys) -> Builder { Builder::signer(builder, keys) }'

  _fixture 'a signer given to a builder through a turbofish fails' 1 'session.rs gives a relay client a signer' \
    _append "${session}" 'fn signing(builder: Builder, keys: Keys) -> Builder { builder.signer::<Keys>(keys) }'

  _fixture 'a method reference to set_signer fails' 1 'api.rs gives a relay client a signer' \
    _append "${api}" 'fn arming() -> impl Fn(&Handle, Keys) -> Armed { Handle::set_signer }'

  _fixture 'a method reference to a builder'"'"'s signer fails' 1 'session.rs gives a relay client a signer' \
    _append "${session}" 'fn signing() -> impl Fn(Builder, Keys) -> Builder { Builder::signer }'

  _fixture 'a path through a module named signer still passes' 0 '' \
    _append "${session}" 'fn kind(s: &nostr::signer::SignerBackend) -> bool { s.is_local() }'

  # The builder's `signer` is a public field: no call spells this one.
  _fixture 'a signer written to a builder'"'"'s field fails' 1 'session.rs gives a relay client a signer' \
    _append "${session}" 'fn signing(mut builder: Builder, keys: Keys) -> Builder {
    builder.signer = Some(keys.into_nostr_signer());
    builder
}'

  _fixture 'a comparison of two signer fields still passes' 0 '' \
    _append "${session}" 'fn same(a: &Options, b: &Options) -> bool { a.signer == b.signer }'

  # An authenticator on a relay client: given to a builder by a call, by a
  # path, through a turbofish, by a write to its public field, or the SDK's
  # any-key one by name; and a second type that answers a challenge.
  _fixture 'an authenticator given to a builder in another file fails' 1 'session.rs gives a relay client an authenticator' \
    _append "${session}" 'fn armed(builder: Builder, signer: Arc<Nip42Signer>) -> Builder {
    builder
        .authenticator(signer)
}'

  _fixture 'an authenticator written to a builder'"'"'s field fails' 1 'manager.rs gives a relay client an authenticator' \
    _append "${manager}" 'fn armed(mut builder: Builder, a: Arc<dyn Authenticator>) -> Builder {
    builder.authenticator = Some(a);
    builder
}'

  _fixture 'an authenticator given through a path-qualified builder call fails' 1 'api.rs gives a relay client an authenticator' \
    _append "${api}" 'fn armed(builder: Builder, a: Keyed) -> Builder { Builder::authenticator(builder, a) }'

  _fixture 'an authenticator given through a turbofish fails' 1 'session.rs gives a relay client an authenticator' \
    _append "${session}" 'fn armed(builder: Builder, a: Keyed) -> Builder { builder.authenticator::<Keyed>(a) }'

  _fixture 'a method reference to a builder'"'"'s authenticator fails' 1 'session.rs gives a relay client an authenticator' \
    _append "${session}" 'fn arming() -> impl Fn(Builder, Keyed) -> Builder { Builder::authenticator }'

  _fixture 'the SDK'"'"'s any-key authenticator named in the soak rig fails' 1 'doubles.rs gives a relay client an authenticator' \
    _append "${doubles}" 'fn keyed(keys: Keys) -> Arc<dyn Authenticator> { Arc::new(SignerAuthenticator::new(keys)) }'

  _fixture 'a second type that answers a challenge fails' 1 'api.rs implements the SDK'"'"'s Authenticator' \
    _append "${api}" 'impl Authenticator for Keyed {
    fn make_auth_event(&self, relay: &RelayUrl, challenge: &str) -> Answer { self.answer(relay, challenge) }
}'

  _fixture 'a path through a module named authenticator still passes' 0 '' \
    _append "${session}" 'fn held(a: &dyn nostr_sdk::authenticator::Authenticator) -> bool { true }'

  _fixture 'a comparison of two authenticator fields still passes' 0 '' \
    _append "${session}" 'fn same(a: &Options, b: &Options) -> bool { a.authenticator == b.authenticator }'

  # The earlier client API's switch: at the build, or on a built client.
  _fixture 'a relay client built to authenticate fails' 1 'manager.rs sets a relay client'"'"'s `automatic_authentication`' \
    _append "${manager}" 'fn answering(o: Options) -> Options { o.automatic_authentication(true) }'

  _fixture 'authentication switched on a built client fails' 1 'session.rs sets a relay client'"'"'s `automatic_authentication`' \
    _append "${session}" 'fn answer(c: &Handle, on: bool) { c.automatic_authentication(on) }'

  _fixture 'a second automatic_authentication(false) still passes' 0 '' \
    _append "${session}" 'fn refuse(c: &Handle) { c.automatic_authentication(false) }'

  _fixture 'a comment naming NostrSdkRelayClient in another file still passes' 0 '' \
    _append "${session}" '// MDK'"'"'s NostrSdkRelayClient::new(client) is handed a client in manager.rs.'

  # The one authenticating constructor (owner-directed, 2026-11-16) and the
  # anonymous one beside it: each held to its own shape, over one construction.
  _fixture 'verified_client handing build an authenticator fails' 1 '(11) verified_client() is not exactly' \
    _sed 's/^    build(None, opts, monitor)$/    build(Some(spare()), opts, monitor)/' "${verified}"

  _fixture 'verified_client building a client of its own fails' 1 '(11) verified_client() is not exactly' \
    _sed 's/^    build(None, opts, monitor)$/    Client::builder().build()/' "${verified}"

  _fixture 'Keys as identity_client'"'"'s parameter fails' 1 '(11) identity_client()'"'"'s first parameter is no longer' \
    _sed 's/^    signer: Arc<Nip42Signer>,$/    signer: Keys,/' "${verified}"

  _fixture 'identity_client handing build some other authenticator fails' 1 '(11) identity_client() is not exactly' \
    _sed 's/^    build(Some(signer), opts, monitor)$/    build(Some(Arc::new(keyed())), opts, monitor)/' "${verified}"

  _fixture 'an identity_client that hands build no authenticator fails' 1 '(11) identity_client() is not exactly' \
    _sed 's/^    build(Some(signer), opts, monitor)$/    build(None, opts, monitor)/' "${verified}"

  _fixture 'a third caller of build fails' 1 '(11) relay/verified.rs calls build() from somewhere other' \
    _sed 's/^#\[cfg(test)\]/pub fn keyed_client(a: Arc<dyn Authenticator>) -> Client { build(Some(a), VerifiedOptions::default(), None) }\n\n#[cfg(test)]/' "${verified}"

  _fixture 'build installing some other authenticator fails' 1 '(11) build() no longer gives the client exactly the authenticator it is handed' \
    _sed 's/^    builder.authenticator = authenticator;$/    builder.authenticator = Some(spare());/' "${verified}"

  _fixture 'build taking a concrete any-key authenticator fails' 1 '(11) build() no longer gives the client exactly the authenticator it is handed' \
    _sed 's/^    authenticator: Option<Arc<dyn Authenticator>>,$/    authenticator: Option<Arc<Keyed>>,/' "${verified}"

  _fixture 'a second authenticator after the first fails' 1 '(11) relay/verified.rs gives a relay client an authenticator or a signer outside build()'"'"'s one assignment' \
    _sed 's/^    builder.monitor = monitor;$/    builder.monitor = monitor;\n    let builder = builder.authenticator(keyed());/' "${verified}"

  _fixture 'a Nip42Signer declared in verified.rs fails' 1 '(11) relay/verified.rs'"'"'s Nip42Signer is not relay/nip42.rs'"'"'s' \
    _append "${verified}" 'pub struct Nip42Signer(Keys);'

  _fixture 'a missing identity_client fails' 1 '(11) relay/verified.rs defines no identity_client()' \
    _sed 's/^pub fn identity_client(/pub fn other_client(/' "${verified}"

  _fixture 'a missing build fails' 1 '(11) relay/verified.rs defines no build()' \
    _sed 's/^fn build($/fn assemble(/' "${verified}"

  _fixture 'a signer set outside build in verified.rs fails' 1 '(11) relay/verified.rs gives a relay client an authenticator or a signer outside build()'"'"'s one assignment' \
    _append "${verified}" 'pub async fn arm(c: &Client, keys: Keys) { c.set_signer(keys).await }'

  # 12. Who may reach the identity's NIP-42 answer.
  _fixture 'identity_client named in the FFI crate fails' 1 'api.rs names identity_client' \
    _append "${api}" 'fn inbox(s: Arc<Nip42Signer>) -> Client { identity_client(s, VerifiedOptions::default(), None) }'

  _fixture 'identity_client named in the profile module fails' 1 'blossom.rs names identity_client' \
    _append "${blossom}" 'fn lookup(s: Arc<Nip42Signer>) -> Client { identity_client(s, VerifiedOptions::default(), None) }'

  _fixture 'with_identity_relay named in session.rs fails' 1 'session.rs names an identity connection helper' \
    _append "${session}" 'async fn read(s: Arc<Nip42Signer>, u: &RelayUrl) { with_identity_relay(s, u).await }'

  _fixture 'a helper passed by name from the FFI crate fails' 1 'api.rs names an identity connection helper' \
    _append "${api}" 'fn reader() -> impl Fn() { with_identity_relay }'

  # Nothing Haven publishes is sent on a connection that answered a challenge:
  # the resend by any of its names, tests included, and the send path reaching
  # the signer or the identity's connections.
  _fixture 'the authenticated resend passed by name from the FFI crate fails' 1 'api.rs names the authenticated resend' \
    _append "${api}" 'fn sender() -> impl Fn() { send_signed_once_authenticated }'

  _fixture 'a transport told to authenticate in the soak rig fails' 1 'doubles.rs names the authenticated resend' \
    _append "${doubles}" 'fn armed(t: Transport, s: Arc<Signer>) -> Transport { t.authenticating(s) }'

  _fixture 'the resend'"'"'s outcome named in a test module fails' 1 'manager.rs names the authenticated resend' \
    _append "${manager}" '#[cfg(test)]
mod resend_tests {
    fn taken(o: &AuthSendOutcome) -> bool { o.accepted() }
}'

  _fixture 'a comment naming the resend still passes' 0 '' \
    _append "${session}" '// No send_signed_once_authenticated and no `.authenticating(signer)` here.'

  _fixture 'the signer named in the runtime'"'"'s transport fails' 1 'runtime_transport.rs reaches the identity'"'"'s NIP-42 signer or connections from the send path' \
    _append "${transport}" 'fn arm(signer: Arc<Nip42Signer>) {}'

  _fixture 'the identity module imported where the session is opened fails' 1 'open.rs reaches the identity'"'"'s NIP-42 signer or connections from the send path' \
    _append "${opening}" 'use crate::relay::identity::IdentityRelay;'

  _fixture 'nip42_signer named in the fanout driver fails' 1 'fanout.rs reaches the identity'"'"'s NIP-42 signer or connections from the send path' \
    _append "${core}/relay/fanout.rs" 'fn arm(c: &CircleManager) { let _ = c.nip42_signer(); }'

  _fixture 'an event sent from identity.rs product code fails' 1 '(12) relay/identity.rs sends on a relay client outside its tests (.send_event' \
    _append "${identity_rs}" 'async fn push(conn: &IdentityRelay, event: &Event) { let _ = conn.client.send_event(event).await; }'

  _fixture 'a raw EVENT message sent from session.rs product code fails' 1 '(12) relay/live_sync/session.rs sends on a relay client outside its tests' \
    _append "${session}" 'async fn push(relay: &Relay, event: &Event) {
    let _ = relay
        .send_msg(ClientMessage::Event(Cow::Borrowed(event)))
        .await;
}'

  _fixture 'an AUTH event built in manager.rs product code fails' 1 'manager.rs makes a NIP-42 authentication event' \
    _append "${manager}" 'fn answer(c: &str, r: RelayUrl) -> EventBuilder { EventBuilder::auth(c, r) }'

  _fixture 'an AUTH template built in session.rs product code fails' 1 'session.rs makes a NIP-42 authentication event' \
    _append "${session}" 'fn answer(c: &str, r: RelayUrl) -> ClientAuthentication { ClientAuthentication::new(c, r) }'

  _fixture 'the number 22242 in session.rs fails' 1 'session.rs makes a NIP-42 authentication event' \
    _append "${session}" 'const AUTH: u16 = 22242;'

  _fixture 'Kind::Authentication in the soak rig fails' 1 'doubles.rs makes a NIP-42 authentication event' \
    _append "${doubles}" 'fn auth() -> Kind { Kind::Authentication }'

  _fixture 'Kind::Authentication in a test module still passes' 0 '' \
    _append "${manager}" '#[cfg(test)]
mod auth_tests {
    fn kind() -> Kind { Kind::Authentication }
}'

  _fixture 'a longer number containing 22242 still passes' 0 '' \
    _append "${session}" 'const BIG: u32 = 222420;'

  _fixture 'a second Nip42Signer::new fails' 1 'api.rs builds a Nip42Signer' \
    _append "${api}" 'fn signer(keys: &Keys) -> Nip42Signer { Nip42Signer::new(keys) }'

  _fixture 'the NIP-42 signer named in discovery fails' 1 'discovery.rs reaches the identity' \
    _append "${core}/relay/discovery.rs" 'fn lookup(signer: Arc<Nip42Signer>) {}'

  _fixture 'nip42_signer named in the profile module fails' 1 'blossom.rs reaches the identity' \
    _append "${blossom}" 'fn sign(c: &CircleManager) { let _ = c.nip42_signer(); }'

  _fixture 'a comment naming identity_client elsewhere still passes' 0 '' \
    _append "${api}" '// Never identity_client(…) or with_identity_relay(…) here.'

  _fixture 'an identity relay that reconnects fails' 1 'relay/identity.rs registers its relay with options other than' \
    _sed 's/^        \.opts(publish_relay_options())$/        .opts(publish_relay_options())\n        .reconnect(true)/' "${identity_rs}"

  _fixture 'an identity relay registered for writing too fails' 1 'relay/identity.rs registers its relay with options other than' \
    _sed 's/RelayCapabilities::READ)/RelayCapabilities::READ | RelayCapabilities::WRITE)/' "${identity_rs}"

  _fixture 'an identity relay registered with the default capabilities fails' 1 'relay/identity.rs registers its relay with options other than' \
    _sed '/^        \.capabilities(RelayCapabilities::READ)$/d' "${identity_rs}"

  _fixture 'an identity relay registered without the publish options fails' 1 'relay/identity.rs registers its relay with options other than' \
    _sed 's/^        \.opts(publish_relay_options())$/        .opts(RelayOptions::default())/' "${identity_rs}"

  _fixture 'an identity relay whose options are replaced after the capability fails' 1 'relay/identity.rs registers its relay with options other than' \
    _sed 's/^        \.capabilities(RelayCapabilities::READ)$/        .capabilities(RelayCapabilities::READ)\n        .opts(RelayOptions::default())/' "${identity_rs}"

  _fixture 'a second registration on the identity client fails' 1 'relay/identity.rs registers its relay with options other than' \
    _append "${identity_rs}" 'async fn widen(client: &Client, url: &RelayUrl) {
    let _ = client.add_relay(url).opts(publish_relay_options()).capabilities(RelayCapabilities::READ).await;
}'

  _fixture 'a write capability named in identity.rs fails' 1 'it names a capability other than RelayCapabilities::READ' \
    _append "${identity_rs}" 'const BOTH: RelayCapabilities = RelayCapabilities::WRITE;'

  # 13. The live pools never retry. Each mutation compiles and passes every
  #     test of an honest relay; the cost is a socket a paused or stopped
  #     session still holds, or a dial silently lost on a used object.
  local repair="${core}/relay/live_sync/repair.rs"

  # (a) The override flipped, dropped, or joined by another builder call; the
  #     options gone, or defined twice.
  _fixture 'live_relay_options with reconnect(true) fails' 1 '(13) live_relay_options() no longer turns the pool'"'"'s retry off' \
    _sed 's/RelayOptions::new().reconnect(false)/RelayOptions::new().reconnect(true)/' "${session}"

  _fixture 'live_relay_options with no reconnect call fails' 1 '(13) live_relay_options() no longer turns the pool'"'"'s retry off' \
    _sed 's/RelayOptions::new().reconnect(false)/RelayOptions::new()/' "${session}"

  _fixture 'live_relay_options with a further builder call fails' 1 '(13) live_relay_options() is no longer exactly RelayOptions::new().reconnect(false)' \
    _sed 's/RelayOptions::new().reconnect(false)/RelayOptions::new().reconnect(false).connection_mode(mode)/' "${session}"

  _fixture 'a missing live_relay_options fails' 1 '(13) session.rs defines no live_relay_options() outside its tests' \
    _sed 's/^fn live_relay_options() -> RelayOptions {/fn engine_relay_options() -> RelayOptions {/' "${session}"

  _fixture 'a second live_relay_options in the live-sync code fails' 1 '(13) the live-sync code defines live_relay_options() 2 times outside its tests' \
    _append "${repair}" 'pub(super) fn live_relay_options() -> RelayOptions { RelayOptions::new() }'

  # (b) The builder trap: the call is there, and then undone.
  _fixture 'a chained .reconnect(true) at the registration fails' 1 'session.rs chains a builder call after live_relay_options() (`.reconnect`)' \
    _sed 's/\.opts(live_relay_options())/.opts(live_relay_options().reconnect(true))/' "${session}"

  _fixture 'a builder call after .opts( at the registration fails' 1 '(13) register_live() no longer registers through' \
    _sed 's/\.opts(live_relay_options())\.await/.opts(live_relay_options()).reconnect(true).await/' "${session}"

  _fixture 'a chained builder call at another use site fails' 1 'session.rs chains a builder call after live_relay_options() (`.flags`)' \
    _append "${session}" 'fn read_only() -> RelayOptions { live_relay_options().flags(RelayServiceFlags::READ) }'

  # (c) A relay registered outside register_live, in each spelling, or
  #     register_live registering with other options.
  _fixture 'a client.add_relay( in live-sync product code fails' 1 'session.rs registers a relay in a live pool outside register_live() (`.add_relay`)' \
    _sed '0,/register_live(&self.client, relay.as_str()).await;/s//let _ = self.client.add_relay(relay.as_str()).await;/' "${session}"

  _fixture 'an .add_relay( with other options fails' 1 'session.rs registers a relay in a live pool outside register_live() (`.add_relay`)' \
    _sed 's/^        register_live(client, url.as_str()).await;$/        let _ = client.add_relay(url.as_str()).opts(RelayOptions::new()).await;/' "${session}"

  _fixture 'register_live registering with other options fails' 1 '(13) register_live() no longer registers through' \
    _sed 's/\.opts(live_relay_options())/.opts(RelayOptions::new())/' "${session}"

  _fixture 'register_live registering with the SDK'"'"'s defaults fails' 1 '(13) register_live() no longer registers through' \
    _sed 's/client.add_relay(url).opts(live_relay_options()).await/client.add_relay(url).await/' "${session}"

  _fixture 'a registration that also dials fails' 1 'session.rs dials a live pool outside dial() (`.and_connect`)' \
    _sed 's/\.opts(live_relay_options())\.await/.opts(live_relay_options()).and_connect().await/' "${session}"

  _fixture 'add_relays( in live-sync product code fails' 1 'session.rs registers a relay in a live pool outside register_live() (`.add_relays`)' \
    _append "${session}" 'async fn all(client: &Client, urls: Vec<String>) { let _ = client.add_relays(urls).await; }'

  _fixture 'add_read_relay( in live-sync product code fails' 1 'session.rs registers a relay in a live pool outside register_live() (`.add_read_relay`)' \
    _append "${session}" 'async fn read(client: &Client, url: &str) { let _ = client.add_read_relay(url).await; }'

  _fixture 'add_write_relay( in live-sync product code fails' 1 'session.rs registers a relay in a live pool outside register_live() (`.add_write_relay`)' \
    _append "${session}" 'async fn write(client: &Client, url: &str) { let _ = client.add_write_relay(url).await; }'

  _fixture 'add_discovery_relay( in another live-sync file fails' 1 'repair.rs registers a relay in a live pool outside register_live() (`.add_discovery_relay`)' \
    _append "${repair}" 'async fn find(client: &Client, url: &str) { let _ = client.add_discovery_relay(url).await; }'

  _fixture 'a missing register_live fails' 1 '(13) session.rs defines no register_live() outside its tests' \
    _sed 's/^async fn register_live(/async fn register_now(/' "${session}"

  # (d) A dial outside dial(): pool-wide, by url, through a timeout, or on an
  #     object the session did not rebuild.
  _fixture 'a client.connect().await in live-sync product code fails' 1 'session.rs dials a live pool outside dial() (`.connect`)' \
    _sed 's/^        dial_fresh(&self.client).await;$/        self.client.connect().await;/' "${session}"

  _fixture 'a .pool().connect( fails' 1 'session.rs dials a live pool outside dial() (`.connect`)' \
    _sed 's/^        dial_fresh(&self.client).await;$/        self.client.pool().connect().await;/' "${session}"

  _fixture 'a try_connect( fails' 1 'session.rs dials a live pool outside dial() (`.try_connect`)' \
    _sed 's/^        dial_fresh(&self.client).await;$/        self.client.try_connect(SUBSCRIBE_CONNECT_WAIT).await;/' "${session}"

  _fixture 'a connect_relay( fails' 1 'session.rs dials a live pool outside dial() (`.connect_relay`)' \
    _sed 's/^        dial(&fresh);$/        let _ = client.connect_relay(url).await;/' "${session}"

  _fixture 'a try_connect_relay( fails' 1 'session.rs dials a live pool outside dial() (`.try_connect_relay`)' \
    _sed 's/^        dial(&fresh);$/        let _ = client.try_connect_relay(url, SUBSCRIBE_CONNECT_WAIT).await;/' "${session}"

  _fixture 'a connect_with_timeout( fails' 1 'session.rs dials a live pool outside dial() (`.connect_with_timeout`)' \
    _sed 's/^        dial_fresh(&self.client).await;$/        self.client.connect_with_timeout(SUBSCRIBE_CONNECT_WAIT).await;/' "${session}"

  _fixture 'a second .connect( outside fn dial( fails' 1 'repair.rs dials a live pool outside dial() (`.connect`)' \
    _append "${repair}" 'fn again(relay: &Relay) { relay.connect(); }'

  _fixture 'Relay::connect passed by name fails' 1 'session.rs dials a live pool outside dial() (`::connect`)' \
    _append "${session}" 'fn dialler() -> fn(&Relay) { Relay::connect }'

  _fixture 'a missing dial fails' 1 '(13) session.rs defines no dial() outside its tests' \
    _sed 's/^fn dial(relay: &nostr_sdk::Relay) {$/fn dial_now(relay: \&nostr_sdk::Relay) {/' "${session}"

  _fixture 'a dial that connects a whole client fails' 1 '(13) dial() no longer dials the one relay object it is handed' \
    _sed 's/^fn dial(relay: &nostr_sdk::Relay) {$/fn dial(relay: \&Client) {/' "${session}"

  # Anti-vacuity: a test builds witnesses its own way, and prose or a string
  # that spells a call is not one.
  _fixture 'every spelling inside a test module still passes' 0 '' \
    _append "${session}" '#[cfg(test)]
mod live_witnesses {
    fn live_relay_options() -> RelayOptions { RelayOptions::default() }

    async fn witness(client: &Client, url: &str, relay: &Relay) {
        let _ = client.add_relay(url).await;
        let _ = client.add_relay(url).opts(RelayOptions::new()).and_connect().await;
        let _ = client.add_relays([url]).await;
        let _ = client.add_read_relay(url).await;
        let _ = client.add_write_relay(url).await;
        let _ = client.add_discovery_relay(url).await;
        let _ = client.add_relay(url).opts(super::live_relay_options().reconnect(true)).await;
        client.connect().await;
        client.pool().connect().await;
        client.try_connect(WAIT).await;
        let _ = client.connect_relay(url).await;
        let _ = client.try_connect_relay(url, WAIT).await;
        client.connect_with_timeout(WAIT).await;
        relay.connect();
    }
}'

  _fixture 'a comment naming client.connect() and add_relay still passes' 0 '' \
    _append "${session}" '// Never `client.connect()` or `client.add_relay(url)` here: register_live, then dial.'

  # 72-73. Anti-vacuity: what must NOT fail. The clean tree already carries the
  #        Blossom `reqwest::Client::builder()`, an in-process `LocalRelay`,
  #        a bare client inside verified.rs's own tests, and a comment naming
  #        `Client::builder()`; these add the same shapes where they are scanned.
  _fixture 'reqwest::Client and LocalRelay::new elsewhere still pass' 0 '' \
    _append "${manager}" 'fn http() -> reqwest::Client { reqwest::Client::new() }
async fn relay() -> LocalRelay { LocalRelay::builder().build() }
fn scripted() -> LocalRelayBuilder { LocalRelayBuilder::default() }'

  _fixture 'a comment naming Client::builder() and .database() still passes' 0 '' \
    _append "${session}" '// Never `Client::builder().build()` here, and never `client.database()`.'

  # MDK's adapter crate also exports an SDK client builder, which spells no SDK
  # type: each name alone, in a file that names nothing else the scan looks for.
  _fixture 'MDK'"'"'s network_proxy module named fails' 1 'url_norm.rs names MDK'"'"'s relay client or adapter' \
    _append "${core}/relay/url_norm.rs" 'pub(crate) fn rogue() -> impl Sized { transport_nostr_adapter::network_proxy::fresh(Ok(None)).build() }'

  _fixture 'MDK'"'"'s nostr_builder called fails' 1 'url_norm.rs names MDK'"'"'s relay client or adapter' \
    _append "${core}/relay/url_norm.rs" 'pub(crate) fn rogue() -> impl Sized { proxy::nostr_builder(Ok(None)).build() }'

  _fixture 'MDK'"'"'s FiniteRequests installed on a builder fails' 1 'url_norm.rs names MDK'"'"'s relay client or adapter' \
    _append "${core}/relay/url_norm.rs" 'pub(crate) fn rogue(b: B) -> impl Sized { let (b, _f) = transport_nostr_adapter::FiniteRequests::install(b); b.build() }'

  # Every registration method the SDK's client has, not only the builder.
  _fixture 'add_gossip_relay( in place of register_live fails' 1 'session.rs registers a relay in a live pool outside register_live() (`.add_gossip_relay`)' \
    _sed 's/^        register_live(client, url.as_str()).await;$/        let _ = client.add_gossip_relay(url.as_str()).await;/' "${session}"

  _fixture 'add_read_relay( in place of the publish registration fails' 1 'manager.rs registers a relay through an SDK shortcut (add_read_relay)' \
    _sed 's/client.add_relay(url).opts(publish_relay_options()).await/client.add_read_relay(url).await/' "${manager}"

  _fixture 'add_write_relay( in the FFI crate fails' 1 'api.rs registers a relay through an SDK shortcut (add_write_relay)' \
    _append "${api}" 'async fn dial(c: &Client, u: &str) { let _ = c.add_write_relay(u).await; }'

  _fixture 'add_discovery_relay( by path in the soak rig fails' 1 'doubles.rs registers a relay through an SDK shortcut (add_discovery_relay)' \
    _append "${doubles}" 'async fn find(c: &Client, u: &str) { let _ = Client::add_discovery_relay(c, u).await; }'

  _fixture 'add_gossip_relay( on the identity connection fails' 1 'identity.rs registers a relay through an SDK shortcut (add_gossip_relay)' \
    _sed 's/^    client.shutdown().await;$/    let _ = client.add_gossip_relay(url.as_str()).await;\n    client.shutdown().await;/' "${identity_rs}"

  _fixture 'a publish registration written by path fails' 1 '(4) manager.rs registers a relay by a path call' \
    _append "${manager}" 'async fn dial(c: &Client, r: &RelayUrl) { let _ = Client::add_relay(c, r.as_str()).await; }'

  _fixture 'a second identity registration written by path fails' 1 '(12) relay/identity.rs registers its relay with options other than the publish pool'"'"'s, read-only' \
    _sed 's/^    client.shutdown().await;$/    let _ = Client::add_relay(\&client, url.as_str()).await;\n    client.shutdown().await;/' "${identity_rs}"

  # The policy still spells `event.verify()`, and admits what it should refuse.
  _fixture 'a verify() or-ed with something else fails' 1 '(11) the policy no longer opens exactly as' \
    _sed 's/let status = if event.verify().is_ok() {/let status = if event.verify().is_ok() || !cfg!(feature = "strict") {/' "${verified}"

  _fixture 'a verify() whose result is dropped fails' 1 '(11) the policy no longer opens exactly as' \
    _sed '/^        let status = if event.verify().is_ok() {$/,/^        };$/c\        let _checked = event.verify();\n        let status = AdmitStatus::Success;' "${verified}"

  _fixture 'a verify() asked of some kinds only fails' 1 '(11) the policy no longer opens exactly as' \
    _sed 's/let status = if event.verify().is_ok() {/let status = if event.kind.is_ephemeral() || event.verify().is_ok() {/' "${verified}"

  _fixture 'the check left in a method the trait does not call fails' 1 '(11) the policy'"'"'s admit_event() no longer calls event.verify()' \
    _sed "s/^    fn admit_event<'a>(/    fn admit_event_checked<'a>(/" "${verified}"

  _fixture 'admit_event moved out of the trait'"'"'s impl fails' 1 '(11) the policy no longer opens exactly as' \
    _sed "s/^impl AdmitPolicy for VerifiedEvents {$/impl VerifiedEvents {/; s/^    fn admit_auth<'a>(/}\n\nimpl AdmitPolicy for VerifiedEvents {\n    fn admit_auth<'a>(/" "${verified}"

  # The live session's two pools.
  _fixture 'the engine pool built by identity_client fails' 1 '(12) relay/live_sync/session.rs: build_engine_client() is no longer exactly' \
    _sed 's/^fn build_engine_client() -> Client {$/fn build_engine_client(signer: Arc<Nip42Signer>) -> Client {/; s/^    verified_client(live_pool_options(), Some(Monitor::new(64)))$/    identity_client(signer, live_pool_options(), Some(Monitor::new(64)))/' "${session}"

  _fixture 'the engine pool built by the inbox socket'"'"'s builder fails' 1 '(12) relay/live_sync/session.rs: the inbox socket'"'"'s client is no longer the one identity client there' \
    _sed 's/let client = build_engine_client();/let client = build_inbox_client(circle.nip42_signer());/' "${session}"

  _fixture 'a second identity client in session.rs fails' 1 '(12) relay/live_sync/session.rs: the inbox socket'"'"'s client is no longer the one identity client there' \
    _append "${session}" 'fn spare(signer: Arc<Nip42Signer>) -> Client { identity_client(signer, live_pool_options(), None) }'

  # Read-only is decided at registration: no capability handle afterwards.
  _fixture 'WRITE added to an identity connection through its handle fails' 1 'manager.rs takes a relay'"'"'s capability handle outside a test (.capabilities())' \
    _sed 's/^        with_identity_relay(Arc::clone(signer), url).await$/        conn.relay.capabilities().add(RelayCapabilities::WRITE);\n        with_identity_relay(Arc::clone(signer), url).await/' "${manager}"

  _fixture 'the identity relay'"'"'s capabilities stored anew fails' 1 'identity.rs takes a relay'"'"'s capability handle outside a test (.capabilities())' \
    _sed 's/^    client.shutdown().await;$/    relay.capabilities().store(Default::default());\n    client.shutdown().await;/' "${identity_rs}"

  _fixture 'a capability handle taken by path and kept fails' 1 'session.rs takes a relay'"'"'s capability handle outside a test (::capabilities()' \
    _append "${session}" 'fn widen(relay: &Relay, more: Caps) { let held = Relay::capabilities(relay); held.add(more); }'

  _read_capabilities_where_allowed() {
    _append "${manager}" '#[cfg(test)]
mod capability_tests {
    fn reads(held: &Relay) -> bool { held.capabilities().has_write() }
}'
    _append "${soak}/scenarios/s12_key_package_rotation.rs" 'fn template(t: &KeyPackage) -> Capabilities { t.leaf_node().capabilities().clone() }'
  }
  _fixture 'a test reading the handle and an MLS leaf'"'"'s capability list still pass' 0 '' _read_capabilities_where_allowed

  # A body pin reads one definition: a second of the same name, or one whose
  # name merely starts the same, must not be the one that is read.
  _fixture 'a second dial() in product code fails' 1 '(13) session.rs defines fn dial 2 times outside its tests' \
    _sed 's|^/// Every dial of the live pools goes through here.$|mod spare {\n    fn dial(relay: \&nostr_sdk::Relay) {\n        relay.connect();\n    }\n}\n\n/// Every dial of the live pools goes through here.|' "${session}"

  _fixture 'a second verified_client() in product code fails' 1 '(11) verified.rs defines fn verified_client 2 times outside its tests' \
    _sed 's/^pub fn verified_client(/mod spare {\n    pub fn verified_client(opts: VerifiedOptions) -> Client {\n        super::build(None, opts, None)\n    }\n}\n\npub fn verified_client(/' "${verified}"

  _a_sound_engine_builder_before_an_identity_one() {
    sed -i 's/^fn build_engine_client() -> Client {$/fn build_engine_client(signer: Arc<Nip42Signer>) -> Client {/; s/^    verified_client(live_pool_options(), Some(Monitor::new(64)))$/    identity_client(signer, live_pool_options(), Some(Monitor::new(64)))/' "${session}"
    _prepend "${session}" 'mod spare {
    fn build_engine_client() -> Client {
        verified_client(live_pool_options(), Some(Monitor::new(64)))
    }
}'
  }
  _fixture 'a sound build_engine_client() ahead of the one that is called fails' 1 '(12) session.rs defines fn build_engine_client 2 times outside its tests' \
    _a_sound_engine_builder_before_an_identity_one

  # The bridge's forwarding, read from the method itself: `${early}` forwards,
  # the real one below it no longer does.
  local early='    pub async fn NAME(&self) -> Result<(), String> {
        let Some(core) = live_session_core()? else {
            return Err("no active live-sync session".to_string());
        };
        core.pause_subscriptions().await.map_err(|e| e.to_string())
    }'
  _a_forwarding_pause_before_one_that_does_not() { # <name of the earlier one>
    sed -i 's/^        core\.pause_subscriptions()\.await\.map_err(|e| e\.to_string())$/        Ok(())/' "${api}"
    _prepend "${api}" "#[cfg(test)]
mod early {
${early//NAME/$1}
}"
  }
  _fixture 'a forwarding pause_subscriptions() in a test module ahead of the real one fails' 1 '(9) api.rs defines fn pause_subscriptions 2 times' \
    _a_forwarding_pause_before_one_that_does_not 'pause_subscriptions'

  _fixture 'a forwarding pause_subscriptions_for_test() ahead of the real one is not read for it' 1 '(9) api.rs: pause_subscriptions() does not forward to the core'"'"'s pause_subscriptions()' \
    _a_forwarding_pause_before_one_that_does_not 'pause_subscriptions_for_test'

  # 37. STRUCTURAL, not a tree mutation — the hole every fixture above shared.
  #     Production and this self-test used to enumerate the checks separately,
  #     so deleting a check from the production block left all 23 fixtures
  #     green: they proved the checks WORK, never that they RUN. `run_all_checks`
  #     is now the one list both drive, which closes the deletion case; this
  #     closes the other one, a check written and wired NOWHERE.
  checked=$(( checked + 1 ))
  _unwired="$(
    wired="$(declare -f run_all_checks)"
    while read -r fn; do
      [[ "${wired}" == *"${fn} "* ]] || printf '%s ' "${fn}"
    done < <(declare -F | awk '{print $3}' | grep '^check_')
  )"
  if [[ -z "${_unwired}" ]]; then
    printf '  \033[1;32mPASS\033[0m every check_* function is wired into run_all_checks (rc=0)\n'
  else
    printf '  \033[1;31mFAIL\033[0m check function(s) defined but never invoked by run_all_checks: %s\n' \
      "${_unwired}" >&2
    printf '     A check that is not in that list runs nowhere — in the production tree OR in\n' >&2
    printf '     these fixtures — while still looking like coverage.\n' >&2
    fails=1
  fi

  if (( checked != SELF_TEST_FIXTURES )); then
    echo "SELF-TEST FAIL: ran ${checked} fixture(s), expected ${SELF_TEST_FIXTURES}" >&2
    fails=1
  fi
  if (( fails != 0 )); then
    echo "check_engine_client_options.sh --self-test: FAILED" >&2
    return 1
  fi
  echo "check_engine_client_options.sh --self-test: ${checked} fixtures passed"
  return 0
}

if [[ "${1:-}" == "--self-test" ]]; then
  self_test
  exit $?
fi

if [[ "${FAILED}" -ne 0 ]]; then
  echo "check_engine_client_options.sh: FAILED" >&2
  exit 1
fi
log "OK: the publish pool sends no keepalive and holds no REQ; the engine pool keeps both the ping its standing REQ needs and the pool-side filter check off; the burst close path drains before it disconnects; the bridge forwards every burst-lifecycle call to the core instead of answering for it; every relay client is built by the one constructor that verifies each relay event; and the live pools register every relay without the pool's retry and dial one fresh object at a time."
