#!/usr/bin/env bash
# CI guard: a harness must deliver what it founds, and never resolve a staged
# commit itself; the product resolves none past MDK's runtime.
#
# ## The first root: integration tests that found a circle on the FFI
#
# A founded circle is canonical the moment `RelayManagerFfi.createCircleDriven`
# returns (MDK's `SendResult::FoundingGroupCreated`): there is no staged
# create left to confirm or roll back. The driven create records each founding
# Welcome and sends it from that record; no Welcome event reaches Dart, and the
# plain publish refuses a gift wrap. What a harness can still get wrong is to
# take a Welcome no relay acknowledged as delivered — an invitee whose Welcome
# never reached a relay never joins, and the scenario then fails on the
# RECEIVE path ("peer location never surfaced", a timeout) with nothing
# pointing back at the create.
#
# The shared helper `createCircleDelivered`
# (haven/integration_test/e2e/_lib/circle_creation.dart) is the one place a
# harness calls the driven create, and it requires every Welcome to be
# acknowledged during the call. This guard keeps every direct-FFI create on it,
# and keeps the shapes of the deleted Dart-published create (its result type,
# its `welcomeEvents`, `publishWelcome`, `GiftWrappedWelcome`) out of the
# integration tests.
#
# Nor can a harness resolve a staged commit: the bridge carries no confirm, no
# rollback and no pending ref, because the product's driver is the only way a
# commit leaves the device (Security Rule 13). The guard keeps the deleted
# symbols out of the integration tests, so a stale harness fails here rather
# than as a compile error far from its cause.
#
# ## The second root: the Tier-1 soak rig
#
# `tooling/soak` reaches the same engine from Rust, and the rule binds it
# harder: it is the world's only publisher, and the soak grades the SHIPPED
# publish path only if every commit it makes is staged, sent, confirmed and
# rolled back through the entries the app itself calls (`CircleManager`'s
# `*_driven` ones). A rig that staged a change or built the driver itself
# (`Publishing {`, `SendIntent`, a `*_staging(` call), or that resolved a
# staged commit itself — `confirm_published`,
# `finalize_relay_update`, `publish_failed`, or the legacy receive entry that
# hands a commit back to its caller, `decrypt_location_collecting_commits` —
# would grade a publish path the product does not have, and could merge a
# commit no relay ever acknowledged.
#
# ## The third: the doors past the runtime
#
# MDK's runtime records a commit before it sends it, confirms it on a relay's
# acknowledgement and rolls it back on proven refusals alone. Its public API
# also holds doors past that: the session behind it, which confirms or rolls
# back whatever it is handed, and the record itself, which can be written to
# state an acknowledgement that never came. The product opens one of them, once
# each way: to abandon a removal the user dismissed it stages a self-update no
# relay is sent and rolls it back.
#
# What is behind those doors is proved by tests, which this guard does not run
# (Security Rule 13, haven-core):
#   13.1 a record before a send: src/nostr/mls/host.rs
#        `an_event_with_a_fanout_row_is_refused_to_every_other_sender_while_the_row_stands`,
#        tests/security_rule_gates.rs `a_fanout_is_the_only_way_a_commit_leaves_the_device`,
#        tests/fanout_driver_e2e.rs `nothing_but_the_driver_sends_an_event_that_has_a_fanout_row`
#   13.2 acked means acked: src/relay/fanout.rs
#        `a_change_is_confirmed_only_on_an_acknowledgement`,
#        tests/publish_before_apply_send_e2e.rs `add_members_confirms_only_on_an_ack`,
#        `remove_members_confirms_only_on_an_ack`, `update_circle_relays_confirms_only_on_an_ack`
#   13.3 rolled back on proof: src/relay/fanout.rs
#        `a_change_every_relay_refused_is_rolled_back_and_holds_nothing`,
#        tests/fanout_driver_e2e.rs `a_rollback_never_retires_a_commit_a_relay_may_hold`
#   13.6 a failed confirm is no failed publish: tests/fanout_driver_e2e.rs
#        `a_failed_confirm_is_never_a_rollback_and_the_next_drive_confirms_it`,
#        tests/fanout_end_e2e.rs `only_a_busy_store_is_asked_to_confirm_again`
#
# Pure-grep gate (no Flutter or Rust toolchain) so it runs fast and
# independently.
#
# Checks:
#   1. No integration-test file names a deleted resolution or Welcome-publish
#      symbol — `confirmPublished(`, `publishFailed(`, `finalizeRelayUpdate(`,
#      `decryptLocationCollectingCommits(`, `PendingStateRefFfi`,
#      `CommitToPublishFfi`, `publishWelcome(`, `GiftWrappedWelcome`,
#      `CircleCreationResultFfi`, `.welcomeEvents` — in code rather than in a
#      comment; and none but the helper file calls `.createCircleDriven(`.
#   2. No file under tooling/soak resolves a staged commit itself: none calls
#      `confirm_published(`, `finalize_relay_update(`, `publish_failed(` or
#      `decrypt_location_collecting_commits(`, in code rather than in a
#      comment; and the rig, `src/rig`, neither stages a change nor builds
#      the driver (`Publishing {`, `SendIntent`, `_staging(`) and still calls
#      each of the app's `*_driven` entries listed in RIG_ENTRIES.
#   3. In the shipped Rust of haven-core/src, haven/rust_builder/src and
#      tooling/soak/src (scripts/ci/lib/rust_view.sh), in any spelling:
#      - `session_mut`, `publish_not_delivered`, and every name that begins
#        `confirm_published`, `publish_failed` or
#        `confirm_host_change_without_publish` appear nowhere;
#      - `confirm_commit_without_publish_with_audit_context` and
#        `rollback_prepared_session_commit` are named once each, in
#        `abandon_staged_removal` (haven-core/src/nostr/mls/host.rs);
#      - a fanout record is written (`put_outbound_fanout`, and the store's
#        `put_observed_outbound_fanout`, `put_transport_fanout`) only by the
#        three functions listed in RECORD_WRITERS.
#
# Usage:
#   check_e2e_publish_before_apply.sh              run every check over the tree
#   check_e2e_publish_before_apply.sh --self-test  fixtures, both directions
#
# Exit codes:
#   0  all checks pass
#   1  a harness founds a circle it never delivers or names a deleted
#      resolution symbol, the rig resolves a staged commit itself, or the
#      product opens a door past the runtime that is not listed
#   2  expected paths missing, or a tree this guard cannot read

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly REPO_ROOT
readonly IT_REL='haven/integration_test'
readonly HELPER_REL="${IT_REL}/e2e/_lib/circle_creation.dart"
readonly SOAK_REL='tooling/soak'
readonly ABANDON_REL='haven-core/src/nostr/mls/host.rs'
# The open's sweep writes back a record whose commit was applied; the other two
# only make a relay's next attempt due.
readonly RECORD_WRITERS=(
  'haven-core/src/nostr/mls/open.rs:sweep_stale_fanouts'
  'haven-core/src/relay/fanout.rs:owe_now'
  'haven-core/src/relay/live_sync/processor.rs:wake_retained_sends'
)
# shellcheck source=scripts/ci/lib/rust_view.sh
. "${REPO_ROOT}/scripts/ci/lib/rust_view.sh"

