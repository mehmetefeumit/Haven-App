#!/usr/bin/env bash
# CI guard: the engine's convergence advance is made in one place, past no
# removal set aside unmade, and only by a plane that owes it.
#
# ## Why this exists
#
# An advance settles a circle's convergence AND makes what the circle has
# queued: a member's eviction that came due, a change the user asked for. MDK's
# runtime records each commit it makes before a relay is asked, and Haven's
# transport asks the hold's mode at every send
# (`haven-core/src/relay/runtime_transport.rs`), so neither is this guard's.
# What a call site can still get wrong is to advance
#   - a circle that owes a removal the user asked for and no relay was sent:
#     a peer's commit applied there would bring its members back;
#   - outside the wrapper that folds what the advance produced, so that a
#     location, a departure or a note is lost;
#   - from a plane nobody reviewed.
#
# ## What it enforces, in the shipped Rust of the three source trees
# (scripts/ci/lib/rust_view.sh: test items, comments and literals left out)
#
#   1. The word `advance_convergence`, with any ending, is written once: the
#      runtime's `advance_convergence_with_publication_progress_and_yield(` in
#      `Receive::advance` (nostr/mls/host.rs). Every spelling counts — a method
#      call, a path-qualified one, the function taken as a value.
#   2. `Receive::advance` returns `NotMade::RemovalUnsent`, on what
#      `owed_removal(` answered, before it makes that call; and it is
#      `pub(super)`, so no plane can reach it past (3).
#   3. In nostr/mls, `advance` is called only by `ReceiveState::advance_once`,
#      which folds the effects, and `advance_once` only by
#      `ReceiveState::advance`.
#   4. Everywhere else, `advance` is called only from the functions listed in
#      PLANE_CALLERS, and each of them still calls it.
#
# Pure-grep gate (no Rust toolchain), part of the shared repo-guards job.
#
# Usage:
#   check_advance_convergence_sites.sh            # check the repo
#   check_advance_convergence_sites.sh --self-test
#
# Exit codes: 0 pass; 1 violation; 2 misuse, or a tree this guard cannot read.

set -Eeuo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly HERE
# shellcheck source=scripts/ci/lib/rust_view.sh
. "${HERE}/lib/rust_view.sh"

SCRIPT_NAME="check_advance_convergence_sites"
REPO_ROOT="$(cd "${HERE}/../.." && pwd)"
readonly SOURCE_DIRS=("haven-core/src" "haven/rust_builder/src" "tooling/soak/src")
readonly HOST="haven-core/src/nostr/mls/host.rs"
readonly RECEIVE="haven-core/src/nostr/mls/receive.rs"
readonly ENGINE_CALL="advance_convergence_with_publication_progress_and_yield("
# `Publishing::advance` (fanout.rs) wraps the plane's; its callers are in the
# same file and are listed with it.
readonly PLANE_CALLERS=(
  "haven-core/src/relay/catchup.rs:drain_convergence"
  "haven-core/src/relay/catchup.rs:drive_circles"
  "haven-core/src/relay/fanout.rs:advance"
  "haven-core/src/relay/fanout.rs:advance_leave"
  "haven-core/src/relay/fanout.rs:ingest_for_poll"
  "haven-core/src/relay/fanout.rs:make_as"
  "haven-core/src/relay/fanout.rs:reissue"
  "haven-core/src/relay/fanout.rs:resume"
  "haven-core/src/relay/fanout.rs:seal_location"
  "haven-core/src/relay/fanout.rs:settle"
  "haven-core/src/relay/live_sync/processor.rs:drain_convergence"
  "haven-core/src/relay/live_sync/processor.rs:drive_circles"
)
readonly SELF_TEST_FIXTURES=46

log() { printf '\033[1;34m[%s]\033[0m %s\n' "${SCRIPT_NAME}" "$*"; }
fail_msg() { printf '\033[1;31m[%s] FAIL:\033[0m %s\n' "${SCRIPT_NAME}" "$*" >&2; }

