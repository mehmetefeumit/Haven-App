#!/usr/bin/env bash
# CI guard: nothing subscribes on the publish client, and nothing starts a
# subscription plane through the transport adapter the MDK runtime is handed.
#
# The MDK runtime (`marmot-session`) holds no relay client: every network call
# it makes goes through the `TransportAdapter` it is opened with. Haven hands
# it its OWN implementation, `HavenAdapter` in `relay/runtime_transport.rs`,
# built over Haven's PUBLISH client (`runtime_transport(client, ..)`, called
# from `nostr/mls/open.rs` with `RelayManager::publish_client()`). That
# client's relays are registered `READ | WRITE`, because the same client runs
# Haven's targeted one-shot fetches — so a `subscribe` on the client itself
# would send its filter — an account's inbox, a circle's routing id — to
# relays Haven publishes to, fanout targets included, and keep the burst
# sockets from ever sleeping.
#
# MDK ships an adapter and a relay client of its own
# (`transport_nostr_adapter::NostrTransportAdapter`, `NostrRelayClient`,
# `NostrSdkRelayClient`) whose `activate_account` subscribes an account's
# inbox and every group on whichever client it was built over, with a
# notification forwarder and a NIP-77 reconciler behind it. Haven uses none
# of them: its adapter's `activate_account`, `sync_account_groups` and
# `deactivate_account` do nothing, its `receive` delivers nothing and its
# `read_back` asks no relay. Haven's own receive planes run on the engine
# client and are held by check_engine_client_options.sh.
#
# Pure-grep gate over comment-stripped Rust under haven-core/src,
# haven/rust_builder/src and tooling/soak/src. Checks:
#   1. The adapter.
#      (a) No file names MDK's own adapter or relay client:
#          `NostrTransportAdapter`, `NostrRelayClient`, `NostrSdkRelayClient`.
#      (b) The `TransportAdapter` trait is named only in
#          `relay/runtime_transport.rs`, which implements it exactly once,
#          for `HavenAdapter`.
#      (c) In that implementation `activate_account`, `sync_account_groups`
#          and `deactivate_account` are `Ok(())` and nothing else, `receive`
#          is `Ok(None)`, `read_back` answers `NoAnswer` for every endpoint
#          and `warm_event_limits` — the trait's lookup of each endpoint's
#          size limits — is empty: no body in which a REQ or a request to a
#          relay could be issued. Each of those names is defined once in the
#          file, so the body read is the one the trait dispatches to, and the
#          implementation stands under
#          `#[deny(clippy::missing_trait_methods)]`: a provided method an MDK
#          bump adds is MDK's default, read by nothing here, until it is
#          spelled.
#      (d) No file CALLS an activation entry — the adapter's three, or the
#          runtime's `activate_transport` / `sync_transport_groups`, which
#          are the only callers of the first two.
#   2. No file CALLS the subscription plane of MDK's relay client
#      (`reconcile_subscription`, `spawn_notification_forwarder`,
#      `plan_subscription`, `take_subscription_registrations`,
#      `unsubscribe_account`).
#   3. In every file that has the publish client in reach —
#      `relay/manager.rs`, `relay/runtime_transport.rs`, and any file that
#      names `publish_client`, `OneRelay`, `HavenAdapter`, `RuntimeTransport`
#      or calls `runtime_transport(` — no `subscribe`/`unsubscribe` call of
#      any spelling is made, except one declared `// auto-closing REQ` (the
#      marker check_engine_client_options.sh check 7 pins to the per-relay
#      page in `relay/manager.rs`).
#   4. `relay/manager.rs`, the one file that holds the publish client, makes
#      no pool-wide `subscribe(` / `subscribe_with_id(` — marked or not. The
#      only receiver either may have there is a single relay's handle,
#      `relay`.
#   5. The one NIP-77 session shape. MDK's reconciler stays banned (check 2):
#      it advertises the device's inventory and fetches from every relay.
#      Haven's own session runs on this pool inside a wake, and:
#      (a) `.sync(` — or `::sync(`, the same call by path — appears exactly
#          once, in `relay/manager.rs`, in `fn neg_remote_ids`, itself
#          defined once;
#      (b) that call is `handle.sync(filter).items(std::iter::empty())
#          .opts(options).with_outcomes()` on the handle of one relay
#          (`self.client.relay(&url)`) — the local set is given, and empty,
#          so the session advertises nothing the device holds; without
#          `.items(` the pool's database is read for one
#          (`nostr-sdk` 0.45.6 `relay/api/sync.rs`) — and the body sets
#          `.dry_run()` and `.direction(SyncDirection::Down)`, each once, so
#          it sends no REQ and no EVENT;
#      (c) no `.sync_with(`, `.sync_with_items(`, `sync_targeted(` and no
#          `negentropy_items(` anywhere: each reads a local set from the
#          pool's database, or addresses every relay;
#      (d) no `SyncDirection::Up` / `SyncDirection::Both`;
#      (e) `neg_remote_ids(` is called only from `relay/negentropy.rs` and,
#          under `test-utils` alone, from `RelayManager::neg_probe_ids` in
#          `relay/manager.rs` (the vetting probe's wrapper; it cannot ship).
#
# What this scan covers, and no more. It bans the `subscribe` / `unsubscribe`
# spellings above and the named entry points of MDK's subscription plane. It
# does NOT scan the other pool-wide calls a client offers — `fetch_events(`,
# `stream_events(` and `send_event(` without a target list each address
# every relay the pool holds (`sync(` is check 5's) — and it cannot see a call it cannot
# spell: a `subscribe` reached through an alias, a generic or `impl Trait`, a
# method reference, a macro, a publish client handed on under a name check 3
# does not list, or anything under `tests/`. `manager.rs` and
# `runtime_transport.rs` use only the targeted forms (one relay's handle, a
# target list); that is held by review and by the tests that count what each
# relay is sent, not by this guard.
#
# Usage:
#   bash scripts/ci/check_publish_client_no_subscription.sh
#   bash scripts/ci/check_publish_client_no_subscription.sh --self-test
#
# Exit codes:
#   0  all checks pass (or the self-test passed)
#   1  a subscription path is reachable (or the self-test failed)
#   2  expected files missing — the scan would be reading nothing
#      (misconfiguration)