# How many fixtures the self-test runs. Pinned, because a fixture that stops
# running is the one way a deleted check reports success.
readonly SELF_TEST_FIXTURES=57

log() {
  printf '\033[1;34m[check_e2e_publish_before_apply]\033[0m %s\n' "$*"
}

fail() {
  printf '\033[1;31m[check_e2e_publish_before_apply] FAIL:\033[0m %s\n' "$*" >&2
  FAILED=1
}

# ---------------------------------------------------------------------------
# Check 1: no integration test names a deleted resolution symbol, and none
# founds a circle it never delivers.
# ---------------------------------------------------------------------------
check_dart_names_no_resolution() { # <root>
  local root="$1" it="$1/${IT_REL}"
  [[ -d "${it}" ]] || return 0
  local violations="" file
  local symbols='confirmPublished\(|publishFailed\(|finalizeRelayUpdate\(|decryptLocationCollectingCommits\(|PendingStateRefFfi|CommitToPublishFfi|publishWelcome\(|GiftWrappedWelcome|CircleCreationResultFfi|\.welcomeEvents'
  while IFS= read -r file; do
    if grep -vE '^[[:space:]]*//' "${file}" 2>/dev/null | grep -E "${symbols}" >/dev/null; then
      violations+="  ${file#"${root}/"}"$'\n'
    fi
  done < <(find "${it}" -type f -name '*.dart' | sort)

  if [[ -n "${violations}" ]]; then
    printf '%s' "${violations}" >&2
    fail "the file(s) above name a resolution or a Welcome publish the bridge no longer carries. A commit is staged, sent, confirmed and rolled back by the fanout driver alone, and a founding Welcome is sent from its record (Security Rule 13); drive the change through its driven entry (a create through createCircleDelivered) and read its typed outcome"
  fi
}