run_checks() { # run_checks <root>
  local root="$1" fail=0 view sites want f
  for f in "${HOST}" "${RECEIVE}"; do
    if [[ ! -f "${root}/${f}" ]]; then
      fail_msg "${f} is missing: a path this guard reads does not exist."
      return 2
    fi
  done
  view="$(rust_tree_view "${root}" "${SOURCE_DIRS[@]}")" || return 2

  sites="$(view_sites "${view}" 'advance_convergence')"
  if [[ "${sites}" != "${HOST}:advance" ]]; then
    fail_msg "[1] \`advance_convergence…\` is written at [${sites//$'\n'/; }], expected exactly \
once, in \`Receive::advance\` (${HOST})."
    fail=1
  elif ! grep -qF ".${ENGINE_CALL}" <<<"${view}"; then
    fail_msg "[1] \`Receive::advance\` no longer calls \`.${ENGINE_CALL}\`."
    fail=1
  fi

  if ! awk -F'\t' -v f="${HOST}" '
      $1 == f && $3 == "advance" {
        if ($4 ~ /pub\(super\) async fn advance\(/) scoped = 1
        if ($4 ~ /if owed_removal\(/) asked = 1
        if (asked && $4 ~ /return Err\(NotMade::RemovalUnsent\)/) refused = 1
        if ($4 ~ /advance_convergence/) { ok = scoped && refused; exit }
      }
      END { exit !ok }' <<<"${view}"; then
    fail_msg "[2] \`Receive::advance\` is not \`pub(super)\`, or does not return \
\`NotMade::RemovalUnsent\` on \`owed_removal(\` before it advances: a peer's commit applied \
to a circle that owes a removal brings back whom the user removed."
    fail=1
  fi

  sites="$(view_sites "$(grep '^haven-core/src/nostr/mls/' <<<"${view}")" \
    '([.]|::)advance([^A-Za-z0-9_]|$)')"
  if [[ "${sites}" != "${RECEIVE}:advance_once" ]]; then
    fail_msg "[3] in nostr/mls, \`advance\` is called from [${sites//$'\n'/; }], expected only \
\`ReceiveState::advance_once\`, which folds what the advance produced."
    fail=1
  fi
  sites="$(view_sites "${view}" '([.]|::)advance_once([^A-Za-z0-9_]|$)' | sort -u)"
  if [[ "${sites}" != "${RECEIVE}:advance" ]]; then
    fail_msg "[3] \`advance_once\` is called from [${sites//$'\n'/; }], expected only \
\`ReceiveState::advance\`."
    fail=1
  fi

  sites="$(view_sites "$(grep -v '^haven-core/src/nostr/mls/' <<<"${view}")" \
    '([.]|::)advance([^A-Za-z0-9_]|$)' | sort -u)"
  want="$(printf '%s\n' "${PLANE_CALLERS[@]}" | sort)"
  if [[ "${sites}" != "${want}" ]]; then
    fail_msg "[4] \`advance\` is called from a function not reviewed (>), or a listed one no \
longer calls it (<):"
    diff <(printf '%s\n' "${want}") <(printf '%s\n' "${sites}") | grep '^[<>]' >&2 || true
    fail=1
  fi

  (( fail == 0 )) || return 1
  log "OK: the engine is advanced in one place, past no unmade removal, from ${#PLANE_CALLERS[@]} reviewed functions."
}

self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
  _verdict() { # _verdict <label> <want> <got>
    checked=$((checked + 1))
    if [[ "$2" == "$3" ]]; then
      printf '  \033[1;32mPASS\033[0m %s\n' "$1"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want [%s], got [%s])\n' "$1" "$2" "$3" >&2
      fails=1
    fi
  }

  local host='impl Receive<'"'"'_> {
    pub(super) async fn advance(&mut self, group: &GroupId) -> R {
        if owed_removal(&*self.rt, group).map_or(true, |owed| owed.is_some()) {
            return Err(NotMade::RemovalUnsent);
        }
        self.rt
            .advance_convergence_with_publication_progress_and_yield(
                group,
            )
            .await
    }
}'
  local receive='impl ReceiveState {
    pub async fn advance(&self, rx: &mut Receive<'"'"'_>) -> R {
        let mut all = self.advance_once(rx).await?;
        for _ in 1..N { self.advance_once(rx).await; }
        all
    }
    async fn advance_once(&self, rx: &mut Receive<'"'"'_>) -> R {
        let advanced = rx.advance(group).await?;
        self.fold(&advanced);
    }
}'
  # _case <label> <rc[:marker]> <host> <receive> [extra file] [extra text]
  _case() {
    local label="$1" want="${2%%:*}" marker="" got=0 t f out
    [[ "$2" == *:* ]] && marker="${2#*:}"
    t="${tmp}/case${checked}"
    mkdir -p "${t}/haven-core/src/nostr/mls" "${t}/haven-core/src/relay/live_sync"
    [[ -z "$3" ]] || printf '%s\n' "$3" >"${t}/${HOST}"
    printf '%s\n' "$4" >"${t}/${RECEIVE}"
    for f in "${PLANE_CALLERS[@]}"; do
      [[ "${f}" == "${UNCALLED:-}" ]] && continue
      printf 'async fn %s() {\n    state.advance(rx).await;\n}\n' "${f##*:}" >>"${t}/${f%%:*}"
    done
    [[ -z "${5:-}" ]] || printf '%s\n' "$6" >>"${t}/$5"
    out="$(run_checks "${t}" 2>&1)" || got=$?
    [[ -z "${marker}" || "${out}" == *"${marker}"* ]] || got="${got} without ${marker}"
    _verdict "${label}" "${want}" "${got}"
  }
  local other="haven-core/src/circle/manager.rs" catchup="haven-core/src/relay/catchup.rs"
  mkdir -p "${tmp}/none"
  echo "${SCRIPT_NAME}.sh --self-test"
  _case "the reviewed sites pass" 0 "${host}" "${receive}"
  _case "a missing host.rs cannot be judged" 2 "" "${receive}"
  _case "a second engine advance FAILS" "1:[1]" "${host}" "${receive}" "${catchup}" \
    'async fn sweep() { rt.advance_convergence_with_publication_progress_and_yield(g).await }'
  _case "a second one beside the first FAILS" "1:[1]" \
    "${host/            .await/            .await; self.rt.advance_convergence(group).await}" "${receive}"
  _case "a path-qualified engine advance FAILS" "1:[1]" "${host}" "${receive}" "${catchup}" \
    'async fn sweep() { AccountDeviceSession::advance_convergence(&mut s, g).await }'
  _case "the engine advance taken as a value FAILS" "1:[1]" "${host}" "${receive}" "${catchup}" \
    'fn step() { let step = Runtime::advance_convergence_inputs; }'
  _case "another ending in the one place FAILS" "1:[1]" \
    "${host/advance_convergence_with_publication_progress_and_yield/advance_convergence}" "${receive}"
  _case "a comment, a string and a test naming it pass" 0 "${host}" "${receive}" "${catchup}" \
    '// rt.advance_convergence(g) is host.rs alone.