set -euo pipefail

REPO_ROOT="${REPO_ROOT_OVERRIDE:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
readonly -a SOURCE_ROOTS=(haven-core/src haven/rust_builder/src tooling/soak/src)
readonly MANAGER='haven-core/src/relay/manager.rs'
readonly ADAPTER='haven-core/src/relay/runtime_transport.rs'
readonly MARKER='// auto-closing REQ'

# How many fixtures the self-test runs. Pinned, because a fixture that stops
# running is the one way a deleted check reports success.
readonly SELF_TEST_FIXTURES=50
readonly NEG_DRIVER='haven-core/src/relay/negentropy.rs'

readonly MDK_CLIENT='(^|[^A-Za-z0-9_])(NostrTransportAdapter|NostrRelayClient|NostrSdkRelayClient)([^A-Za-z0-9_]|$)'
readonly ADAPTER_TRAIT='(^|[^A-Za-z0-9_])TransportAdapter([^A-Za-z0-9_]|$)'
readonly ACTIVATION_CALL='(\.|::)[[:space:]]*(activate_account|sync_account_groups|deactivate_account|activate_transport|sync_transport_groups)[[:space:]]*\('
readonly PLANE_CALL='(\.|::)[[:space:]]*(reconcile_subscription|spawn_notification_forwarder|plan_subscription|take_subscription_registrations|unsubscribe_account)[[:space:]]*\('
readonly REACH='(^|[^A-Za-z0-9_])(publish_client|OneRelay|HavenAdapter|RuntimeTransport)([^A-Za-z0-9_]|$)|(^|[^A-Za-z0-9_])runtime_transport[[:space:]]*\('
readonly SUBSCRIBE_CALL='(\.|::)[[:space:]]*(un)?subscribe[a-z_]*[[:space:]]*\('
readonly POOL_WIDE='[A-Za-z0-9_)]*\.(subscribe|subscribe_with_id)\('

FAILED=0

log() {
  printf '\033[1;34m[check_publish_client_no_subscription]\033[0m %s\n' "$*"
}

fail() {
  printf '\033[1;31m[check_publish_client_no_subscription] FAIL:\033[0m %s\n' "$*" >&2
  FAILED=1
}

# Comment-stripped view of a Rust file, line numbering preserved. `//` starts a
# comment unless a `:` precedes it, or every `"wss://relay"` literal would
# truncate its own line.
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