check_dart_creates_are_delivered() { # <root>
  local root="$1" it="$1/${IT_REL}" helper="$1/${HELPER_REL}"
  [[ -d "${it}" ]] || return 0
  local violations="" file
  while IFS= read -r file; do
    # The helper itself defines the sanctioned wrapper — skip it.
    [[ "${file}" == "${helper}" ]] && continue
    # Comment lines are dropped: prose naming the call has not made it. No
    # `-q` on the reader: an early exit would SIGPIPE the filter and
    # `pipefail` would report the match as a miss.
    if grep -vE '^[[:space:]]*//' "${file}" 2>/dev/null \
         | grep -F '.createCircleDriven(' >/dev/null; then
      violations+="  ${file#"${root}/"}"$'\n'
    fi
  done < <(find "${it}" -type f -name '*.dart' | sort)

  if [[ -n "${violations}" ]]; then
    printf '%s' "${violations}" >&2
    fail "the file(s) above call createCircleDriven() themselves, so nothing requires its Welcomes to have been acknowledged — an invitee whose Welcome never reached a relay never joins, and the scenario times out on the receive path. Route the create through createCircleDelivered() in e2e/_lib/circle_creation.dart"
  fi
}

# ---------------------------------------------------------------------------
# Check 2: no soak source or test resolves a staged commit itself; the rig's
# publish path is the product's driver.
# ---------------------------------------------------------------------------
# The app's entries the rig makes each kind of change through, as
# <file under src/rig>:<entry>.
readonly RIG_ENTRIES=(
  circle.rs:create_circle_driven
  world.rs:update_circle_relays_driven
  world.rs:remove_members_driven
  world.rs:add_members_driven
  world.rs:admin_handoff_driven
  world.rs:self_demote_driven
  world.rs:leave_circle_driven
  world.rs:seal_location_driven
)
check_soak_commits_go_through_the_driver() { # <root>
  local root="$1" soak="$1/${SOAK_REL}"
  [[ -d "${soak}" ]] || return 0
  local violations="" file
  local rungs='confirm_published\(|finalize_relay_update\(|publish_failed\(|decrypt_location_collecting_commits\('
  while IFS= read -r file; do
    # Comment lines are dropped: prose naming a rung has not called it.
    if grep -vE '^[[:space:]]*//' "${file}" 2>/dev/null | grep -E "${rungs}" >/dev/null; then
      violations+="  ${file#"${root}/"}"$'\n'
    fi
  done < <(find "${soak}/src" "${soak}/tests" -type f -name '*.rs' 2>/dev/null | sort)

  if [[ -n "${violations}" ]]; then
    printf '%s' "${violations}" >&2
    fail "the file(s) above resolve a staged commit themselves. Every commit the rig makes goes through the app's own *_driven entries, under which MDK's runtime confirms only on a relay's OK and rolls back only on a proven refusal (Security Rule 13); a rig that resolves commits itself grades a publish path the product does not have"
  fi
  local rig="${soak}/src/rig" entry
  if grep -rnE --include='*.rs' '\bPublishing[[:space:]]*\{|\bSendIntent\b|_staging\(' "${rig}" 2>/dev/null \
    | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' >&2; then
    fail "the rig stages a change or builds the driver itself: every commit it makes goes through the app's own *_driven entries (Security Rule 13)"
  fi
  for entry in "${RIG_ENTRIES[@]}"; do
    file="${rig}/${entry%%:*}"
    if ! grep -vE '^[[:space:]]*//' "${file}" 2>/dev/null | grep -F ".${entry#*:}(" >/dev/null; then
      fail "${file#"${root}/"} no longer calls .${entry#*:}(: the rig's path for that change moved — restore it, or update this guard"
    fi
  done
}