fn note() { let s = "rt.advance_convergence(g)"; }
#[cfg(test)]
mod tests {
    async fn t() { rt.advance_convergence(g).await; rx.advance(g).await }
}'
  _case "no removal asked after FAILS" "1:[2]" \
    "${host/if owed_removal(&\*self.rt, group).map_or(true, |owed| owed.is_some())/if false}" "${receive}"
  _case "an owed removal that does not refuse FAILS" "1:[2]" \
    "${host/return Err(NotMade::RemovalUnsent);/note(owed);}" "${receive}"
  _case "a removal asked after only once advanced FAILS" "1:[2]" \
    'impl Receive<'"'"'_> {
    pub(super) async fn advance(&mut self, group: &GroupId) -> R {
        let done = self.rt.advance_convergence_with_publication_progress_and_yield(group).await;
        if owed_removal(&*self.rt, group).is_some() {
            return Err(NotMade::RemovalUnsent);
        }
        done
    }
}' "${receive}"
  _case "an advance any module can reach FAILS" "1:[2]" "${host/pub(super)/pub}" "${receive}"
  _case "a second caller in nostr/mls FAILS" "1:[3]" "${host}" "${receive}" \
    "haven-core/src/nostr/mls/changes.rs" 'async fn make() { rx.advance(g).await; }'
  _case "a step reached past the budgeted advance FAILS" "1:[3]" "${host}" "${receive}" \
    "${catchup}" 'async fn drive_circles() { state.advance_once(rx).await; state.advance(rx); }'
  _case "a plane nobody reviewed FAILS" "1:[4]" "${host}" "${receive}" \
    "haven-core/src/relay/live_sync/session.rs" 'async fn wake() { state.advance(rx).await; }'
  _case "a new function of a reviewed file FAILS" "1:[4]" "${host}" "${receive}" "${catchup}" \
    'async fn tick() { state.advance(rx).await; }'
  _case "a path-qualified call from a new place FAILS" "1:[4]" "${host}" "${receive}" "${catchup}" \
    'async fn tick() { ReceiveState::advance(&state, rx).await; }'
  UNCALLED="${PLANE_CALLERS[4]}" \
    _case "a listed function that no longer advances FAILS" "1:[4]" "${host}" "${receive}"
  local shape text
  for shape in "${SHIPPED_SHAPES[@]}"; do
    text="${shape#*|}"
    _case "an advance ${shape%%|*} FAILS" "1:[4]" "${host}" "${receive}" "${catchup}" "${text//@/"state.advance(rx)"}"
  done
  for shape in "${NO_CODE_SHAPES[@]}"; do
    text="${shape#*|}"
    _case "an advance ${shape%%|*} passes" 0 "${host}" "${receive}" "${catchup}" "${text//@/"state.advance(rx)"}"
  done
  # The view: each source, and how many calls a guard must see in it.
  _view() { # _view <label> <want count or rc:2> <source> [root text]
    local t="${tmp}/view${checked}" got view rc=0
    mkdir -p "${t}/src"
    printf '%s\n' "$3" >"${t}/src/x.rs"
    [[ -z "${4:-}" ]] || printf '%s\n' "$4" >"${t}/src/mod.rs"
    view="$(rust_tree_view "${t}" src 2>/dev/null)" || rc=$?
    if (( rc )); then got="rc:${rc}"; else got="$(view_sites "${view}" '[.]go[(]' | grep -c . || true)"; fi
    _verdict "view: $1" "$2" "${got}"
  }
  _view "two calls on one line are two" 2 'fn a() { x.go(); x.go(); }'
  _view "a test-utils function is left out, what follows is not" 1 \
    '#[cfg(any(test, feature = "test-utils"))]
