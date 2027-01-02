#!/usr/bin/env bash
# CI guard: a self-update is made only to discharge what MDK recorded at a join
# or because the user asked for the repair, and never periodically
# (`INV-E-NO-PERIODIC-REKEY`).
#
# ## Why this exists
#
# A self-update rotates this device's leaf and moves the circle's epoch. MDK's
# runtime authors it, in a maintenance pass, from an obligation: one it writes
# itself at every join, one `schedule_manual_self_update` writes, and a
# periodic one it would write for every circle under
# `PeriodicMaintenancePolicy::EnabledForNewGroups`. Haven decides who writes
# the second, that the third is never written, and who runs a pass. It also
# builds one self-update that no relay is ever sent: the one it stages and
# rolls back to abandon a removal the user dismissed.
#
# ## What it enforces, in the shipped Rust of the three source trees
# (scripts/ci/lib/rust_view.sh: test items, comments and literals left out)
#
#   1. `SendIntent::SelfUpdate` is built once, in `abandon_staged_removal`
#      (nostr/mls/host.rs), which rolls the staged one back and deletes one MDK
#      queued instead. A pattern (`{ .. }`, a `|` or `=>` arm, a `matches!`) is
#      not a construction.
#   2. `schedule_manual_self_update` is named once, in `repair_epoch_rotation`
#      (circle/manager.rs), after `rotation_decision(` was asked and its `Skip`
#      returned.
#   3. MDK's pass is asked for only as `run_due_maintenance_holding`, by the
#      drive guard's method of that name (host.rs), which only `run_spaced`
#      (nostr/mls/maintenance.rs) calls; and `run_spaced` only from the two
#      entries of (8), so every pass holds the circles not caught up.
#   4. The periodic policy is set once, to `Disabled`, in `build_runtime`
#      (nostr/mls/open.rs); `EnabledForNewGroups` and the store's own
#      `put_periodic_maintenance_policy` appear nowhere.
#   5. `pause_maintenance`, `resume_maintenance`, every write of an obligation
#      by hand (`put_maintenance_obligation`, `put_group_maintenance`,
#      `post_join_eose_updates`) and `mark_post_join_subscription_installed`,
#      which lets a joiner's self-update go ahead on a timeout with catch-up
#      unfinished, appear nowhere.
#   6. `mark_post_join_eose`, which starts the clock of a joiner's self-update,
#      is named once, in `start_post_join_grace`, which only `run_maintenance`
#      calls and which reads `caught_up` first.
#   7. `repair_epoch_rotation` is called once, in the bridge's
#      `repair_rotation_driven`: no wake, plane or tick asks for a rotation.
#   8. `run_maintenance` and `run_due_maintenance` are called only from the
#      functions listed in PASS_CALLERS, and each of them still calls one.
#      The soak rig's post-join settle is one of them; it never ships.
#   9. None of the functions above arms a timer, a task or a sleep.
#
# Pure-grep gate (no Rust toolchain), part of the shared repo-guards job.
#
# Usage:
#   check_self_update_sites.sh            # check the repo
#   check_self_update_sites.sh --self-test
#
# Exit codes: 0 pass; 1 violation; 2 misuse, or a tree this guard cannot read.

set -Eeuo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly HERE
# shellcheck source=scripts/ci/lib/rust_view.sh
. "${HERE}/lib/rust_view.sh"