# ---------------------------------------------------------------------------
# Check 3: the doors past the runtime.
# ---------------------------------------------------------------------------
check_no_door_past_the_runtime() { # <root>
  local view
  if ! view="$(rust_tree_view "$1" haven-core/src haven/rust_builder/src "${SOAK_REL}/src")"; then
    fail "the product's Rust could not be read, so no door past the runtime was looked for"
    return 0
  fi
  _doors() { # _doors <name regex> <expected sites, sorted> <why>
    local got
    got="$(view_sites "${view}" "(^|[^A-Za-z0-9_])$1" | sort)"
    [[ "${got}" == "$2" ]] && return 0
    printf '  %s\n' "${got:-(nowhere)}" >&2
    fail "\`$1\` is named at the place(s) above, expected [${2//$'\n'/; }]: $3 (Security Rule 13)"
  }
  local name
  for name in session_mut confirm_published publish_failed publish_not_delivered; do
    _doors "${name}" "" "the session behind MDK's runtime applies or rolls back what no relay answered for"
  done
  _doors confirm_host_change_without_publish "" "it stages a commit no record holds"
  for name in confirm_commit_without_publish_with_audit_context rollback_prepared_session_commit; do
    _doors "${name}" "${ABANDON_REL}:abandon_staged_removal" \
      "a commit staged past every record is rolled back where it is staged"
  done
  _doors 'put_(outbound|observed_outbound|transport)_fanout' \
    "$(printf '%s\n' "${RECORD_WRITERS[@]}" | sort)" \
    "a record written by hand can state an acknowledgement no relay gave"
}

run_all() { # <root>
  check_dart_names_no_resolution "$1"
  check_dart_creates_are_delivered "$1"
  check_soak_commits_go_through_the_driver "$1"
  check_no_door_past_the_runtime "$1"
}