pub fn seam(
    a: A,
) -> R {
    a.go()
}
fn a() { x.go(); }'
  _view "an item on its attribute's own line is the item" 1 \
    '#[cfg(test)] use y::Z;
fn a() { x.go(); }'
  _view "a gated one-line function ends on its line" 1 \
    '#[cfg(test)]
fn t() { x.go(); }
fn a() { x.go(); }'
  _view "a gated last field ends at its struct's brace" 1 \
    'struct S {
    #[cfg(test)]
    t: u8
}
fn a() { x.go(); }'
  _view "a gated statement is left out alone" 1 \
    'fn a() {
    #[cfg(test)]
    x.go();
    x.go();
}'
  _view "a brace in a literal moves nothing" 1 \
    '#[cfg(test)]
mod tests {
    const A: &str = "}";
    fn t() { x.go(); }
}
fn a() { x.go(); }'
  _view "a file declared for tests alone is left out" 0 'fn a() { x.go(); }' \
    '#[cfg(test)]
mod x;'
  _view "a file declared for every build is not" 1 'fn a() { x.go(); }' 'mod x;'
  _view "another cfg leaves an item in" 1 \
    '#[cfg(not(test))]
fn a() { x.go(); }'
  _view "a file declared for tests on the attribute's line is left out alone" 1 \
    'fn a() { x.go(); }' '#[cfg(test)] mod t;
mod x;'
  _view "a brace left open cannot be judged" rc:2 'fn a() { x.go();'
  _view "a comment left open cannot be judged" rc:2 'fn a() { x.go(); }
/* why'
  local rc=0
  rust_tree_view "${tmp}/none" src >/dev/null 2>&1 || rc=$?
  _verdict "view: a tree with no Rust cannot be judged" 2 "${rc}"

  if (( fails )); then echo "self-test: FAILED" >&2; return 1; fi
  if (( checked != SELF_TEST_FIXTURES )); then
    echo "self-test: ran ${checked} fixture(s), expected exactly ${SELF_TEST_FIXTURES}." >&2
    return 1
  fi
  log "OK: self-test passed (${checked} fixtures)."
}

case "${1:-}" in
  --self-test) self_test ;;
  '') run_checks "${REPO_ROOT}" ;;
  *) echo "usage: $(basename "$0") [--self-test]" >&2; exit 2 ;;
esac