# Whether the call at <line> is declared auto-closing: the marker sits on the
# call's own line or in the contiguous `//` comment block directly above it.
marked_auto_closing() { # <file> <line>
  local file="$1" n="$2" raw
  raw="$(sed -n "${n}p" "${file}")"
  [[ "${raw}" == *"${MARKER}"* ]] && return 0
  while (( n > 1 )); do
    n=$(( n - 1 ))
    raw="$(sed -n "${n}p" "${file}")"
    [[ "${raw}" =~ ^[[:space:]]*// ]] || return 1
    [[ "${raw}" == *"${MARKER}"* ]] && return 0
  done
  return 1
}

# The body of `fn <name>` in a comment-stripped view, whitespace removed:
# from its `fn` line to the brace that closes it. awk reads to the end (no
# early `exit`), so `code_view` is never cut off by SIGPIPE under pipefail.
fn_body_tight() { # <file> <name>
  code_view "$1" | awk -v name="$2" '
    !inside && !done && $0 ~ ("fn " name "[(<]") { inside = 1 }
    inside {
      print
      n = split($0, chars, "")
      for (i = 1; i <= n; i++) {
        if (chars[i] == "{") { depth++; opened = 1 }
        else if (chars[i] == "}") { depth-- }
      }
      if (opened && depth == 0) { inside = 0; done = 1 }
    }' | tr -d '[:space:]'
}

# A body pin reads the first `fn <name>` in the file, so a second definition of
# a pinned name is a body this guard has not read.
defined_once() { # <rel> <name>...
  local rel="$1" view name n
  shift
  view="$(code_view "${REPO_ROOT}/${rel}")"
  for name in "$@"; do
    n="$({ grep -cE "fn ${name}[(<]" <<<"${view}" || true; })"
    if (( n > 1 )); then
      fail "${rel} defines fn ${name} ${n} times, expected once. The pin on its body reads the first definition in the file, so the other is a body this guard has not read — and may be the one that is called."
    fi
  done
}

# Check 1(b)-(c): Haven's one implementation of the trait, and the bodies
# through which a subscription or a read could start.
check_adapter_impl() {
  local tight n name body
  tight="$(code_view "${REPO_ROOT}/${ADAPTER}" | tr -d '[:space:]')"
  n="$({ grep -o 'implTransportAdapterfor' <<<"${tight}" || true; } | wc -l | tr -d ' ')"
  if (( n != 1 )) || [[ "${tight}" != *'implTransportAdapterforHavenAdapter{'* ]]; then
    fail "${ADAPTER} must implement TransportAdapter exactly once, for HavenAdapter (found ${n} implementation(s)). It is the adapter the MDK runtime is handed; a second one is a second network path this guard has not read."
    return
  fi
  if [[ "${tight}" != *'#[deny(clippy::missing_trait_methods)]#[async_trait]implTransportAdapterforHavenAdapter{'* ]]; then
    fail "${ADAPTER}: the implementation no longer stands under #[deny(clippy::missing_trait_methods)]. A provided method of the trait that HavenAdapter does not spell is MDK's default — a network path of the runtime this guard has not read; under the lint an MDK bump that adds one fails the build until it is decided here."
  fi
  defined_once "${ADAPTER}" activate_account sync_account_groups deactivate_account receive warm_event_limits read_back
  for name in activate_account sync_account_groups deactivate_account; do
    body="$(fn_body_tight "${REPO_ROOT}/${ADAPTER}" "${name}")"
    if [[ "${body}" != "asyncfn${name}("*')->Result<(),TransportAdapterError>{Ok(())}' ]]; then
      fail "${ADAPTER}: HavenAdapter::${name} is not exactly Ok(()). Activation is where an adapter subscribes an account's inbox and its groups; Haven's receive planes are its own, on the engine client, and the adapter holds the publish client."
    fi
  done
  body="$(fn_body_tight "${REPO_ROOT}/${ADAPTER}" receive)"
  if [[ "${body}" != 'asyncfnreceive(&self)->Result<Option<TransportDelivery>,TransportAdapterError>{Ok(None)}' ]]; then
    fail "${ADAPTER}: HavenAdapter::receive is not exactly Ok(None). Every event the session takes in is handed to it by a receive plane that verified it; the adapter delivers none."
  fi
  body="$(fn_body_tight "${REPO_ROOT}/${ADAPTER}" warm_event_limits)"
  if [[ "${body}" != 'asyncfnwarm_event_limits(&self,_endpoints:&[TransportEndpoint]){}' ]]; then
    fail "${ADAPTER}: HavenAdapter::warm_event_limits is not spelled out with an empty body. The trait makes it the adapter's lookup of each endpoint's size limits, awaited before a command — a request to every relay named, from the adapter that holds the publish client. Haven reads no relay's limits."
  fi
  body="$(fn_body_tight "${REPO_ROOT}/${ADAPTER}" read_back)"
  if [[ "${body}" != "asyncfnread_back("*')->Vec<TransportReadBack>{vec![TransportReadBack::NoAnswer;endpoints.len()]}' ]]; then
    fail "${ADAPTER}: HavenAdapter::read_back is not exactly NoAnswer for every endpoint. A read-back is a REQ on the publish client."
  fi
}

run_check() {
  local root file rel view hits n
  for root in "${SOURCE_ROOTS[@]}"; do
    [[ -d "${REPO_ROOT}/${root}" ]] || { echo "ERROR: ${REPO_ROOT}/${root} not found" >&2; exit 2; }
  done
  [[ -f "${REPO_ROOT}/${MANAGER}" ]] || { echo "ERROR: ${REPO_ROOT}/${MANAGER} not found" >&2; exit 2; }
  [[ -f "${REPO_ROOT}/${ADAPTER}" ]] || { echo "ERROR: ${REPO_ROOT}/${ADAPTER} not found — the adapter the MDK runtime is handed cannot be read. If it moved, re-point this guard at it." >&2; exit 2; }

  log "Checking that nothing subscribes on the publish client or starts a subscription plane through the adapter ..."
  while IFS= read -r file; do
    rel="${file#"${REPO_ROOT}/"}"
    view="$(code_view "${file}")"

    # Check 1(a): MDK's own adapter and relay client.
    hits="$(grep -nE "${MDK_CLIENT}" <<<"${view}" | cut -d: -f1 | tr '\n' ' ' || true)"
    if [[ -n "${hits}" ]]; then
      fail "${rel} names MDK's own adapter or relay client (NostrTransportAdapter / NostrRelayClient / NostrSdkRelayClient; line(s) ${hits}). Activating an account on it subscribes its inbox and every group on whichever client it was built over. The runtime is handed Haven's adapter (${ADAPTER}) and nothing else."
    fi

    # Check 1(b): the trait, outside the one file that implements it.
    if [[ "${rel}" != "${ADAPTER}" ]]; then
      hits="$(grep -nE "${ADAPTER_TRAIT}" <<<"${view}" | cut -d: -f1 | tr '\n' ' ' || true)"
      if [[ -n "${hits}" ]]; then
        fail "${rel} names the TransportAdapter trait outside ${ADAPTER} (line(s) ${hits}). A second implementation, or a call through the trait, is a network path of the runtime this guard has not read."
      fi
    fi

    # Check 1(d): an activation entry called.
    hits="$(grep -nE "${ACTIVATION_CALL}" <<<"${view}" | cut -d: -f1 | tr '\n' ' ' || true)"
    if [[ -n "${hits}" ]]; then
      fail "${rel} calls the adapter's activation (activate_account / sync_account_groups / deactivate_account, or the runtime's activate_transport / sync_transport_groups; line(s) ${hits}). Haven's receive planes are its own, on the engine client; nothing activates a transport."
    fi

    # Check 2: the relay client's subscription plane.
    hits="$(grep -nE "${PLANE_CALL}" <<<"${view}" | cut -d: -f1 | tr '\n' ' ' || true)"
    if [[ -n "${hits}" ]]; then
      fail "${rel} calls the subscription plane of MDK's relay client (line(s) ${hits}). Its forwarder and its NIP-77 reconciler read whatever the client it holds delivers, and that client is the publish client."
    fi

    # Check 3: where the publish client is in reach, no subscribe call at all.
    if [[ "${rel}" == "${MANAGER}" || "${rel}" == "${ADAPTER}" ]] || grep -qE "${REACH}" <<<"${view}"; then
      while IFS= read -r n; do
        [[ -n "${n}" ]] || continue
        if ! marked_auto_closing "${file}" "${n}"; then
          fail "${rel}:${n} makes a subscribe/unsubscribe call in a file that has the publish client in reach. A REQ on that client goes to relays registered with the READ flag — relays Haven publishes to. The one REQ this file family may issue is the per-relay page, declared '${MARKER}'."
        fi
      done < <(grep -nE "${SUBSCRIBE_CALL}" <<<"${view}" | cut -d: -f1 || true)
    fi
  done < <(for root in "${SOURCE_ROOTS[@]}"; do find "${REPO_ROOT}/${root}" -type f -name '*.rs'; done | LC_ALL=C sort)

  check_adapter_impl

  # Check 4: no pool-wide subscribe on the publish client, marked or not. Read
  # with all whitespace removed, so a chain rustfmt wrapped keeps its receiver.
  hits="$(code_view "${REPO_ROOT}/${MANAGER}" | tr -d '[:space:]' | grep -oE "${POOL_WIDE}" | grep -vxE 'relay\.(subscribe|subscribe_with_id)\(' | sort -u | tr '\n' ' ' || true)"
  if [[ -n "${hits}" ]]; then
    fail "${MANAGER} calls subscribe( / subscribe_with_id( on something other than one relay's handle (${hits}). On the client or its pool that REQ goes to EVERY relay registered with the READ flag — every relay Haven publishes to, fanout targets included — auto-closing or not."
  fi

  check_neg_session

  if (( FAILED )); then
    exit 1
  fi
  log "OK: one adapter whose activation, receive and read-back do nothing, no relay-client subscription call, no subscribe where the publish client is in reach, and one empty-set dry-run NIP-77 session."
}

# Check 5: the one NIP-77 session shape.
check_neg_session() {
  local root file rel view sites body n
  sites=""
  while IFS= read -r file; do
    rel="${file#"${REPO_ROOT}/"}"
    view="$(code_view "${file}" | tr -d '[:space:]')"
    n="$({ grep -oE '(\.|::)sync\(' <<<"${view}" || true; } | wc -l | tr -d ' ')"
    if (( n > 0 )); then
      sites+="${rel}:${n} "
    fi
    if grep -qE '\.(sync_with|sync_with_items)\(|sync_targeted\(|negentropy_items\(' <<<"${view}"; then
      fail "${rel} calls a pool-wide or database-fed NIP-77 entry (.sync_with( / .sync_with_items( / sync_targeted( / negentropy_items(). Each sends the pool database's ids as the local set, or opens a session with every relay the pool holds; the one session Haven opens is neg_remote_ids's, with an empty set, one relay at a time."
    fi
    if grep -qE 'SyncDirection::(Up|Both)' <<<"${view}"; then
      fail "${rel} names SyncDirection::Up or ::Both. A NIP-77 session that uploads sends the relay events from the pool's database; Haven's runs Down, as a dry run."
    fi
    if [[ "${rel}" != "${MANAGER}" && "${rel}" != "${NEG_DRIVER}" ]] && grep -q 'neg_remote_ids(' <<<"${view}"; then
      fail "${rel} calls neg_remote_ids( — the NIP-77 session runs only from ${NEG_DRIVER}, inside a pass that is begun only in a wake, at most four routes per spacing."
    fi
  done < <(for root in "${SOURCE_ROOTS[@]}"; do find "${REPO_ROOT}/${root}" -type f -name '*.rs'; done | LC_ALL=C sort)
  if [[ "${sites}" != "${MANAGER}:1 " ]]; then
    fail ".sync( — or ::sync(, the same call by path — must appear exactly once, in ${MANAGER} (found: ${sites:-nowhere}). It opens a NIP-77 session; a second call is a second session shape this guard has not read."
    return
  fi
  defined_once "${MANAGER}" neg_remote_ids
  body="$(fn_body_tight "${REPO_ROOT}/${MANAGER}" neg_remote_ids)"
  if ! grep -qE '(\.|::)sync\(' <<<"${body}"; then
    fail "${MANAGER}'s one .sync( is not inside fn neg_remote_ids."
    return
  fi
  if [[ "${body}" != *'Ok(Some(handle))=self.client.relay(&url).await'* \
     || "${body}" != *'handle.sync(filter).items(std::iter::empty()).opts(options).with_outcomes()'* ]]; then
    fail "neg_remote_ids does not run handle.sync(filter).items(std::iter::empty()).opts(options).with_outcomes() on one relay's handle (self.client.relay(&url)). Without .items( the local set is read from the pool's database, and any other set is the device's inventory, sent to the relay as raw ids for every range under 32 items (negentropy 0.5.0 lib.rs 311-319); a session on the client addresses every relay it holds."
  fi
  n="$({ grep -o '\.direction(' <<<"${body}" || true; } | wc -l | tr -d ' ')"
  if [[ "${body}" != *".dry_run()"* || "${body}" != *".direction(SyncDirection::Down)"* ]] || (( n != 1 )); then
    fail "neg_remote_ids does not set .dry_run() and .direction(SyncDirection::Down), the direction once. Without both the pool sends its own REQ for what is missing, or uploads, on the publish client."
  fi
}

# ---------------------------------------------------------------------------
# Self-test. Each fixture is a whole tree run through the real entry point, and
# must fail with the message of the check it breaks.
# ---------------------------------------------------------------------------
self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  _tree() { # <tree>
    local t="$1"
    mkdir -p "${t}/haven-core/src/relay/live_sync" "${t}/haven-core/src/nostr/mls" "${t}/haven-core/src/circle" "${t}/haven/rust_builder/src" "${t}/tooling/soak/src"
    cat >"${t}/${MANAGER}" <<'RS'
// A comment naming client.subscribe(filter) subscribes nothing.
impl RelayManager {
    pub(crate) const fn publish_client(&self) -> &Client {
        &self.client
    }

    async fn read_one_relays_answer(relay: &Relay, filter: Filter) {
        // auto-closing REQ: the REQ exits on EOSE.
        let req = relay.subscribe(filter).with_id(id.clone());
        let _ = req.close_on(policy).await;
    }

    pub(crate) async fn neg_remote_ids(&self, relay: &str, filter: Filter) -> NegAnswer {
        let Ok(Some(handle)) = self.client.relay(&url).await else {
            return NegAnswer::Failed;
        };
        let options = SyncOptions::new()
            .initial_timeout(NEG_NEGOTIATION_WAIT)
            .direction(SyncDirection::Down)
            .dry_run();
        let session = handle
            .sync(filter)
            .items(std::iter::empty())
            .opts(options)
            .with_outcomes();
        NegAnswer::from(session.await)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_runtime_reads_name_no_activation() {
        for banned in ["activate_transport", "sync_transport_groups"] {
            assert!(!READS.contains(banned));
        }
    }
}
RS
    cat >"${t}/${ADAPTER}" <<'RS'
use cgka_traits::{TransportAdapter, TransportAdapterError, TransportDelivery};

struct OneRelay {
    client: Client,
}

// A provided method an MDK bump adds must be a decision here, not a default.
#[deny(clippy::missing_trait_methods)]
#[async_trait]
impl TransportAdapter for HavenAdapter {
    /// Haven's own planes subscribe, on their own verified clients.
    async fn activate_account(
        &self,
        _activation: TransportAccountActivation,
    ) -> Result<(), TransportAdapterError> {
        Ok(())
    }

    async fn sync_account_groups(
        &self,
        _sync: TransportGroupSync,
    ) -> Result<(), TransportAdapterError> {
        Ok(())
    }

    async fn deactivate_account(
        &self,
        _account_id: &MemberId,
    ) -> Result<(), TransportAdapterError> {
        Ok(())
    }

    async fn publish(
        &self,
        request: TransportPublishRequest,
    ) -> Result<TransportPublishReport, TransportAdapterError> {
        self.send_request(request, false).await
    }

    async fn receive(&self) -> Result<Option<TransportDelivery>, TransportAdapterError> {
        Ok(None)
    }

    async fn warm_event_limits(&self, _endpoints: &[TransportEndpoint]) {}

    async fn read_back(
        &self,
        _account_id: &MemberId,
        _message: &TransportMessage,
        endpoints: &[TransportEndpoint],
    ) -> Vec<TransportReadBack> {
        vec![TransportReadBack::NoAnswer; endpoints.len()]
    }
}

pub fn runtime_transport(client: Client) -> RuntimeTransport {
    assemble(OneRelay { client })
}
RS
    cat >"${t}/haven-core/src/nostr/mls/open.rs" <<'RS'
fn open(o: Opening) -> Session {
    let transport = runtime_transport(o.client);
    Session::with(transport)
}
RS
    cat >"${t}/haven-core/src/circle/manager.rs" <<'RS'
fn new(relays: &RelayManager) -> Host {
    SessionHost::open(relays.publish_client().clone())
}
RS
    # The engine client's own standing REQs: another client, another guard.
    cat >"${t}/haven-core/src/relay/live_sync/session.rs" <<'RS'
async fn open(client: &Client) {
    let _ = client.subscribe(targets).with_id(id.clone()).await;
    client.unsubscribe(&id).await;
}
RS
    cat >"${t}/${NEG_DRIVER}" <<'RS'
pub(crate) async fn reconcile_route(relays: &RelayManager, route: &NegRoute) {
    // A comment naming client.sync_with(urls, filter, opts) syncs nothing.
    let _ = relays.neg_remote_ids(url, filter).await;
}
RS
    printf 'pub fn api() {}\n' >"${t}/haven/rust_builder/src/api.rs"
    printf 'fn main() {}\n' >"${t}/tooling/soak/src/main.rs"
  }
  _case() { # <label> <want-rc> <want-msg-substring> <tree>
    local label="$1" want="$2" msg="$3" got=0 out
    checked=$(( checked + 1 ))
    out="$(REPO_ROOT_OVERRIDE="$4" bash "${BASH_SOURCE[0]}" 2>&1)" || got=$?
    if [[ "${got}" -ne "${want}" ]]; then
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%d, got rc=%d)\n%s\n' "${label}" "${want}" "${got}" "${out}" >&2
      fails=1
    elif [[ -n "${msg}" && "${out}" != *"${msg}"* ]]; then
      printf '  \033[1;31mFAIL\033[0m %s (rc=%d, but no message matched %q)\n%s\n' "${label}" "${got}" "${msg}" "${out}" >&2
      fails=1
    else
      printf '  \033[1;32mPASS\033[0m %s\n' "${label}"
    fi
  }

  echo "check_publish_client_no_subscription.sh --self-test"
  local t="${tmp}/ok"; _tree "${t}"
  _case "the tree shape passes: the one adapter, a marked per-relay REQ, the engine client's own REQs, an activation name in a string" 0 '' "${t}"

  # Check 1(a): MDK's own adapter and relay client, in each crate.
  t="${tmp}/adapter"; _tree "${t}"
  printf 'use transport_nostr_adapter::NostrTransportAdapter;\n' >>"${t}/tooling/soak/src/main.rs"
  _case "NostrTransportAdapter in the soak rig fails" 1 "names MDK's own adapter or relay client" "${t}"

  t="${tmp}/sdk-client"; _tree "${t}"
  printf 'fn f(c: Client) { let _ = NostrSdkRelayClient::new(c); }\n' >>"${t}/haven-core/src/nostr/mls/open.rs"
  _case "NostrSdkRelayClient built in the core fails" 1 "names MDK's own adapter or relay client" "${t}"

  t="${tmp}/client-trait"; _tree "${t}"
  printf 'fn f(c: &dyn NostrRelayClient) {}\n' >>"${t}/haven/rust_builder/src/api.rs"
  _case "the NostrRelayClient trait in the FFI crate fails" 1 "names MDK's own adapter or relay client" "${t}"

  # Check 1(b): the trait elsewhere, and a second implementation.
  t="${tmp}/trait"; _tree "${t}"
  printf 'use cgka_traits::TransportAdapter;\n' >>"${t}/tooling/soak/src/main.rs"
  _case "the TransportAdapter trait named in a second file fails" 1 'names the TransportAdapter trait outside' "${t}"

  t="${tmp}/error-type"; _tree "${t}"
  printf 'fn kind(e: &TransportAdapterError) -> u8 { 0 }\n' >>"${t}/haven/rust_builder/src/api.rs"
  _case "TransportAdapterError is not the adapter" 0 '' "${t}"

  t="${tmp}/second-impl"; _tree "${t}"
  printf '#[async_trait]\nimpl TransportAdapter for Other {}\n' >>"${t}/${ADAPTER}"
  _case "a second implementation in the adapter's own file fails" 1 'must implement TransportAdapter exactly once' "${t}"

  t="${tmp}/other-impl"; _tree "${t}"
  sed -i 's/impl TransportAdapter for HavenAdapter/impl TransportAdapter for Other/' "${t}/${ADAPTER}"
  _case "the one implementation on another type fails" 1 'must implement TransportAdapter exactly once' "${t}"

  # Check 1(c): each body through which a subscription or a read could start.
  t="${tmp}/activate-body"; _tree "${t}"
  sed -i '/_activation: TransportAccountActivation,/,/^    }$/ s/^        Ok(())$/        self.inner.open(_activation).await;\n        Ok(())/' "${t}/${ADAPTER}"
  _case "an activate_account that does something fails" 1 'HavenAdapter::activate_account is not exactly Ok(())' "${t}"

  t="${tmp}/sync-groups-body"; _tree "${t}"
  sed -i '/_sync: TransportGroupSync,/,/^    }$/ s/^        Ok(())$/        self.inner.sync_groups(_sync).await/' "${t}/${ADAPTER}"
  _case "a sync_account_groups that does something fails" 1 'HavenAdapter::sync_account_groups is not exactly Ok(())' "${t}"

  t="${tmp}/deactivate-body"; _tree "${t}"
  sed -i '/async fn deactivate_account(/,/^    }$/ s/^        Ok(())$/        self.inner.close().await/' "${t}/${ADAPTER}"
  _case "a deactivate_account that does something fails" 1 'HavenAdapter::deactivate_account is not exactly Ok(())' "${t}"

  t="${tmp}/receive-body"; _tree "${t}"
  sed -i 's/^        Ok(None)$/        Ok(self.deliveries.lock().await.pop_front())/' "${t}/${ADAPTER}"
  _case "a receive that delivers fails" 1 'HavenAdapter::receive is not exactly Ok(None)' "${t}"

  t="${tmp}/read-back-body"; _tree "${t}"
  sed -i 's/^        vec!\[TransportReadBack::NoAnswer; endpoints.len()\]$/        self.relay.ask(endpoints).await/' "${t}/${ADAPTER}"
  _case "a read_back that asks a relay fails" 1 'HavenAdapter::read_back is not exactly NoAnswer' "${t}"

  t="${tmp}/no-deny"; _tree "${t}"
  sed -i '/^#\[deny(clippy::missing_trait_methods)\]$/d' "${t}/${ADAPTER}"
  _case "the implementation without the missing-methods lint fails" 1 'no longer stands under #[deny(clippy::missing_trait_methods)]' "${t}"

  t="${tmp}/warm-body"; _tree "${t}"
  sed -i 's/^    async fn warm_event_limits(&self, _endpoints: &\[TransportEndpoint\]) {}$/    async fn warm_event_limits(\&self, endpoints: \&[TransportEndpoint]) {\n        self.relay.read_limits(endpoints).await;\n    }/' "${t}/${ADAPTER}"
  _case "a warm_event_limits that looks a limit up fails" 1 'HavenAdapter::warm_event_limits is not spelled out with an empty body' "${t}"

  t="${tmp}/warm-default"; _tree "${t}"
  sed -i '/^    async fn warm_event_limits(/,+1d' "${t}/${ADAPTER}"
  _case "a warm_event_limits left to the trait's default fails" 1 'HavenAdapter::warm_event_limits is not spelled out with an empty body' "${t}"

  # A sound body ahead of the one the trait dispatches to must not be the one
  # that is read.
  t="${tmp}/activate-decoy"; _tree "${t}"
  sed -i '/_activation: TransportAccountActivation,/,/^    }$/ s/^        Ok(())$/        self.inner.open(_activation).await;\n        Ok(())/' "${t}/${ADAPTER}"
  sed -i 's/^struct OneRelay {$/struct Idle;\n\nimpl Idle {\n    async fn activate_account(\n        \&self,\n        _activation: TransportAccountActivation,\n    ) -> Result<(), TransportAdapterError> {\n        Ok(())\n    }\n}\n\nstruct OneRelay {/' "${t}/${ADAPTER}"
  _case "a sound activate_account ahead of one that does something fails" 1 'defines fn activate_account 2 times' "${t}"

  # Check 1(d): an activation entry called, in each crate and each spelling.
  t="${tmp}/activate-transport"; _tree "${t}"
  printf 'async fn go(r: &Runtime) { let _ = r.activate_transport(since).await; }\n' >>"${t}/haven/rust_builder/src/api.rs"
  _case "the runtime's activate_transport called in the FFI crate fails" 1 "calls the adapter's activation" "${t}"

  t="${tmp}/sync-transport"; _tree "${t}"
  printf 'async fn go(r: &Runtime) {\n    let _ = r\n        .sync_transport_groups(since)\n        .await;\n}\n' >>"${t}/haven-core/src/nostr/mls/open.rs"
  _case "sync_transport_groups called across a wrapped chain fails" 1 "calls the adapter's activation" "${t}"

  t="${tmp}/activate"; _tree "${t}"
  printf 'async fn go(a: &A) { a.activate_account(activation).await; }\n' >>"${t}/tooling/soak/src/main.rs"
  _case "activate_account called in the soak rig fails" 1 "calls the adapter's activation" "${t}"

  t="${tmp}/activate-path"; _tree "${t}"
  printf 'async fn go(a: &HavenAdapter) { let _ = HavenAdapter::sync_account_groups(a, sync).await; }\n' >>"${t}/${ADAPTER}"
  _case "an activation entry called by path in the adapter's own file fails" 1 "calls the adapter's activation" "${t}"

  # Check 2.
  t="${tmp}/forwarder"; _tree "${t}"
  printf 'fn f(sdk: &S, a: A) { sdk.spawn_notification_forwarder(a); }\n' >>"${t}/haven-core/src/relay/live_sync/session.rs"
  _case "the notification forwarder fails, wherever it is called" 1 'calls the subscription plane' "${t}"

  t="${tmp}/reconcile"; _tree "${t}"
  printf 'async fn f(sdk: &S) { sdk\n        .reconcile_subscription(sub, items, progress)\n        .await; }\n' >>"${t}/tooling/soak/src/main.rs"
  _case "the NIP-77 reconciler fails across a wrapped chain" 1 'calls the subscription plane' "${t}"

  t="${tmp}/unsub-account"; _tree "${t}"
  printf 'async fn f(c: &C, id: &MemberId) { let _ = c.unsubscribe_account(id).await; }\n' >>"${t}/haven-core/src/nostr/mls/open.rs"
  _case "unsubscribe_account called fails" 1 'calls the subscription plane' "${t}"

  # Check 3: each file the publish client reaches.
  t="${tmp}/adapter-subscribe"; _tree "${t}"
  printf 'impl OneRelay { async fn listen(&self) { let _ = self.client.subscribe(filter).await; } }\n' >>"${t}/${ADAPTER}"
  _case "subscribe in the adapter's file fails" 1 'in a file that has the publish client in reach' "${t}"

  t="${tmp}/path-subscribe"; _tree "${t}"
  printf 'async fn f(c: &Client) { let _ = Client::subscribe(c, filter).await; }\n' >>"${t}/${ADAPTER}"
  _case "subscribe called by path in the adapter's file fails" 1 'in a file that has the publish client in reach' "${t}"

  t="${tmp}/open-subscribe"; _tree "${t}"
  printf 'async fn f(o: &Opening) { let _ = o.client.subscribe(filter).await; }\n' >>"${t}/haven-core/src/nostr/mls/open.rs"
  _case "subscribe in the file that calls runtime_transport( fails" 1 'in a file that has the publish client in reach' "${t}"

  t="${tmp}/accessor-unsubscribe"; _tree "${t}"
  printf 'async fn f(r: &RelayManager) { r.publish_client().unsubscribe_all().await; }\n' >>"${t}/haven-core/src/circle/manager.rs"
  _case "unsubscribe in a file that names publish_client fails" 1 'in a file that has the publish client in reach' "${t}"

  t="${tmp}/new-holder"; _tree "${t}"
  printf 'async fn f(t: &RuntimeTransport) { let _ = t.client().subscribe(filter).await; }\n' >"${t}/haven-core/src/relay/retick.rs"
  _case "subscribe in a new file that names RuntimeTransport fails" 1 'in a file that has the publish client in reach' "${t}"

  # Check 4.
  t="${tmp}/pool-wide"; _tree "${t}"
  printf 'impl RelayManager { async fn listen(&self) { let _ = self.client.subscribe(filter).await; } }\n' >>"${t}/${MANAGER}"
  _case "a pool-wide subscribe on the publish client fails" 1 "on something other than one relay's handle" "${t}"

  # The marker cannot buy a pool-wide REQ: auto-closing or not, it goes to
  # every READ relay.
  t="${tmp}/pool-wide-marked"; _tree "${t}"
  printf 'impl RelayManager { async fn ask(&self) {\n    // auto-closing REQ\n    let _ = self.client.subscribe(filter).with_id(id).await;\n} }\n' >>"${t}/${MANAGER}"
  _case "a pool-wide subscribe declared auto-closing still fails" 1 "on something other than one relay's handle" "${t}"

  t="${tmp}/unmarked-relay"; _tree "${t}"
  sed -i '/auto-closing REQ: the REQ exits on EOSE/d' "${t}/${MANAGER}"
  _case "the per-relay REQ without its marker fails" 1 'in a file that has the publish client in reach' "${t}"

  t="${tmp}/comment"; _tree "${t}"
  printf '// Never `self.client.subscribe(filter)` here, nor NostrTransportAdapter::activate_account(a).\n' >>"${t}/${ADAPTER}"
  _case "a comment naming every banned call passes" 0 '' "${t}"

  # Check 5.
  t="${tmp}/neg-second"; _tree "${t}"
  printf 'async fn f(r: &Relay) { let _ = r.sync(filter).await; }\n' >>"${t}/tooling/soak/src/main.rs"
  _case "a second .sync( call fails" 1 'must appear exactly once' "${t}"

  t="${tmp}/neg-path"; _tree "${t}"
  printf 'async fn f(handle: &Relay, filter: Filter) { let _ = Relay::sync(handle, filter).await; }\n' >>"${t}/haven-core/src/relay/live_sync/session.rs"
  _case "a second session opened by path (Relay::sync() fails" 1 'must appear exactly once' "${t}"

  t="${tmp}/neg-only-path"; _tree "${t}"
  sed -i 's/^        let session = handle$/        let session = Relay::sync(\&handle, filter)/; /^            \.sync(filter)$/d' "${t}/${MANAGER}"
  _case "the one session opened by path is still read, and is not the pinned shape" 1 'does not run handle.sync(filter).items(std::iter::empty())' "${t}"

  t="${tmp}/neg-decoy"; _tree "${t}"
  sed -i 's/^impl RelayManager {$/impl Spare {\n    async fn neg_remote_ids(\&self) {}\n}\n\nimpl RelayManager {/' "${t}/${MANAGER}"
  _case "a second neg_remote_ids ahead of the real one fails" 1 'defines fn neg_remote_ids 2 times' "${t}"

  t="${tmp}/neg-elsewhere"; _tree "${t}"
  sed -i 's/^    pub(crate) async fn neg_remote_ids(/    pub(crate) async fn neg_session(/' "${t}/${MANAGER}"
  _case "the one .sync( outside fn neg_remote_ids fails" 1 'is not inside fn neg_remote_ids' "${t}"

  t="${tmp}/neg-not-dry"; _tree "${t}"
  sed -i '/\.dry_run();/d; s/\.direction(SyncDirection::Down)/.direction(SyncDirection::Down);/' "${t}/${MANAGER}"
  _case "a session that is not a dry run fails" 1 'does not set .dry_run()' "${t}"

  t="${tmp}/neg-both"; _tree "${t}"
  sed -i 's/SyncDirection::Down/SyncDirection::Both/' "${t}/${MANAGER}"
  _case "a session that uploads fails" 1 'names SyncDirection::Up or ::Both' "${t}"

  t="${tmp}/neg-redirected"; _tree "${t}"
  sed -i 's/^            \.dry_run();$/            .dry_run()\n            .direction(direction);/' "${t}/${MANAGER}"
  _case "a direction set a second time fails" 1 'does not set .dry_run()' "${t}"

  t="${tmp}/neg-inventory"; _tree "${t}"
  sed -i 's/\.items(std::iter::empty())/.items(held)/; s/let options = SyncOptions::new()/let _unused = std::iter::empty::<u8>();\n        let options = SyncOptions::new()/' "${t}/${MANAGER}"
  _case "a session handed the inventory fails, though the body builds an empty iterator elsewhere" 1 'does not run handle.sync(filter).items(std::iter::empty())' "${t}"

  t="${tmp}/neg-database"; _tree "${t}"
  sed -i '/^            \.items(std::iter::empty())$/d' "${t}/${MANAGER}"
  _case "a session with no .items( — the database's set — fails" 1 'does not run handle.sync(filter).items(std::iter::empty())' "${t}"

  t="${tmp}/neg-reopts"; _tree "${t}"
  sed -i 's/^            \.opts(options)$/            .opts(options)\n            .opts(SyncOptions::new())/' "${t}/${MANAGER}"
  _case "options replaced after they were set fail" 1 'does not run handle.sync(filter).items(std::iter::empty())' "${t}"

  t="${tmp}/neg-client"; _tree "${t}"
  sed -i 's/let Ok(Some(handle)) = self.client.relay(&url).await else {/let handle = \&self.client; if false {/' "${t}/${MANAGER}"
  _case "a session on the client, not one relay's handle, fails" 1 'does not run handle.sync(filter).items(std::iter::empty())' "${t}"

  t="${tmp}/neg-sync-with"; _tree "${t}"
  printf 'async fn f(c: &Client) { let _ = c.sync_with(urls, filter, &opts).await; }\n' >>"${t}/haven-core/src/nostr/mls/open.rs"
  _case "a database-fed sync_with( fails" 1 'pool-wide or database-fed NIP-77 entry' "${t}"

  t="${tmp}/neg-items"; _tree "${t}"
  printf 'async fn f(d: &D) { let _ = d.negentropy_items(filter).await; }\n' >>"${t}/haven/rust_builder/src/api.rs"
  _case "negentropy_items( fails" 1 'pool-wide or database-fed NIP-77 entry' "${t}"

  t="${tmp}/neg-caller"; _tree "${t}"
  printf 'async fn f(r: &RelayManager) { let _ = r.neg_remote_ids(url, filter).await; }\n' >>"${t}/haven-core/src/relay/live_sync/session.rs"
  _case "neg_remote_ids( called outside the driver fails" 1 'runs only from' "${t}"

  t="${tmp}/no-manager"; _tree "${t}"
  rm "${t}/${MANAGER}"
  _case "a missing manager.rs is a misconfiguration" 2 '' "${t}"

  t="${tmp}/no-adapter"; _tree "${t}"
  rm "${t}/${ADAPTER}"
  _case "a missing runtime_transport.rs is a misconfiguration, not a pass" 2 '' "${t}"

  if (( fails )); then
    echo "self-test: FAILED" >&2
    return 1
  fi
  if (( checked != SELF_TEST_FIXTURES )); then
    echo "self-test: ran ${checked} fixture(s), expected exactly ${SELF_TEST_FIXTURES}. A fixture was added or removed without moving the pin — the one way a deleted fixture reports success." >&2
    return 1
  fi
  echo "self-test: OK (${checked}/${SELF_TEST_FIXTURES} fixtures)"
}

case "${1:-}" in
  --self-test) self_test ;;
  '') run_check ;;
  *) echo "usage: $(basename "$0") [--self-test]" >&2; exit 2 ;;
esac