# ---------------------------------------------------------------------------
# Self-test. Every check has a fixture in BOTH directions — the shape that must
# pass and the exact regression that must fail — plus the routes by which each
# could rot into a rubber stamp (a root that is absent, a helper that is
# skipped).
# ---------------------------------------------------------------------------
self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  _case() { # _case <label> <want-rc> <fn> <root>
    local label="$1" want="$2" fn="$3" root="$4" got=0
    checked=$(( checked + 1 ))
    ( FAILED=0; "${fn}" "${root}" >/dev/null 2>&1; exit "${FAILED}" ) || got=1
    if [[ "${got}" -eq "${want}" ]]; then
      printf '  \033[1;32mPASS\033[0m %s\n' "${label}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%d, got rc=%d)\n' "${label}" "${want}" "${got}" >&2
      fails=1
    fi
  }

  _mk() { # _mk <root> — a tree in the shape every root expects
    local r="$1"
    mkdir -p "${r}/${IT_REL}/e2e/_lib" "${r}/${SOAK_REL}/src/rig" "${r}/${SOAK_REL}/tests" \
      "${r}/haven-core/src/nostr/mls" "${r}/haven/rust_builder/src"
    mkdir -p "${r}/haven-core/src/relay/live_sync"
    printf 'async fn abandon_staged_removal() {\n    rt.confirm_commit_without_publish_with_audit_context(i).await;\n    rt.rollback_prepared_session_commit(c).await;\n}\n' \
      > "${r}/${ABANDON_REL}"
    local writer
    for writer in "${RECORD_WRITERS[@]}"; do
      printf 'fn %s() { rt.put_outbound_fanout(&row); }\n' "${writer##*:}" > "${r}/${writer%%:*}"
    done
    printf 'pub fn api() {}\n' > "${r}/haven/rust_builder/src/api.rs"
    printf 'Future<void> createCircleDelivered() async { final o = await rm.createCircleDriven(); require(o); }\n' \
      > "${r}/${HELPER_REL}"
    printf 'void main() { createCircleDelivered(); }\n' \
      > "${r}/${IT_REL}/e2e/flow_test.dart"
    local entry
    : > "${r}/${SOAK_REL}/src/rig/circle.rs"
    : > "${r}/${SOAK_REL}/src/rig/world.rs"
    for entry in "${RIG_ENTRIES[@]}"; do
      printf 'async fn via_%s() { manager.%s(args).await; }\n' "${entry#*:}" "${entry#*:}" \
        >> "${r}/${SOAK_REL}/src/rig/${entry%%:*}"
    done
    printf 'fn control() { let _ = world.change(d, c); }\n' \
      > "${r}/${SOAK_REL}/tests/oracles.rs"
  }

  echo "check_e2e_publish_before_apply.sh --self-test"

  # The compliant tree, both roots.
  local ok="${tmp}/ok"; _mk "${ok}"
  _case "a Dart create routed through the helper passes" 0 check_dart_creates_are_delivered "${ok}"
  _case "a soak commit through the driver passes" 0 check_soak_commits_go_through_the_driver "${ok}"
  _case "an integration test naming no resolution passes" 0 check_dart_names_no_resolution "${ok}"
  _case "the abandon and the three record writers pass" 0 check_no_door_past_the_runtime "${ok}"

  local resolves="${tmp}/resolves"; _mk "${resolves}"
  printf 'void main() async { await manager.confirmPublished(pending: p); }\n' \
    > "${resolves}/${IT_REL}/e2e/flow_test.dart"
  _case "an integration test confirming a commit itself fails" 1 check_dart_names_no_resolution "${resolves}"

  local holds_ref="${tmp}/holds-ref"; _mk "${holds_ref}"
  printf 'void keep(PendingStateRefFfi p) {}\n' \
    > "${holds_ref}/${IT_REL}/e2e/flow_test.dart"
  _case "an integration test holding a pending ref fails" 1 check_dart_names_no_resolution "${holds_ref}"

  local names_in_comment="${tmp}/names-in-comment"; _mk "${names_in_comment}"
  printf '// publishFailed( once lived here.\nvoid main() { createCircleDelivered(); }\n' \
    > "${names_in_comment}/${IT_REL}/e2e/flow_test.dart"
  _case "a comment naming a deleted symbol is not a use" 0 check_dart_names_no_resolution "${names_in_comment}"

  # Every door, opened where it is not listed.
  local call door api="haven/rust_builder/src/api.rs"
  for call in 'rt.session_mut()' 's.confirm_published(p)' 's.confirm_published_fanout(p, f)' \
    's.confirm_published_fanout_and_retire(p, f)' 's.publish_failed(p)' 's.publish_failed_fanout(p, f)' \
    's.publish_not_delivered(p)' 'AccountDeviceSession::confirm_published(&mut s, p)' \
    'rt.confirm_host_change_without_publish_with_audit_context(i, c)' \
    'rt.confirm_host_change_without_publish_with_ratchet_tree_mode_and_audit_context(i, m, c)' \
    'rt.confirm_commit_without_publish_with_audit_context(i)' 'rt.rollback_prepared_session_commit(c)' \
    'rt.put_outbound_fanout(&row)' 'store.put_observed_outbound_fanout(&row)' 'store.put_transport_fanout(&row)'; do
    door="${tmp}/door${checked}"; _mk "${door}"
    printf 'async fn undo() { %s; }\n' "${call}" >> "${door}/${api}"
    _case "${call} in a new place fails" 1 check_no_door_past_the_runtime "${door}"
  done

  local shape text
  for shape in "${SHIPPED_SHAPES[@]}"; do
    door="${tmp}/door${checked}"; _mk "${door}"; text="${shape#*|}"
    printf '%s\n' "${text//@/"s.publish_failed_fanout(p, f)"}" >> "${door}/${api}"
    _case "a rollback ${shape%%|*} fails" 1 check_no_door_past_the_runtime "${door}"
  done
  for shape in "${NO_CODE_SHAPES[@]}"; do
    door="${tmp}/door${checked}"; _mk "${door}"; text="${shape#*|}"
    printf '%s\n' "${text//@/"s.publish_failed_fanout(p, f)"}" >> "${door}/${api}"
    _case "a rollback ${shape%%|*} passes" 0 check_no_door_past_the_runtime "${door}"
  done

  local moved_site="${tmp}/moved-site"; _mk "${moved_site}"
  printf 'async fn settle() { rt.confirm_commit_without_publish_with_audit_context(i); rt.rollback_prepared_session_commit(c); }\n' \
    > "${moved_site}/${ABANDON_REL}"
  _case "the abandon's doors in another function fail" 1 check_no_door_past_the_runtime "${moved_site}"

  local quiet="${tmp}/quiet"; _mk "${quiet}"
  printf '// s.confirm_published( is the runtime%ss.\nconst S: &str = "session_mut(";\n#[cfg(test)]\nmod tests { fn t() { s.publish_failed(p); } }\n' "'" \
    >> "${quiet}/${api}"
  _case "a comment, a string and a test naming a door pass" 0 check_no_door_past_the_runtime "${quiet}"

  local unreadable="${tmp}/unreadable"; _mk "${unreadable}"
  printf 'const A: &str = "{;\n' >> "${unreadable}/${api}"
  _case "Rust that cannot be read fails" 1 check_no_door_past_the_runtime "${unreadable}"

  # The regressions, one per check.
  local handed="${tmp}/handed"; _mk "${handed}"
  printf 'void main() async { final c = await ffi.createCircle(); bob.process(c.welcomeEvents.first); }\n' \
    > "${handed}/${IT_REL}/e2e/flow_test.dart"
  _case "a test handing over the old create's welcomeEvents fails" 1 check_dart_names_no_resolution "${handed}"

  local publishes_welcome="${tmp}/publishes-welcome"; _mk "${publishes_welcome}"
  printf 'void main() async { await relay.publishWelcome(welcomeEvent: w); }\n' \
    > "${publishes_welcome}/${IT_REL}/e2e/flow_test.dart"
  _case "a test publishing a Welcome itself fails" 1 check_dart_names_no_resolution "${publishes_welcome}"

  local old_result="${tmp}/old-result"; _mk "${old_result}"
  printf 'final CircleCreationResultFfi creation;\n' \
    > "${old_result}/${IT_REL}/e2e/flow_test.dart"
  _case "a test naming the deleted create result fails" 1 check_dart_names_no_resolution "${old_result}"

  local bad_dart="${tmp}/bad-dart"; _mk "${bad_dart}"
  printf 'void main() { rm.createCircleDriven(circle: m, foreground: true); }\n' \
    > "${bad_dart}/${IT_REL}/e2e/flow_test.dart"
  _case "a driven create outside the helper fails" 1 check_dart_creates_are_delivered "${bad_dart}"

  local commented_dart="${tmp}/commented-dart"; _mk "${commented_dart}"
  printf '// rm.createCircleDriven( is what the helper calls.\nvoid main() { createCircleDelivered(); }\n' \
    > "${commented_dart}/${IT_REL}/e2e/flow_test.dart"
  _case "a comment naming the driven create is not a call" 0 check_dart_creates_are_delivered "${commented_dart}"

  local bad_confirm="${tmp}/bad-confirm"; _mk "${bad_confirm}"
  printf 'fn helper() { mgr.confirm_published(p); }\n' \
    > "${bad_confirm}/${SOAK_REL}/tests/oracles.rs"
  _case "a soak confirm of its own fails" 1 check_soak_commits_go_through_the_driver "${bad_confirm}"

  local bad_finalize="${tmp}/bad-finalize"; _mk "${bad_finalize}"
  printf 'fn helper() { mgr.finalize_relay_update(p, g); }\n' \
    > "${bad_finalize}/${SOAK_REL}/tests/oracles.rs"
  _case "a soak finalize of its own fails" 1 check_soak_commits_go_through_the_driver "${bad_finalize}"

  local bad_rollback="${tmp}/bad-rollback"; _mk "${bad_rollback}"
  mkdir -p "${bad_rollback}/${SOAK_REL}/src/scenarios"
  printf 'async fn arm() { mgr.publish_failed(staged.pending).await; }\n' \
    > "${bad_rollback}/${SOAK_REL}/src/scenarios/s18.rs"
  _case "a soak rollback of its own, in a scenario source, fails" 1 check_soak_commits_go_through_the_driver "${bad_rollback}"

  local bad_receive="${tmp}/bad-receive"; _mk "${bad_receive}"
  printf 'async fn arm() { let i = mgr.decrypt_location_collecting_commits(&e).await; }\n' \
    > "${bad_receive}/${SOAK_REL}/tests/oracles.rs"
  _case "the legacy receive entry that hands a commit back fails" 1 check_soak_commits_go_through_the_driver "${bad_receive}"

  local commented="${tmp}/commented"; _mk "${commented}"
  printf '// confirm_published( is what the product calls inside its driver.\nfn helper() { let _ = world.change(d, c); }\n' \
    > "${commented}/${SOAK_REL}/tests/oracles.rs"
  _case "a comment naming a rung is not a call" 0 check_soak_commits_go_through_the_driver "${commented}"

  local own_driver="${tmp}/own-driver"; _mk "${own_driver}"
  printf 'pub fn publishing(&self) -> Publishing<T> { Publishing { fanout: &self.t } }\n' \
    >> "${own_driver}/${SOAK_REL}/src/rig/circle.rs"
  _case "a rig that builds the driver itself fails" 1 check_soak_commits_go_through_the_driver "${own_driver}"

  local own_intent="${tmp}/own-intent"; _mk "${own_intent}"
  printf 'fn stage() { let _ = SendIntent::RemoveMembers { group_id, members }; }\n' \
    >> "${own_intent}/${SOAK_REL}/src/rig/world.rs"
  _case "a rig that names a send intent fails" 1 check_soak_commits_go_through_the_driver "${own_intent}"

  local own_staging="${tmp}/own-staging"; _mk "${own_staging}"
  printf 'async fn stage() { mgr.remove_members_staging(g, m).await; }\n' \
    >> "${own_staging}/${SOAK_REL}/src/rig/world.rs"
  _case "a rig that stages a change itself fails" 1 check_soak_commits_go_through_the_driver "${own_staging}"

  local no_entry="${tmp}/no-entry"; _mk "${no_entry}"
  printf '// manager.create_circle_driven( once lived here.\npub fn nothing() {}\n' \
    > "${no_entry}/${SOAK_REL}/src/rig/circle.rs"
  _case "a rig that no longer calls one of the app's entries fails" 1 check_soak_commits_go_through_the_driver "${no_entry}"

  local driver_named="${tmp}/driver-named"; _mk "${driver_named}"
  printf '// Publishing { fanout } and SendIntent once lived here.\n' \
    >> "${driver_named}/${SOAK_REL}/src/rig/world.rs"
  _case "a comment naming the driver is not a use" 0 check_soak_commits_go_through_the_driver "${driver_named}"

  # The helper is the one allowed definition site; skipping it must not skip
  # anything else.
  local helper_only="${tmp}/helper-only"; _mk "${helper_only}"
  rm -f "${helper_only}/${IT_REL}/e2e/flow_test.dart"
  _case "the sanctioned helper alone passes" 0 check_dart_creates_are_delivered "${helper_only}"

  # An absent root is inert rather than clean-by-accident in the other
  # direction: the full run below is what requires both to exist.
  local no_soak="${tmp}/no-soak"; _mk "${no_soak}"
  rm -rf "${no_soak:?}/${SOAK_REL}"
  _case "an absent soak root is inert" 0 check_soak_commits_go_through_the_driver "${no_soak}"
  local no_dart="${tmp}/no-dart"; _mk "${no_dart}"
  rm -rf "${no_dart:?}/${IT_REL}"
  _case "an absent integration-test root is inert" 0 check_dart_creates_are_delivered "${no_dart}"

  if (( fails )); then
    echo "self-test: FAILED" >&2
    return 1
  fi
  if (( checked != SELF_TEST_FIXTURES )); then
    echo "self-test: ran ${checked} fixture(s), expected exactly ${SELF_TEST_FIXTURES}. A fixture was added or removed without moving the pin — the one way a deleted fixture reports success." >&2
    return 1
  fi
  echo "self-test: OK (${checked}/${SELF_TEST_FIXTURES} fixtures)"
  return 0
}