SCRIPT_NAME="check_self_update_sites"
REPO_ROOT="$(cd "${HERE}/../.." && pwd)"
readonly SOURCE_DIRS=("haven-core/src" "haven/rust_builder/src" "tooling/soak/src")
readonly HOST="haven-core/src/nostr/mls/host.rs"
readonly MAINTENANCE="haven-core/src/nostr/mls/maintenance.rs"
readonly OPEN="haven-core/src/nostr/mls/open.rs"
readonly CIRCLE="haven-core/src/circle/manager.rs"
readonly BRIDGE="haven/rust_builder/src/api.rs"
readonly REQUIRED=("${HOST}" "${MAINTENANCE}" "${OPEN}" "${CIRCLE}" "${BRIDGE}")
readonly PASS_CALLERS=(
  "haven-core/src/circle/manager.rs:maintain_key_package"
  "haven-core/src/relay/catchup.rs:drive_circles"
  "haven-core/src/relay/fanout.rs:resume"
  "haven-core/src/relay/live_sync/processor.rs:burst_maintenance"
  "haven-core/src/relay/live_sync/processor.rs:drive_due"
  "tooling/soak/src/rig/circle.rs:maintain"
)
readonly UNTIMED=(
  "${HOST}:abandon_staged_removal" "${HOST}:run_due_maintenance_holding"
  "${MAINTENANCE}:run_maintenance" "${MAINTENANCE}:run_due_maintenance"
  "${MAINTENANCE}:run_spaced" "${MAINTENANCE}:start_post_join_grace"
  "${CIRCLE}:repair_epoch_rotation" "${BRIDGE}:repair_rotation_driven"
)
readonly SELF_TEST_FIXTURES=43

log() { printf '\033[1;34m[%s]\033[0m %s\n' "${SCRIPT_NAME}" "$*"; }
fail_msg() { printf '\033[1;31m[%s] FAIL:\033[0m %s\n' "${SCRIPT_NAME}" "$*" >&2; }

# A name as a word, in any spelling: called, path-qualified or taken as a value.
word() { printf '(^|[^A-Za-z0-9_])%s([^A-Za-z0-9_]|$)' "$1"; }

run_checks() { # run_checks <root>
  local root="$1" fail=0 view rel
  for rel in "${REQUIRED[@]}"; do
    if [[ ! -f "${root}/${rel}" ]]; then
      fail_msg "${rel} is missing: a path this guard reads does not exist."
      return 2
    fi
  done
  view="$(rust_tree_view "${root}" "${SOURCE_DIRS[@]}")" || return 2

  # _only <rule> <name> <expected sites, one a line> : the name is written at
  # exactly those sites, each as often as it is listed.
  _only() {
    local got
    got="$(view_sites "${view}" "$(word "$2")" | sort)"
    [[ "${got}" == "$(sort <<<"$3")" ]] && return 0
    fail_msg "[$1] \`$2\` is written at [${got//$'\n'/; }], expected [${3//$'\n'/; }]."
    fail=1
  }
  # _in_order <rule> <file:fn> <what it means> <regex>... : each on a later or
  # the same line of that function than the one before.
  _in_order() {
    local rule="$1" site="$2" means="$3" body re at=0 next
    shift 3
    body="$(awk -F'\t' -v s="${site}" '$1 ":" $3 == s { print $4 }' <<<"${view}")"
    for re in "$@"; do
      next="$(awk -v at="${at}" -v re="${re}" 'NR >= at && $0 ~ re { print NR; exit }' <<<"${body}")"
      if [[ -z "${next}" ]]; then
        fail_msg "[${rule}] ${site} does not ${means}."
        fail=1
        return 0
      fi
      at="${next}"
    done
  }

  local built
  built="$(awk -F'\t' '
    $4 ~ /SendIntent::SelfUpdate/ && $4 !~ /[.][.]/ && $4 !~ /^[[:space:]]*[|]/ \
      && $4 !~ /=>/ && $4 !~ /matches!/ { print $1 ":" $3 }' <<<"${view}")"
  if [[ "${built}" != "${HOST}:abandon_staged_removal" ]]; then
    fail_msg "[1] \`SendIntent::SelfUpdate\` is built at [${built//$'\n'/; }], expected exactly \
once, in \`abandon_staged_removal\`."
    fail=1
  fi
  _in_order 1 "${HOST}:abandon_staged_removal" "roll back the self-update it stages" \
    'SendIntent::SelfUpdate' 'rollback_prepared_session_commit[(]'
  _in_order 1 "${HOST}:abandon_staged_removal" "delete the self-update MDK queued instead" \
    'SendIntent::SelfUpdate' 'PreparedSessionSend::Queued' 'delete_queued_outbound_intent[(]'

  _only 2 schedule_manual_self_update "${CIRCLE}:repair_epoch_rotation"
  _in_order 2 "${CIRCLE}:repair_epoch_rotation" "return on a rotation decided against before it schedules one" \
    '= rotation_decision[(]' 'if let RotationDecision::Skip' 'return Ok[(]' 'schedule_manual_self_update[(]'

  _only 3 run_due_maintenance_holding "${HOST}:run_due_maintenance_holding
${MAINTENANCE}:run_spaced"
  _only 3 run_spaced "${MAINTENANCE}:run_due_maintenance
${MAINTENANCE}:run_maintenance"

  _only 4 set_periodic_maintenance_policy "${OPEN}:build_runtime"
  _in_order 4 "${OPEN}:build_runtime" "turn periodic maintenance off" \
    'set_periodic_maintenance_policy[(]PeriodicMaintenancePolicy::Disabled[)]'
  local name
  for name in EnabledForNewGroups put_periodic_maintenance_policy; do _only 4 "${name}" ""; done
  for name in pause_maintenance resume_maintenance put_maintenance_obligation \
    put_group_maintenance post_join_eose_updates mark_post_join_subscription_installed; do
    _only 5 "${name}" ""
  done

  _only 6 mark_post_join_eose "${MAINTENANCE}:start_post_join_grace"
  _only 6 start_post_join_grace "${MAINTENANCE}:run_maintenance"
  _in_order 6 "${MAINTENANCE}:start_post_join_grace" "keep to the circles caught up with" \
    'caught_up[.]contains[(]' 'mark_post_join_eose[(]'

  _only 7 repair_epoch_rotation "${BRIDGE}:repair_rotation_driven"

  _only 8 'run(_due)?_maintenance' "$(printf '%s\n' "${PASS_CALLERS[@]}")"

  local site
  for site in "${UNTIMED[@]}"; do
    if awk -F'\t' -v s="${site}" '$1 ":" $3 == s && $4 ~ /tokio::time|spawn|interval|sleep/ { found = 1 }
        END { exit !found }' <<<"${view}"; then
      fail_msg "[9] ${site} arms a timer, a task or a sleep."
      fail=1
    fi
  done

  (( fail == 0 )) || return 1
  log "OK: a self-update is asked for by the repair alone, periodic maintenance is off, and a pass runs from ${#PASS_CALLERS[@]} reviewed functions."
}