main() {
  if [[ "${1:-}" == "--self-test" ]]; then
    self_test
    exit $?
  fi
  if [[ $# -gt 0 ]]; then
    echo "usage: $(basename "$0") [--self-test]" >&2
    exit 2
  fi

  [[ -d "${REPO_ROOT}/${IT_REL}" ]] || {
    echo "ERROR: ${IT_REL} not found" >&2; exit 2;
  }
  [[ -f "${REPO_ROOT}/${HELPER_REL}" ]] || {
    echo "ERROR: ${HELPER_REL} not found — the sanctioned publish-before-apply" \
         "helper is missing; restore it or update this guard" >&2
    exit 2
  }
  [[ -d "${REPO_ROOT}/${SOAK_REL}/src" ]] || {
    echo "ERROR: ${SOAK_REL}/src not found — the rig is the second root this" \
         "guard owns; restore it or update this guard" >&2
    exit 2
  }

  FAILED=0
  log "Scanning ${IT_REL}, ${SOAK_REL} and the product for commits resolved past the runtime ..."
  run_all "${REPO_ROOT}"
  if (( FAILED )); then
    exit 1
  fi
  log "OK: every founded circle in the harnesses goes through the delivering helper, no harness resolves a commit, every commit the rig makes goes through the app's *_driven entries, and the product opens no door past MDK's runtime but the listed ones."
}

main "$@"