self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
  local host maintenance open circle bridge
  host='impl Receive<'"'"'_> {
    async fn abandon_staged_removal(&mut self, group: &GroupId) {
        let staged = self.rt.confirm_commit_without_publish_with_audit_context(
            SendIntent::SelfUpdate {
                group_id: group.clone(),
            },
        );
        match staged {
            Ok(PreparedSessionSend::Commit(commit)) => {
                self.rt.rollback_prepared_session_commit(commit)
            }
            Ok(PreparedSessionSend::Queued(mut effects)) => {
                store.delete_queued_outbound_intent(&queued.intent_id)
            }
        }
    }
    fn group_of(intent: &SendIntent) -> &GroupId {
        match intent {
            SendIntent::Leave { group_id }
            | SendIntent::SelfUpdate { group_id }
            | SendIntent::EnableDisbanding { group_id } => group_id,
        }
    }
    pub(super) async fn run_due_maintenance_holding(&mut self, held: &[GroupId]) {
        self.0.rt.run_due_maintenance_holding(held).await
    }
}'
  maintenance='impl Drive<'"'"'_> {
    pub async fn run_maintenance(&mut self) {
        self.start_post_join_grace(&groups);
        self.run_spaced(spaced).await
    }
    pub async fn run_due_maintenance(&mut self) {
        self.run_spaced(spaced).await
    }
    async fn run_spaced(&mut self, spaced: Spaced) {
        self.run_due_maintenance_holding(&held).await
    }
    fn start_post_join_grace(&mut self, groups: &[GroupId]) {
        let due = groups.iter().filter(|group| caught_up.contains(*group));
        for group in due {
            rt.mark_post_join_eose(&group);
        }
    }
}'
  open='fn build_runtime() {
    runtime
        .set_periodic_maintenance_policy(PeriodicMaintenancePolicy::Disabled)
}'
  circle='impl CircleManager {
    pub async fn repair_epoch_rotation(&self, group: &GroupId) {
        let decision = rotation_decision(&inputs);
        if let RotationDecision::Skip(reason) = decision {
            return Ok(RepairOutcome::Skipped(reason));
        }
        d.local(Some(group), |rt| rt.schedule_manual_self_update(group));
    }
}'
  bridge='impl RelayManagerFfi {
    pub async fn repair_rotation_driven(&self) {
        circle.inner.repair_epoch_rotation(&group, now);
    }
}'
  local -A at=([host]="${HOST}" [maintenance]="${MAINTENANCE}" [open]="${OPEN}" [circle]="${CIRCLE}" [bridge]="${BRIDGE}")
  # _case <label> <rc[:marker]> [<part or file> <old> <new>] : the reviewed
  # shape, with <old> replaced in one part, or <new> appended to it when <old>
  # is empty. WITHOUT names a file, UNCALLED a pass caller, to leave out.
  _case() {
    local label="$1" want="${2%%:*}" marker="" got=0 root f part text file out
    [[ "$2" == *:* ]] && marker="${2#*:}"
    root="${tmp}/${checked}"
    mkdir -p "${root}/haven-core/src/nostr/mls" "${root}/haven-core/src/circle" \
      "${root}/haven-core/src/relay/live_sync" "${root}/haven/rust_builder/src" \
      "${root}/tooling/soak/src/rig"
    for part in host maintenance open circle bridge; do
      [[ "${at[${part}]}" == "${WITHOUT:-}" ]] && continue
      printf '%s\n' "${!part}" >"${root}/${at[${part}]}"
    done
    for f in "${PASS_CALLERS[@]}"; do
      [[ "${f}" == "${UNCALLED:-}" ]] && continue
      printf 'async fn %s() {\n    drive.run_maintenance(state).await;\n}\n' "${f##*:}" >>"${root}/${f%%:*}"
    done
    if (( $# > 2 )); then
      file="${root}/${at[$3]:-$3}"
      if [[ -z "$4" ]]; then
        printf '%s\n' "$5" >>"${file}"
      else
        text="$(cat "${file}")"
        [[ "${text}" == *"$4"* ]] || { echo "self-test: '${label}' replaces nothing" >&2; fails=1; }
        printf '%s\n' "${text/"$4"/"$5"}" >"${file}"
      fi
    fi
    out="$(run_checks "${root}" 2>&1)" || got=$?
    checked=$((checked + 1))
    if [[ "${got}" == "${want}" && ( -z "${marker}" || "${out}" == *"${marker}"* ) ]]; then
      printf '  \033[1;32mPASS\033[0m %s (rc=%d)\n' "${label}" "${got}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want %s, got rc=%d)\n' "${label}" "$2" "${got}" >&2
      fails=1
    fi
  }
  echo "${SCRIPT_NAME}.sh --self-test"
  local processor="haven-core/src/relay/live_sync/processor.rs"
  _case "the reviewed shape passes" 0
  WITHOUT="${HOST}" _case "a missing host.rs cannot be judged" 2
  _case "a test that builds and repairs passes" 0 circle "" '#[cfg(test)]
mod tests {
    async fn t() {
        drive.send(SendIntent::SelfUpdate { group_id }).await;
        manager.repair_epoch_rotation(&g, 0).await;
    }
}'
  _case "a match on a queued one passes" 0 maintenance "" \
    'fn queued() -> bool { matches!(q.intent, SendIntent::SelfUpdate { .. }) }'
  _case "a second construction FAILS" "1:[1]" "${processor}" "" \
    'fn tick() { d.send(SendIntent::SelfUpdate { group_id: g }); }'
  _case "an abandon that does not roll back FAILS" "1:[1]" host \
    'self.rt.rollback_prepared_session_commit(commit)' 'Ok(commit)'
  _case "an abandon that keeps a queued one FAILS" "1:[1]" host \
    'store.delete_queued_outbound_intent(&queued.intent_id)' 'Ok(queued)'
  _case "a rotation scheduled elsewhere FAILS" "1:[2]" "${processor}" "" \
    'fn tick() { rt.schedule_manual_self_update(g); }'
  _case "a rotation scheduled undecided FAILS" "1:[2]" circle \
    'let decision = rotation_decision(&inputs);' 'let decision = RotationDecision::Rotate;'
  _case "a rotation scheduled though skipped FAILS" "1:[2]" circle \
    'return Ok(RepairOutcome::Skipped(reason));' 'note(reason);'
  _case "a pass asked of the runtime elsewhere FAILS" "1:[3]" "${processor}" "" \
    'fn tick() { rt.run_due_maintenance_holding(&[]); }'
  _case "a pass past the spacing FAILS" "1:[3]" "${processor}" "" \
    'fn tick() { drive.run_spaced(all); }'
  _case "periodic maintenance on FAILS" "1:[4]" open \
    'PeriodicMaintenancePolicy::Disabled' 'PeriodicMaintenancePolicy::EnabledForNewGroups'
  _case "a policy set again FAILS" "1:[4]" circle "" \
    'fn arm() { rt.set_periodic_maintenance_policy(p); }'
  _case "a policy written to the store FAILS" "1:[4]" circle "" \
    'fn arm() { store.put_periodic_maintenance_policy(p); }'
  _case "maintenance paused FAILS" "1:[5]" "${processor}" "" 'fn pause() { rt.pause_maintenance(); }'
  _case "maintenance resumed FAILS" "1:[5]" "${processor}" "" 'fn wake() { rt.resume_maintenance(); }'
  _case "an obligation written by hand FAILS" "1:[5]" circle "" \
    'fn arm() { store.put_maintenance_obligation(&o); }'
  _case "a group's maintenance written by hand FAILS" "1:[5]" circle "" \
    'fn arm() { s.put_group_maintenance(&o); }'
  _case "a grace prepared by hand FAILS" "1:[5]" circle "" \
    'fn arm() { rt.post_join_eose_updates(g); }'
  _case "a catch-up given up on a timer FAILS" "1:[5]" circle "" \
    'fn arm() { rt.mark_post_join_subscription_installed(g); }'
  _case "a grace started elsewhere FAILS" "1:[6]" "${processor}" "" \
    'fn eose() { rt.mark_post_join_eose(g); }'
  _case "a grace started for a circle not caught up FAILS" "1:[6]" maintenance \
    '.filter(|group| caught_up.contains(*group))' ''
  _case "a tick asking for the repair FAILS" "1:[7]" "${processor}" "" \
    'fn tick() { for g in groups { circle.repair_epoch_rotation(g, now); } }'
  _case "a second repair in the bridge FAILS" "1:[7]" bridge "" \
    'fn rotate_all() { CircleManager::repair_epoch_rotation(&c, g, now); }'
  _case "a pass from a function not reviewed FAILS" "1:[8]" "${processor}" "" \
    'fn tick() { drive.run_due_maintenance(state); }'
  UNCALLED="${PASS_CALLERS[2]}" _case "a listed caller that runs no pass FAILS" "1:[8]"
  _case "a timer in the repair FAILS" "1:[9]" circle \
    'let decision =' 'tokio::time::sleep(day).await; let decision ='
  local shape text
  for shape in "${SHIPPED_SHAPES[@]}"; do
    text="${shape#*|}"
    _case "a repair ${shape%%|*} FAILS" "1:[7]" circle "" "${text//@/"c.repair_epoch_rotation(g, 0)"}"
  done
  for shape in "${NO_CODE_SHAPES[@]}"; do
    text="${shape#*|}"
    _case "a repair ${shape%%|*} passes" 0 circle "" "${text//@/"c.repair_epoch_rotation(g, 0)"}"
  done
  _case "a string left open cannot be judged" 2 circle "" 'const A: &str = "{;'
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
