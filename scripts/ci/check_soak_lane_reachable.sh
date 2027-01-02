#!/usr/bin/env bash
#
# CI guard: the soak rig is REACHED BY A LANE, and the lane's numbers agree
# with the rig's own.
#
# ## Why this exists
#
# `check_soak_test_only.sh` is the negative half of the rig's boundary — it
# proves the rig cannot reach a shipped build. This is the positive half, and
# it answers the other question: does anything run it?
#
# That question has a recorded history in this repository.
# `docs/CI_HARDENING_BACKLOG.md` catalogues, under "the recurring failure
# mode", eleven instruments that were written, reviewed, green on their own
# `--self-test`, and executed nowhere. A soak rig is the most expensive
# possible instance of that shape: several thousand lines whose whole claim is
# "the invariants hold under a nemesis", proved by nothing but its own
# fixtures.
#
# ## The chain, and why each link is load-bearing
#
#   L1  ci.yml CALLS IT, with the `pr` profile, gated on `rust-tooling` only:
#       the caller of rust-check.yml's `tooling` group, whose soak-tooling job
#       writes the cache the lane reads — and that job's own `if:` must still
#       admit the group the caller passes. A reusable workflow nothing calls
#       runs on no commit.
#
#   L2  THE SLOT IS IN THE JOB NAME. A scheduler job that calls the lane under
#       a matrix must carry the matrix key in its own `name:`.
#       scripts/ci/file_soak_issue.sh finds each slot's job as `Soak Core
#       (<profile>, <slot>) / e2e_soak_core_<profile>`, every slot shares the
#       inner job id, and without the key no slot's job can be found, so every
#       slot is filed red.
#
#   L3  THE ARTIFACT IS SELF-TESTED. rust-check.yml runs the shipped binary's
#       `--self-test`. `cargo test` proves the code; the self-test proves the
#       artifact the lane launches, which is a different build with a different
#       profile.
#
#   L4  THE SCAN STANDS BETWEEN THE RUN AND THE UPLOAD. Every soak job — in
#       every `soak-*.yml`, the schedulers included — drives
#       through `run-soak-core.sh` under `run-with-deadline.sh`, and its
#       upload-artifact step comes after that drive. The runner is what gates:
#       it sources logscan-gate.sh and calls `logscan_gate`, so every capture
#       passes the key-material floor and the identifier scanner before the
#       workflow can publish any of it. A lane that uploaded first would
#       publish the leak its own scan was about to find. In a scheduler the
#       skip is STRUCTURAL, never by keyword: the job whose `uses:` is the
#       reusable (it delegates the drive, and the reusable is read job by job)
#       and the job ids in SCHEDULER_JOBS, each with its reason, are skipped;
#       every other scheduler job must drive through the gated runner like a
#       lane job. A keyword classifier would pass a job running
#       `scripts/run_soak_local.sh` — the rig, with no deadline, no gate and
#       no upload — because none of its words were on the list. In the
#       REUSABLE every job must still drive. The `soak-*.yml` count is pinned by equality
#       (three: the lane and its two schedulers), so a new scheduler is a
#       decision this guard sees rather than a file it silently reads.
#
#   L7  THE SCAN ALSO STANDS OUTSIDE THE DRIVE. L4 is not enough on its own,
#       and the reason is the reaper: `run-with-deadline.sh` bounds the drive
#       with `timeout`, which signals the whole PROCESS GROUP, so an
#       overrunning run dies between the rig and the scan INSIDE the runner —
#       while the upload step, gated on the job not being cancelled, publishes
#       the tree anyway. So every soak job also carries a scan step of its own,
#       before the upload, whose condition cannot be switched off by the very
#       outcome it exists for: it runs on `!cancelled()` (or `always()`) and
#       names no `steps.<the drive>.` outcome. A scan keyed on the drive's
#       success is skipped in exactly the case it was written for.
#
#   L5  THE PROFILES NEST. `pr` ⊆ `nightly` ⊆ `weekly` in the checked-in
#       profile TOMLs, over `(id, arm)` PAIRS, not scenario ids: `pr` runs one
#       S01 arm where `nightly` runs three, and an id-level check would pass a
#       `pr` arm the nightly never runs. A pair that is in `pr` but not in
#       `nightly` means
#       the nightly run proves LESS than the per-commit one, which is never
#       what anybody intends — and it is invisible in a diff that touches two
#       files. Also: no `tooling/e2e/expected_drive_skips.txt` row may name a
#       soak path; that file describes Dart drive hatches and a soak row there
#       would be an exemption nobody can act on.
#
#   L6  THE TOML AND THE WORKFLOW AGREE ON THE DEADLINE. The profile declares
#       an inner deadline and the workflow spells one as a literal. They are
#       two files, edited by two owners, and the failure when they disagree is
#       the quietest kind: a run reaped before the rig can finalise, reported
#       as an anonymous timeout. This tie belongs to a guard rather than to a
#       crate test — a Rust test parsing a workflow would split the workflow's
#       ownership.
#
#   L8  A SCHEDULER CALLS EACH SCHEDULED PROFILE. soak-nightly.yml calls the
#       lane with `profile: nightly` and soak-weekly.yml with `profile:
#       weekly`, each from a job whose `needs:` reaches the job that runs
#       scripts/ci/soak_seed.sh and whose `seed:` reads that job's output; its
#       matrix reads that job's `slot_list` (a static list would ignore the
#       `slots` input); it has a cron, off the `:00` minute, whose
#       (minute, hour) collides with no other `- cron:` in the tree — derived
#       from the tree, so no ledger copy lives here to go stale; its
#       concurrency is non-cancelling (a cancelled soak is evidence-free);
#       `contents: read` is granted to the seed job AND the caller (under a
#       file-level `permissions: {}` both run actions/checkout, the caller
#       through the reusable); and the lane's artifact name for that profile
#       carries `inputs.slot` (one run, four slots, one name = three 409s; and
#       file_soak_issue.sh reads each slot's name from it).
#
#   L9  EVERY ARM THE RIG IS TO HAVE IS ACCOUNTED FOR. tooling/soak/arms.tsv
#       holds one row per arm; while any row says `unported` this check is red
#       BY DESIGN, in one finding that names the scenarios still to come. It is
#       also red when the table is gone or its row count is not the pin below;
#       when a `ported` row and the profiles disagree, in either direction; and
#       when a file src/scenarios/s*.rs has no row. Two rows that name one arm
#       are red as well: the second would hold the count while another arm is
#       gone. A scenario is held to its
#       source file and its `pub mod` line from its first `ported` row on, not
#       before: one whose rows are all `unported` is already the one finding,
#       whether its file is not written yet or is in the tree uncompiled. The
#       cells themselves are tests/budget.rs's, against the registry. `--arms`
#       runs this check alone, for the lane to ask before it builds anything.
#
# ## Absent crate
#
# L5 and L6 read `tooling/soak/profiles/`. While that directory is not in the
# tree they print that they are inert and return 0; L1–L4 and L7 are about the
# workflows and run regardless. The moment the profiles land, both enforce.
#
# The TOML may declare its deadline either way — `deadline = "6m"` or
# `deadline_secs = 360` — and both are compared in seconds, so the rig's own
# spelling is not this guard's to dictate.
#
# Pure grep/awk, no toolchain — belongs in repo-guards.yml.
#
# Usage:
#   bash scripts/ci/check_soak_lane_reachable.sh
#   bash scripts/ci/check_soak_lane_reachable.sh --arms       # L9 alone
#   bash scripts/ci/check_soak_lane_reachable.sh --self-test
#
# Exit codes:
#   0  the chain holds
#   1  a link is broken
#   2  the guard cannot see what it checks (missing workflow, unreadable regex,
#      self-test failure)

set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly REPO_ROOT
readonly SELF_NAME='check_soak_lane_reachable'

readonly CI_YML='.github/workflows/ci.yml'
readonly LANE_YML='.github/workflows/soak-core.yml'
readonly RUST_YML='.github/workflows/rust-check.yml'
readonly RUNNER_SH='tooling/e2e/ci/run-soak-core.sh'
readonly GATE_SH='tooling/e2e/ci/logscan-gate.sh'
readonly PROFILE_DIR='tooling/soak/profiles'
readonly DRIVE_SKIPS='tooling/e2e/expected_drive_skips.txt'
readonly NIGHTLY_YML='.github/workflows/soak-nightly.yml'
readonly WEEKLY_YML='.github/workflows/soak-weekly.yml'
readonly SEED_SH='scripts/ci/soak_seed.sh'
readonly ARMS_TSV='tooling/soak/arms.tsv'
readonly SCENARIO_DIR='tooling/soak/src/scenarios'
# Equality pin: an arm is added or dropped by a change that moves this line.
readonly ARM_ROWS=92
# C15: soak-core.yml + soak-nightly.yml + soak-weekly.yml.
readonly SOAK_WORKFLOWS=3
# Equality pin: a fixture added or removed without moving this line is a
# self-test that no longer says what it runs.
readonly SELF_TEST_FIXTURES=76
# The scheduler jobs L4/L7 skip by id, and why each has nothing to gate. Any
# other job in a scheduler either calls the reusable or drives the rig itself.
declare -A SCHEDULER_JOBS=(
  [prepare]='derives the per-slot seeds; runs no rig and uploads nothing'
  [file-issue]='composes an issue from downloaded verdicts through its own backstop scan; runs no rig and uploads nothing'
)

FAILED=0
BROKEN=0
fail()   { printf 'FAIL: %s\n' "$*" >&2; FAILED=1; }
broken() { printf 'BROKEN: %s\n' "$*" >&2; BROKEN=1; }
log()    { printf '[%s] %s\n' "${SELF_NAME}" "$*"; }

# Full-line comments dropped: a commented-out `uses:` is not a call, and a
# comment naming a step is not that step.
uncommented() { grep -vE '^[[:space:]]*#' "$1"; }

# `<job-id>\t<first-line>\t<last-line>` for every job in a workflow.
lane_jobs() { # lane_jobs <workflow>
  awk '
    /^[^[:space:]]/ { injobs = ($0 ~ /^jobs:[[:space:]]*$/); if (job != "") { print job "\t" start "\t" NR - 1; job = "" } next }
    !injobs { next }
    /^  [A-Za-z0-9_.-]+:[[:space:]]*$/ {
      if (job != "") print job "\t" start "\t" NR - 1
      job = $0; sub(/^  /, "", job); sub(/:[[:space:]]*$/, "", job)
      start = NR
      next
    }
    END { if (job != "") print job "\t" start "\t" NR }
  ' "$1"
}

# One job's lines, full-line comments dropped.
job_body() { # job_body <workflow> <first> <last>
  sed -n "$2,$3p" "$1" | grep -vE '^[[:space:]]*#' || true
}

# The first job id in <workflow> whose body matches the ERE <re>.
job_matching() { # job_matching <workflow> <re>
  local job first last
  while IFS=$'\t' read -r job first last; do
    [[ -n "${job}" ]] || continue
    if grep -qE -- "$2" <<<"$(job_body "$1" "${first}" "${last}")"; then
      printf '%s\n' "${job}"; return 0
    fi
  done < <(lane_jobs "$1")
  return 1
}

# The body of job <id> in <workflow>.
job_body_of() { # job_body_of <workflow> <id>
  local job first last
  while IFS=$'\t' read -r job first last; do
    [[ "${job}" == "$2" ]] && { job_body "$1" "${first}" "${last}"; return 0; }
  done < <(lane_jobs "$1")
  return 1
}

# The matrix key a job declares: the first key under `matrix:`.
matrix_key() { # matrix_key <job-body>
  awk '
    /^[[:space:]]*matrix:[[:space:]]*$/ { m = 1; next }
    m && /^[[:space:]]*[A-Za-z0-9_-]+:/ { k = $1; sub(/:$/, "", k); print k; exit }
  ' <<<"$1"
}

# Every soak-*.yml, sorted.
soak_workflows() { # soak_workflows <root>
  local f
  for f in "$1"/.github/workflows/soak-*.yml; do
    [[ -f "${f}" ]] && printf '%s\n' "${f#"$1/"}"
  done
}

# L1 — ci.yml calls the lane with the pr profile, gated on rust-tooling only.
check_ci_calls_the_lane() {
  local root="$1" f="${root}/${CI_YML}" body
  [[ -f "${f}" ]] || { broken "${CI_YML} not found."; return 2; }
  body="$(uncommented "${f}")"
  if ! grep -qF -- 'uses: ./.github/workflows/soak-core.yml' <<<"${body}"; then
    fail "${CI_YML} does not call ${LANE_YML}. A reusable workflow nothing calls runs on no commit; the whole rig would be green from its own fixtures and executed nowhere."
    return 1
  fi
  # The three lines that follow the call: `with:` then `profile: pr`.
  local ctx
  ctx="$(grep -A4 -F -- 'uses: ./.github/workflows/soak-core.yml' <<<"${body}")"
  if ! grep -qE '^[[:space:]]*profile:[[:space:]]*pr[[:space:]]*$' <<<"${ctx}"; then
    fail "${CI_YML} calls ${LANE_YML} without \`profile: pr\`. Every job in that workflow is gated on its profile input, so a call without one runs nothing at all — a green lane that executed no scenario."
    return 1
  fi
  local pre
  pre="$(grep -B4 -F -- 'uses: ./.github/workflows/soak-core.yml' <<<"${body}")"
  if ! grep -qE '^[[:space:]]*needs:[[:space:]]*\[rust-tooling\][[:space:]]*$' <<<"${pre}"; then
    fail "${CI_YML}: the soak call is not \`needs: [rust-tooling]\`. The soak's cache is written by rust-check.yml's soak-tooling job, which only the rust-tooling caller runs — a different gate would either start the lane cold or serialise it behind coverage."
    return 1
  fi
  # `all` (also the default when no group is passed) runs soak-tooling too.
  local tooling groups
  tooling="$(job_body_of "${f}" rust-tooling || true)"
  groups="$(grep -E '^[[:space:]]*group:' <<<"${tooling}" || true)"
  if ! grep -qF -- 'uses: ./.github/workflows/rust-check.yml' <<<"${tooling}" \
    || { [[ -n "${groups}" ]] && grep -qvE '^[[:space:]]*group:[[:space:]]*(tooling|all)[[:space:]]*$' <<<"${groups}"; }; then
    fail "${CI_YML}: the rust-tooling job the soak call needs does not run rust-check.yml's soak-tooling job (a \`uses: ./.github/workflows/rust-check.yml\` with \`group: tooling\`), so nothing ahead of the lane writes the cache it reads."
    return 1
  fi
  # The other half of the same link: soak-tooling's own `if:` admits that group.
  local group="${groups#*group:}" rust="${root}/${RUST_YML}" soak soak_if
  group="${group//[[:space:]]/}"
  [[ -n "${group}" ]] || group='all'
  [[ -f "${rust}" ]] || { broken "${RUST_YML} not found."; return 2; }
  if ! soak="$(job_body_of "${rust}" soak-tooling)"; then
    fail "${RUST_YML} has no soak-tooling job, so nothing ahead of the lane writes the cache it reads."
    return 1
  fi
  soak_if="$(grep -E '^    if:' <<<"${soak}" || true)"
  if [[ -n "${soak_if}" && "${soak_if}" != *"inputs.group == '${group}'"* ]]; then
    fail "${RUST_YML}: soak-tooling's \`if:\` does not admit group \`${group}\`, the one ci.yml's rust-tooling passes, so that call skips the job that writes the lane's cache."
    return 1
  fi
  return 0
}

# L2 — a scheduler's matrix caller carries its matrix key in its `name:`.
check_slot_names() {
  local root="$1" job rc=0 n=0
  local wf first last body key name
  while IFS= read -r wf; do
    [[ "${wf}" == "${LANE_YML}" ]] && continue
    while IFS=$'\t' read -r job first last; do
      body="$(job_body "${root}/${wf}" "${first}" "${last}")"
      grep -qF -- "uses: ./${LANE_YML}" <<<"${body}" || continue
      key="$(matrix_key "${body}")"
      [[ -n "${key}" ]] || continue
      n=$(( n + 1 ))
      name="$(grep -m1 -E '^    name:' <<<"${body}" || true)"
      if [[ "${name}" != *"matrix.${key}"* ]]; then
        fail "${wf}:${job} calls ${LANE_YML} under a matrix over \`${key}\` but its \`name:\` does not interpolate \`matrix.${key}\`. file_soak_issue.sh finds each slot's job by that name and every slot shares the inner job id, so no slot's job can be found and every slot is filed red."
        rc=1
      fi
    done < <(lane_jobs "${root}/${wf}")
  done < <(soak_workflows "${root}")
  if (( n == 0 )); then
    broken "no scheduler calls ${LANE_YML} under a matrix — the nightly is gone or the job extractor has rotted, so this check is vacuous."
    return 2
  fi
  log "L2: ${n} matrix caller(s) of ${LANE_YML}, each naming its slot."
  return "${rc}"
}

# L3 — the shipped artifact is self-tested where the crate is built.
check_self_test_runs() {
  local root="$1" f="${root}/${RUST_YML}" body
  [[ -f "${f}" ]] || { broken "${RUST_YML} not found."; return 2; }
  # Materialised, never piped into `grep -q`: `-q` exits on the first match and
  # SIGPIPEs whatever is still writing, and `pipefail` then reports 141 for a
  # pipeline that MATCHED. Under a parallel guard runner that reads as "the
  # self-test is gone" on a tree where it is right there.
  body="$(uncommented "${f}" || true)"
  if ! grep -qE 'haven-soak --[[:space:]]*(\\)?$|haven-soak -- --self-test|--bin haven-soak -- --self-test' <<<"${body}"; then
    fail "${RUST_YML} never runs the rig's --self-test. \`cargo test\` proves the code; the self-test proves the ARTIFACT the lane launches, which is a different profile with different cfgs — the ws:// loopback opt-in among them."
    return 1
  fi
  return 0
}

# A job L4/L7 do not read: in a scheduler (a workflow nothing `workflow_call`s),
# the caller of the reusable — whose drive is read there — or an id
# SCHEDULER_JOBS names. In the reusable every job is read.
skip_job() { # skip_job <workflow> <job-id> <job-body>
  grep -qE '^[[:space:]]*workflow_call:' "$1" && return 1
  [[ -n "${SCHEDULER_JOBS[$2]+x}" ]] && return 0
  grep -qE "^[[:space:]]*uses:[[:space:]]*['\"]?[.]/${LANE_YML//./[.]}['\"]?[[:space:]]*\$" <<<"$3"
}


# L4 — drive through the gated runner, then upload. Per job.
check_scan_precedes_upload() {
  local root="$1" f rc=0 job first last body drive driving upload n=0 wf
  [[ -f "${root}/${LANE_YML}" ]] || { broken "${LANE_YML} not found."; return 2; }
  # The runner is what gates; if it stopped, no ordering in the workflow helps.
  local runner="${root}/${RUNNER_SH}"
  if [[ ! -f "${runner}" ]]; then
    broken "${RUNNER_SH} not found — the lane drives through it and it is what runs the log-privacy gate."
    return 2
  fi
  grep -qE '^[[:space:]]*(source|[.])[[:space:]].*logscan-gate[.]sh' "${runner}" \
    || { fail "${RUNNER_SH} no longer sources ${GATE_SH}. Without the gate the lane uploads captures no scanner has read."; rc=1; }
  grep -qE '^[[:space:]]*(if[[:space:]]+)?logscan_gate([[:space:]]|$)' "${runner}" \
    || { fail "${RUNNER_SH} sources the gate but never calls logscan_gate at a command position. A sourced gate nobody calls scans nothing."; rc=1; }

  local set count
  set="$(soak_workflows "${root}")"
  count="$(grep -c . <<<"${set}" || true)"
  if (( count != SOAK_WORKFLOWS )); then
    fail ".github/workflows holds ${count} soak-*.yml file(s), pinned at ${SOAK_WORKFLOWS}. Every one is read by L4/L7; a new scheduler moves this pin in the change that adds it, so it is a decision rather than a file nobody looked at."
    rc=1
  fi
  while IFS= read -r wf; do
  [[ -n "${wf}" ]] || continue
  f="${root}/${wf}"
  while IFS=$'\t' read -r job first last; do
    [[ -n "${job}" ]] || continue
    body="$(job_body "${f}" "${first}" "${last}")"
    skip_job "${f}" "${job}" "${body}" && continue
    [[ "${wf}" == "${LANE_YML}" ]] && n=$(( n + 1 ))
    drive="$(grep -nF -- "${RUNNER_SH}" <<<"${body}" | cut -d: -f1 | head -1)"
    upload="$(grep -nE 'uses:[[:space:]]*actions/upload-artifact' <<<"${body}" | cut -d: -f1 | head -1)"
    if [[ -z "${drive}" ]]; then
      fail "${wf}:${job} never runs ${RUNNER_SH}. A soak job that does not drive the rig is a job that proves nothing."
      rc=1
      continue
    fi
    # Materialised for the reason L3's own read gives: a `grep -q` at the end
    # of a pipeline turns a MATCH into a 141 under `pipefail`.
    driving="$(grep -F -- "${RUNNER_SH}" <<<"${body}" || true)"
    if ! grep -qF -- 'run-with-deadline.sh' <<<"${driving}"; then
      fail "${wf}:${job} drives the rig without run-with-deadline.sh. A hang then burns to the step cap and reports an anonymous 124 with no artifacts."
      rc=1
    fi
    if [[ -z "${upload}" ]]; then
      fail "${wf}:${job} uploads nothing. The evidence tree is the run's whole record; a job that keeps it on the runner has none."
      rc=1
      continue
    fi
    if (( upload < drive )); then
      fail "${wf}:${job} uploads (line $(( first + upload - 1 ))) BEFORE it drives (line $(( first + drive - 1 ))). The gate runs inside the drive, so an upload above it publishes captures nothing has scanned."
      rc=1
    fi
  done < <(lane_jobs "${f}")
  done <<<"${set:-${LANE_YML}}"
  if (( n == 0 )); then
    broken "${LANE_YML} declares no job this guard can read."
    return 2
  fi
  return "${rc}"
}

# `<line>\t<step text on one line>\t<if-expr>` for every step of ONE job. Line
# numbers are absolute; full-line comments are dropped, so a commented-out step
# is not a step and a comment naming one is not its body. The CONDITION is the
# last field because a tab is IFS whitespace: an empty middle field collapses
# and every later field shifts left, which reads a step with no `if:` as a step
# with no body.
lane_steps() { # lane_steps <workflow> <first> <last>
  awk -v first="$2" -v last="$3" '
    NR < first || NR > last { next }
    /^[[:space:]]*#/ { next }
    /^      - / {
      if (start) print start "\t" body "\t" cond
      start = NR; cond = ""; body = ""
    }
    !start { next }
    {
      line = $0
      if (line ~ /^[[:space:]]*if:/) {
        c = line
        sub(/^[[:space:]]*if:[[:space:]]*/, "", c)
        cond = cond " " c
      }
      gsub(/\t/, " ", line)
      body = body " " line
    }
    END { if (start) print start "\t" body "\t" cond }
  ' "$1"
}

# L7 — a scan step the reaper cannot switch off stands before every upload.
check_scan_step_survives_the_reaper() {
  local root="$1"
  local f rc=0 job first last n=0 wf set
  [[ -f "${root}/${LANE_YML}" ]] || { broken "${LANE_YML} not found."; return 2; }
  local line cond body drive_id scan_at scan_cond upload_at
  set="$(soak_workflows "${root}")"
  while IFS= read -r wf; do
  [[ -n "${wf}" ]] || continue
  f="${root}/${wf}"
  while IFS=$'\t' read -r job first last; do
    [[ -n "${job}" ]] || continue
    skip_job "${f}" "${job}" "$(job_body "${f}" "${first}" "${last}")" && continue
    [[ "${wf}" == "${LANE_YML}" ]] && n=$(( n + 1 ))
    drive_id=''; scan_at=''; scan_cond=''; upload_at=''
    while IFS=$'\t' read -r line body cond; do
      case "${body}" in
        *--scan-only*|*scan-logs.sh*)
          [[ -n "${scan_at}" ]] || { scan_at="${line}"; scan_cond="${cond}"; } ;;
        *"${RUNNER_SH}"*)
          if [[ -z "${drive_id}" && "${body}" =~ id:[[:space:]]+([A-Za-z0-9_-]+) ]]; then
            drive_id="${BASH_REMATCH[1]}"
          fi ;;
        *upload-artifact*)
          [[ -n "${upload_at}" ]] || upload_at="${line}" ;;
      esac
    done < <(lane_steps "${f}" "${first}" "${last}")

    if [[ -z "${scan_at}" ]]; then
      fail "${wf}:${job} has no scan step of its own between the drive and the upload. The drive's scan dies with the drive: the deadline's \`timeout\` signals the whole process group, and the upload then publishes a tree nothing has read."
      rc=1
      continue
    fi
    if [[ ! "${scan_cond}" =~ (^|[^[:alnum:]_])(![[:space:]]*cancelled\(\)|always\(\)) ]]; then
      fail "${wf}:${job}'s scan step (line ${scan_at}) is not outcome-independent: its \`if:\` is '${scan_cond# }'. Without \`!cancelled()\` or \`always()\` a step runs only while every step before it succeeded — so a reaped drive (rc 124) skips the scan and the upload publishes the captures it would have read."
      rc=1
    fi
    if [[ -n "${drive_id}" && "${scan_cond}" == *"steps.${drive_id}."* ]]; then
      fail "${wf}:${job}'s scan step (line ${scan_at}) keys its \`if:\` on the drive step (steps.${drive_id}). That is the one outcome it may not read: the case it exists for IS the drive failing."
      rc=1
    fi
    if [[ -n "${upload_at}" ]] && (( scan_at > upload_at )); then
      fail "${wf}:${job} scans (line ${scan_at}) AFTER it uploads (line ${upload_at}). A scan below the upload reads what has already been published."
      rc=1
    fi
  done < <(lane_jobs "${f}")
  done <<<"${set:-${LANE_YML}}"
  if (( n == 0 )); then
    broken "${LANE_YML} declares no job this guard can read."
    return 2
  fi
  log "L7: ${n} soak job(s) scan before uploading, on a condition the drive's outcome cannot switch off."
  return "${rc}"
}

# The `s<id>/<arm>` pairs a profile TOML declares, sorted: each `id = "Sxx"`
# with every label of the `arms = [...]` after it, across continuation lines.
#
# Comments are stripped first, trailing ones included. A profile's prose names
# what it deliberately does NOT run — `pr.toml` explains why S17 is not in it,
# `nightly.toml` notes which arm is weekly-only beside the array — and counting
# those would let a profile drop an arm and still satisfy the nesting check by
# mentioning it in a sentence.
profile_pairs() { # profile_pairs <toml>
  [[ -f "$1" ]] || return 0
  awk '
    { sub(/#.*/, "") }
    /^[[:space:]]*\[\[/ { id = ""; inarms = 0; next }
    /^[[:space:]]*id[[:space:]]*=/ {
      id = $0; sub(/^[^"]*"/, "", id); sub(/".*/, "", id); id = tolower(id); next
    }
    /^[[:space:]]*arms[[:space:]]*=/ { inarms = 1; sub(/^[^[]*\[/, "") }
    inarms {
      line = $0; closed = (line ~ /\]/); sub(/\].*/, "", line)
      n = split(line, part, "\"")
      for (i = 2; i <= n; i += 2) if (id != "") print id "/" part[i]
      if (closed) inarms = 0
    }
  ' "$1" | sort -u
}

# L5 — the profiles nest, and no drive-skip row names a soak path.
check_profiles_nest() {
  local root="$1" dir="${root}/${PROFILE_DIR}" rc=0 rows=''
  local skips="${root}/${DRIVE_SKIPS}"
  # Comment lines dropped first, then matched anywhere on the line: a pattern
  # anchored with `^[^#].*` would miss a row whose very first characters ARE
  # the path. Materialised rather than piped, for L3's reason — here a
  # `pipefail` 141 on a MATCH would wave the violation through.
  [[ -f "${skips}" ]] && rows="$(grep -vE '^[[:space:]]*(#|$)' "${skips}" || true)"
  if [[ -n "${rows}" ]] && grep -qE 'tooling/soak|haven-soak|haven_soak' <<<"${rows}"; then
    fail "${DRIVE_SKIPS} carries a row naming a soak path. That file declares Dart drive hatches under haven/integration_test; a soak row there is an exemption nothing can act on and nobody can re-derive."
    rc=1
  fi
  if [[ ! -d "${dir}" ]]; then
    log "L5/L6 are inert: ${PROFILE_DIR} is not in the tree yet."
    return "${rc}"
  fi
  local pr nightly weekly missing
  pr="$(profile_pairs "${dir}/pr.toml")"
  nightly="$(profile_pairs "${dir}/nightly.toml")"
  weekly="$(profile_pairs "${dir}/weekly.toml")"
  if [[ -z "${pr}" || -z "${nightly}" || -z "${weekly}" ]]; then
    broken "${PROFILE_DIR}: one of pr/nightly/weekly declares no (id, arm) pair this guard can read, so the nesting below would hold vacuously."
    return 2
  fi
  missing="$(comm -23 <(printf '%s\n' "${pr}") <(printf '%s\n' "${nightly}") | tr '\n' ' ')"
  if [[ -n "${missing% }" ]]; then
    fail "${PROFILE_DIR}: pr declares scenario arm(s) nightly does not (${missing% }). The nightly run would then prove LESS than the per-commit one."
    rc=1
  fi
  missing="$(comm -23 <(printf '%s\n' "${nightly}") <(printf '%s\n' "${weekly}") | tr '\n' ' ')"
  if [[ -n "${missing% }" ]]; then
    fail "${PROFILE_DIR}: nightly declares scenario arm(s) weekly does not (${missing% })."
    rc=1
  fi
  log "L5: pr ⊆ nightly ⊆ weekly over (scenario, arm) pairs."
  return "${rc}"
}

# A duration token (`6m`, `300m`, `90s`) in seconds; "" when unparseable.
dur_secs() { # dur_secs <token>
  local t="$1" n u
  [[ "${t}" =~ ^([0-9]+)([smhd])$ ]] || { printf '\n'; return; }
  n="${BASH_REMATCH[1]}"; u="${BASH_REMATCH[2]}"
  case "${u}" in
    s) printf '%s\n' "${n}" ;;
    m) printf '%s\n' "$(( n * 60 ))" ;;
    h) printf '%s\n' "$(( n * 3600 ))" ;;
    d) printf '%s\n' "$(( n * 86400 ))" ;;
  esac
}

# The deadline a profile TOML declares, in seconds. Either spelling.
toml_deadline_secs() { # toml_deadline_secs <toml>
  local f="$1" v
  [[ -f "${f}" ]] || { printf '\n'; return; }
  v="$(grep -oE '^[[:space:]]*deadline_secs[[:space:]]*=[[:space:]]*[0-9]+' "${f}" | grep -oE '[0-9]+$' | head -1)"
  if [[ -n "${v}" ]]; then printf '%s\n' "${v}"; return; fi
  v="$(grep -oE '^[[:space:]]*deadline[[:space:]]*=[[:space:]]*"[0-9]+[smhd]"' "${f}" \
        | grep -oE '[0-9]+[smhd]' | head -1)"
  dur_secs "${v}"
}

# L6 — the TOML's deadline equals the workflow's literal, per profile.
check_deadlines_agree() {
  local root="$1" dir="${root}/${PROFILE_DIR}" f="${root}/${LANE_YML}" rc=0
  [[ -d "${dir}" ]] || return 0
  [[ -f "${f}" ]] || { broken "${LANE_YML} not found."; return 2; }
  local job first last body tok want got n=0 profile
  while IFS=$'\t' read -r job first last; do
    [[ -n "${job}" ]] || continue
    profile="${job##*_}"
    [[ -f "${dir}/${profile}.toml" ]] || continue
    n=$(( n + 1 ))
    body="$(sed -n "${first},${last}p" "${f}" | grep -vE '^[[:space:]]*#')"
    tok="$(grep -oE 'run-with-deadline\.sh[[:space:]]+[0-9]+[smhd]' <<<"${body}" \
            | grep -oE '[0-9]+[smhd]' | head -1)"
    if [[ -z "${tok}" ]]; then
      fail "${LANE_YML}:${job} spells no run-with-deadline.sh literal, so there is nothing for ${profile}.toml to agree with."
      rc=1
      continue
    fi
    got="$(dur_secs "${tok}")"
    want="$(toml_deadline_secs "${dir}/${profile}.toml")"
    if [[ -z "${want}" ]]; then
      fail "${PROFILE_DIR}/${profile}.toml declares no deadline (\`deadline = \"6m\"\` or \`deadline_secs = 360\`). The rig sizes its run against it and the lane reaps at its own literal; unstated, the two cannot be held together."
      rc=1
      continue
    fi
    if [[ "${want}" != "${got}" ]]; then
      fail "${LANE_YML}:${job} reaps at ${tok} (${got} s) while ${profile}.toml declares ${want} s. The quiet failure is the reaper firing before the rig can finalise, reported as an anonymous timeout."
      rc=1
    fi
  done < <(lane_jobs "${f}")
  if (( n == 0 )); then
    broken "${PROFILE_DIR} exists but no soak job's profile matched a TOML there — the job-to-profile mapping this guard reads (the job id's last \`_\` segment) has rotted."
    return 2
  fi
  log "L6: ${n} profile deadline(s) agree between ${LANE_YML} and ${PROFILE_DIR}."
  return "${rc}"
}

# Two cron fields can fire together: equal numbers, or anything that is not a
# plain number (`*`, a list, a step), which is read as overlapping on purpose.
cron_fields_overlap() { # cron_fields_overlap <a> <b>
  [[ "$1" =~ ^[0-9]+$ && "$2" =~ ^[0-9]+$ ]] || return 0
  (( 10#$1 == 10#$2 ))
}

# L8 — each scheduler calls the lane with its profile, and its shape holds.
check_nightly_scheduler() { check_scheduler "$1" nightly "${NIGHTLY_YML}"; }
check_weekly_scheduler() { check_scheduler "$1" weekly "${WEEKLY_YML}"; }

check_scheduler() { # check_scheduler <root> <profile> <workflow>
  local root="$1" profile="$2" wf="$3"
  local f="${root}/${wf}" rc=0 body crons cron other m h om oh
  if [[ ! -f "${f}" ]]; then
    fail "${wf} not found. The ${profile} profile's scenarios then have no lane execution at all — a green PR lane is not coverage of them."
    return 1
  fi
  body="$(uncommented "${f}")"

  crons="$(grep -E "^[[:space:]]*-[[:space:]]*cron:" <<<"${body}" \
             | sed -E "s/^[^:]*cron:[[:space:]]*['\"]?//; s/['\"][[:space:]]*$//" || true)"
  if [[ -z "${crons}" ]]; then
    fail "${wf} carries no \`- cron:\`. A scheduler with no schedule runs only when somebody remembers to dispatch it."
    rc=1
  fi
  while read -r m h _; do
    [[ -n "${m}" ]] || continue
    if [[ "${m}" =~ ^[0-9]+$ ]] && (( 10#${m} == 0 )); then
      fail "${wf}: its cron fires on the :00 minute. Scheduled runs queue hardest on the hour, where most of this tree's crons already sit."
      rc=1
    fi
    for other in "${root}"/.github/workflows/*.yml; do
      [[ "${other}" == "${f}" ]] && continue
      while read -r om oh _; do
        [[ -n "${om}" ]] || continue
        if cron_fields_overlap "${m}" "${om}" && cron_fields_overlap "${h}" "${oh}"; then
          fail "${wf}: its cron (${m} ${h}) fires with ${other#"${root}/"}'s (${om} ${oh}). A scheduled soak holds its runners for up to its job cap; it is placed where nothing else starts."
          rc=1
        fi
      done < <(uncommented "${other}" | grep -E "^[[:space:]]*-[[:space:]]*cron:" \
                 | sed -E "s/^[^:]*cron:[[:space:]]*['\"]?//; s/['\"][[:space:]]*$//" || true)
    done
  done <<<"${crons}"

  if ! grep -qE '^[[:space:]]*cancel-in-progress:[[:space:]]*false[[:space:]]*$' <<<"${body}"; then
    fail "${wf}: concurrency is not \`cancel-in-progress: false\`. A cancelled soak publishes no evidence; a queued one is merely late."
    rc=1
  fi

  local caller prep cbody pbody
  caller="$(job_matching "${f}" "uses:[[:space:]]*\\./\\.github/workflows/soak-core\\.yml")" || caller=''
  prep="$(job_matching "${f}" "${SEED_SH//./\\.}")" || prep=''
  if [[ -z "${caller}" ]]; then
    fail "${wf} never calls ${LANE_YML}."
    return 1
  fi
  cbody="$(job_body_of "${f}" "${caller}")"
  if ! grep -qE "^[[:space:]]*profile:[[:space:]]*${profile}[[:space:]]*\$" <<<"${cbody}"; then
    fail "${wf}:${caller} calls ${LANE_YML} without \`profile: ${profile}\`, so the ${profile} job never runs."
    rc=1
  fi
  if [[ -z "${prep}" ]]; then
    fail "${wf}: no job runs ${SEED_SH}, so no slot is handed a seed from the one definition."
    return 1
  fi
  pbody="$(job_body_of "${f}" "${prep}")"
  if ! grep -qE "^[[:space:]]*needs:.*(\\[|[[:space:],])${prep}([],[:space:]]|$)" <<<"${cbody}"; then
    fail "${wf}:${caller}'s \`needs:\` does not reach \`${prep}\`, the job that derives the seeds; its outputs are unreadable without it."
    rc=1
  fi
  if ! grep -qE "^[[:space:]]*seed:.*needs\\.${prep}\\.outputs\\.seeds" <<<"${cbody}"; then
    fail "${wf}:${caller} does not pass \`seed:\` from needs.${prep}.outputs.seeds. Every slot would run one seed, or the rig default."
    rc=1
  fi
  if ! grep -qE "^[[:space:]]*[A-Za-z0-9_-]+:[[:space:]]*\\$\\{\\{[[:space:]]*fromJSON\\(needs\\.${prep}\\.outputs\\.slot_list\\)" <<<"${cbody}"; then
    fail "${wf}:${caller}'s matrix does not read needs.${prep}.outputs.slot_list. A static list silently ignores the \`slots\` input."
    rc=1
  fi
  local j
  for j in "${prep}" "${caller}"; do
    if ! grep -qE '^[[:space:]]*contents:[[:space:]]*read[[:space:]]*$|permissions:.*contents:[[:space:]]*read' <<<"$(job_body_of "${f}" "${j}")"; then
      fail "${wf}:${j} is not granted \`contents: read\`. Under the file-level \`permissions: {}\` its checkout fails$( [[ "${j}" == "${caller}" ]] && printf ' — the reusable inherits this job'"'"'s grant')."
      rc=1
    fi
  done

  local lane_job
  lane_job="$(job_body_of "${root}/${LANE_YML}" "e2e_soak_core_${profile}" || true)"
  if ! grep -qE "^[[:space:]]*name:[[:space:]]*soak-core-${profile}-.*inputs\.slot" <<<"${lane_job}"; then
    fail "${LANE_YML}: the ${profile} job's artifact name does not carry \`inputs.slot\`. Four slots in one run then upload one name, and since upload-artifact v4 the second upload is a 409 that reds a slot for a reason unrelated to the soak; the issue filer also reads each slot's name from it."
    rc=1
  fi
  (( rc == 0 )) && log "L8: ${wf} calls the ${profile} profile with per-slot seeds, off every other cron, non-cancelling, with each checkout granted."
  return "${rc}"
}

# `<scenario>\t<arm>\t<profiles>\t<status>` for every row of the arms table, the
# scenario lower-cased as profile_pairs spells it. The header and the comments
# are dropped; a line with another number of cells is an `?` status, which no
# reader below accepts.
arm_rows() { # arm_rows <tsv>
  awk -F'\t' '
    /^#/ { next }
    !header { header = 1; next }
    NF != 10 { print "?\t?\t?\t?"; next }
    { print tolower($1) "\t" $2 "\t" $3 "\t" $9 }
  ' "$1"
}

# L9 — every arm is ported, run by its profiles, and compiled from a file.
check_arms_are_accounted_for() {
  local root="$1" rc=0 tsv="${1}/${ARMS_TSV}" dir="${1}/${SCENARIO_DIR}"
  local rows count bad unported
  if [[ ! -f "${tsv}" ]]; then
    fail "${ARMS_TSV} not found. It is the one list of what the rig must have; without it an arm that was dropped is an arm nobody misses."
    return 1
  fi
  rows="$(arm_rows "${tsv}")"
  count="$(grep -c . <<<"${rows}" || true)"
  if (( count != ARM_ROWS )); then
    fail "${ARMS_TSV} holds ${count} row(s), pinned at ${ARM_ROWS}. A row is added or dropped only by a change that moves the pin."
    rc=1
  fi
  bad="$(awk -F'\t' '$4 != "ported" && $4 != "unported"' <<<"${rows}" | grep -c . || true)"
  if (( bad )); then
    fail "${ARMS_TSV}: ${bad} row(s) have another number of cells than the table has columns, or a status that is neither \`ported\` nor \`unported\`."
    rc=1
  fi
  bad="$(awk -F'\t' '$1 != "?" { print $1 "/" $2 }' <<<"${rows}" | sort | uniq -d | tr '\n' ' ')"
  if [[ -n "${bad// }" ]]; then
    fail "${ARMS_TSV} names arm(s) more than once (${bad% }). A second row keeps the count while another arm is gone."
    rc=1
  fi
  unported="$(awk -F'\t' '$4 == "unported" { n++; if (!($1 in s)) { s[$1]; ids = ids " " toupper($1) } }
    END { if (n) print n ":" ids }' <<<"${rows}")"
  if [[ -n "${unported}" ]]; then
    fail "${ARMS_TSV}: ${unported%%:*} arm(s) are still \`unported\`, in${unported#*:}. No lane runs them."
    rc=1
  fi

  # Both directions per profile, over the rows that run.
  local profile wanted declared
  for profile in pr nightly weekly; do
    wanted="$(awk -F'\t' -v p="${profile}" '
      $4 == "ported" && index("," $3 ",", "," p ",") { print $1 "/" $2 }' <<<"${rows}" | sort -u)"
    declared="$(profile_pairs "${root}/${PROFILE_DIR}/${profile}.toml")"
    bad="$(comm -23 <(printf '%s\n' "${wanted}") <(printf '%s\n' "${declared}") | tr '\n' ' ')"
    if [[ -n "${bad// }" ]]; then
      fail "${PROFILE_DIR}/${profile}.toml does not run ported arm(s) whose row names it (${bad% })."
      rc=1
    fi
    bad="$(comm -13 <(printf '%s\n' "${wanted}") <(printf '%s\n' "${declared}") | tr '\n' ' ')"
    if [[ -n "${bad// }" ]]; then
      fail "${PROFILE_DIR}/${profile}.toml runs arm(s) no \`ported\` row gives it (${bad% })."
      rc=1
    fi
  done

  # A source with no row, and a ported scenario with no compiled source.
  local file stem id seen='' ported
  ported=" $(awk -F'\t' '$4 == "ported" { print $1 }' <<<"${rows}" | sort -u | tr '\n' ' ')"
  for file in "${dir}"/s*.rs; do
    [[ -f "${file}" ]] || continue
    stem="$(basename "${file}" .rs)"; id="${stem%%_*}"
    if ! awk -F'\t' -v id="${id}" '$1 == id { found = 1 } END { exit !found }' <<<"${rows}"; then
      fail "${SCENARIO_DIR}/${stem}.rs has no row in ${ARMS_TSV}, so nothing says which arms it owes."
      rc=1
    fi
    [[ "${ported}" == *" ${id} "* ]] || continue
    seen+=" ${id} "
    if ! grep -qE "^pub mod ${stem};" "${dir}/mod.rs" 2>/dev/null; then
      fail "${SCENARIO_DIR}/mod.rs has no \`pub mod ${stem};\`, and ${ARMS_TSV} says the scenario is ported. A file no module names is not compiled."
      rc=1
    fi
  done
  for id in ${ported}; do
    if [[ "${seen}" != *" ${id} "* ]]; then
      fail "${ARMS_TSV} says ${id^^} is ported, and ${SCENARIO_DIR} holds no file of it."
      rc=1
    fi
  done
  (( rc == 0 )) && log "L9: ${count} arm(s), every one ported, run by the profiles its row names and compiled."
  return "${rc}"
}

run_all() {
  local root="$1"
  check_ci_calls_the_lane "${root}" || true
  check_slot_names "${root}" || true
  check_self_test_runs "${root}" || true
  check_scan_precedes_upload "${root}" || true
  check_scan_step_survives_the_reaper "${root}" || true
  check_profiles_nest "${root}" || true
  check_deadlines_agree "${root}" || true
  check_nightly_scheduler "${root}" || true
  check_weekly_scheduler "${root}" || true
  check_arms_are_accounted_for "${root}" || true
}

# ---------------------------------------------------------------------------
# Self-test. Hermetic: synthetic workflow trees in a temp dir, both directions
# per link, plus every route by which the guard could go blind.
# ---------------------------------------------------------------------------
self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  _case() { # _case <label> <want-rc> <fn> <root>
    local label="$1" want="$2" fn="$3" root="$4" got=0
    checked=$(( checked + 1 ))
    ( FAILED=0; BROKEN=0
      "${fn}" "${root}" >/dev/null 2>&1
      if (( BROKEN )); then exit 2; fi
      if (( FAILED )); then exit 1; fi
      exit 0
    ) || got=$?
    if [[ "${got}" -eq "${want}" ]]; then
      printf '  \033[1;32mPASS\033[0m %s\n' "${label}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%d, got rc=%d)\n' "${label}" "${want}" "${got}" >&2
      fails=1
    fi
  }

  _mk() { # _mk <root>
    local r="$1"
    mkdir -p "${r}/.github/workflows" "${r}/tooling/e2e/ci" "${r}/${PROFILE_DIR}"
    cat > "${r}/${CI_YML}" <<'YAML'
name: CI
on: [push]
jobs:
  rust:
    uses: ./.github/workflows/rust-check.yml
    with:
      group: core
  rust-tooling:
    uses: ./.github/workflows/rust-check.yml
    with:
      group: tooling
  soak-core-pr:
    name: Soak Core (pr profile)
    needs: [rust-tooling]
    uses: ./.github/workflows/soak-core.yml
    with:
      profile: pr
YAML
    cat > "${r}/${LANE_YML}" <<'YAML'
name: Soak Core
on:
  workflow_call:
    inputs:
      profile:
        type: string
jobs:
  e2e_soak_core_pr:
    name: e2e_soak_core_pr
    if: ${{ inputs.profile == 'pr' }}
    runs-on: ubuntu-latest
    steps:
      - name: Checkout
        id: checkout
        uses: actions/checkout@v6
      - name: Run the soak (pr profile)
        id: soak
        run: bash tooling/e2e/ci/run-with-deadline.sh 6m "soak-core pr" -- bash tooling/e2e/ci/run-soak-core.sh pr
      - name: Scan the soak evidence before upload
        if: ${{ !cancelled() && steps.checkout.outcome == 'success' }}
        run: bash tooling/e2e/ci/run-soak-core.sh --scan-only pr
      - name: Upload soak evidence
        uses: actions/upload-artifact@v6
        with:
          path: ${{ runner.temp }}/soak-upload/
  e2e_soak_core_nightly:
    name: e2e_soak_core_nightly
    if: ${{ inputs.profile == 'nightly' }}
    runs-on: ubuntu-latest
    env:
      HAVEN_SOAK_SEED: ${{ inputs.seed }}
    steps:
      - name: Checkout
        id: checkout
        uses: actions/checkout@v6
      - name: Run the soak (nightly profile)
        id: soak
        run: bash tooling/e2e/ci/run-with-deadline.sh 90m "soak-core nightly" -- bash tooling/e2e/ci/run-soak-core.sh nightly
      - name: Scan the soak evidence before upload
        if: ${{ !cancelled() && steps.checkout.outcome == 'success' }}
        run: bash tooling/e2e/ci/run-soak-core.sh --scan-only nightly
      - name: Upload soak evidence
        uses: actions/upload-artifact@v6
        with:
          name: soak-core-nightly-${{ inputs.slot }}-${{ github.run_id }}
          path: ${{ runner.temp }}/soak-upload/
  e2e_soak_core_weekly:
    name: e2e_soak_core_weekly
    if: ${{ inputs.profile == 'weekly' }}
    runs-on: ubuntu-latest
    env:
      HAVEN_SOAK_SEED: ${{ inputs.seed }}
    steps:
      - name: Checkout
        id: checkout
        uses: actions/checkout@v6
      - name: Run the soak (weekly profile)
        id: soak
        run: bash tooling/e2e/ci/run-with-deadline.sh 300m "soak-core weekly" -- bash tooling/e2e/ci/run-soak-core.sh weekly
      - name: Scan the soak evidence before upload
        if: ${{ !cancelled() && steps.checkout.outcome == 'success' }}
        run: bash tooling/e2e/ci/run-soak-core.sh --scan-only weekly
      - name: Upload soak evidence
        uses: actions/upload-artifact@v6
        with:
          name: soak-core-weekly-${{ inputs.slot }}-${{ github.run_id }}
          path: ${{ runner.temp }}/soak-upload/
YAML
    cat > "${r}/${NIGHTLY_YML}" <<'YAML'
name: Soak Nightly
on:
  schedule:
    - cron: '23 0 * * 1-6'
  workflow_dispatch:
permissions: {}
concurrency:
  group: soak-nightly-${{ github.event_name == 'schedule' && 'schedule' || github.run_id }}
  cancel-in-progress: false
jobs:
  prepare:
    runs-on: ubuntu-latest
    permissions:
      actions: read
      contents: read
    outputs:
      seeds: ${{ steps.seeds.outputs.seeds }}
      slot_list: ${{ steps.seeds.outputs.slot_list }}
    steps:
      - uses: actions/checkout@v6
      - id: seeds
        run: bash scripts/ci/soak_seed.sh --prepare nightly
  core:
    needs: [prepare]
    strategy:
      fail-fast: false
      matrix:
        slot: ${{ fromJSON(needs.prepare.outputs.slot_list) }}
    name: Soak Core (nightly, ${{ matrix.slot }})
    permissions:
      contents: read
    uses: ./.github/workflows/soak-core.yml
    with:
      profile: nightly
      slot: ${{ matrix.slot }}
      seed: ${{ fromJSON(needs.prepare.outputs.seeds)[matrix.slot] }}
  file-issue:
    needs: [prepare, core]
    if: ${{ always() }}
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v6
      - name: Download the night's soak verdicts
        run: gh run download "${GITHUB_RUN_ID}" -p "soak-core-nightly-*" -D "${RUNNER_TEMP}/soak-artifacts"
      - name: Compose, scan and file
        run: bash scripts/ci/file_soak_issue.sh --profile nightly --tree "${RUNNER_TEMP}/soak-artifacts"
YAML
    sed -e 's/Soak Nightly/Soak Weekly/; s/soak-nightly-/soak-weekly-/' \
        -e "s/cron: '23 0 \* \* 1-6'/cron: '47 9 * * 0'/" \
        -e 's/nightly/weekly/g' "${r}/${NIGHTLY_YML}" > "${r}/${WEEKLY_YML}"
    cat > "${r}/.github/workflows/e2e-nightly.yml" <<'YAML'
name: E2E Nightly
on:
  schedule:
    - cron: '0 3 * * *'
jobs: {}
YAML
    cat > "${r}/${RUST_YML}" <<'YAML'
name: Rust Check
on:
  workflow_call:
jobs:
  soak-tooling:
    if: ${{ inputs.group == 'all' || inputs.group == 'tooling' }}
    runs-on: ubuntu-latest
    steps:
      - name: Rig self-test
        run: cargo run --profile soak --bin haven-soak -- --self-test > "${RUNNER_TEMP}/soak-selftest.log" 2>&1
YAML
    cat > "${r}/${RUNNER_SH}" <<'SH'
#!/usr/bin/env bash
source "${DIR}/logscan-gate.sh"
logscan_gate host "${SOAK_NEEDLE_DIR}" -- --sink "soak=${spec}"
SH
    # The real shape: `[[scenarios]]` tables, an array over two lines and a
    # trailing comment, because that is what the pair parser must read.
    cat > "${r}/${PROFILE_DIR}/pr.toml" <<'TOML'
# S17 is not here: its bound starts at the silence window.
deadline = "6m"
[[scenarios]]
id = "S01"
arms = ["single-relay-outage"]
[[scenarios]]
id = "S06"
arms = ["stuck-row-sweep"]
TOML
    cat > "${r}/${PROFILE_DIR}/nightly.toml" <<'TOML'
deadline = "90m"
[[scenarios]]
id = "S01"
arms = ["all-relay-outage",
        "single-relay-outage", "rolling-outage"]  # every S01 arm
[[scenarios]]
id = "S06"
arms = ["stuck-row-sweep"]
[[scenarios]]
id = "S17"
arms = ["closed-prefixes"]  # full-intake is weekly-only
TOML
    cat > "${r}/${PROFILE_DIR}/weekly.toml" <<'TOML'
deadline = "300m"
[[scenarios]]
id = "S01"
arms = ["single-relay-outage", "all-relay-outage", "rolling-outage"]
[[scenarios]]
id = "S06"
arms = ["stuck-row-sweep"]
[[scenarios]]
id = "S17"
arms = ["closed-prefixes", "full-intake"]
[[scenarios]]
id = "S19"
arms = ["duplicate-replay"]
TOML
    printf '# declared drive hatches\nsome/dart/path.dart|reason\n' > "${r}/${DRIVE_SKIPS}"
  }

  # The arms table of _mk's own profiles, padded to the pin with arms of one
  # more scenario that every profile runs, and a source file per scenario.
  _mk_arms() { # _mk_arms <root>
    local r="$1" id arm profiles n
    _mk "${r}"
    mkdir -p "${r}/${SCENARIO_DIR}"
    {
      printf '# a comment\nscenario\tarm\tprofiles\tfaults_applied\tepochs_crossed\tdeliveries_observed\tcanaries_caught\trecovery\tstatus\treason\n'
      while read -r id arm profiles; do
        printf '%s\t%s\t%s\t1\t0\t1\t2\tundisturbed\tported\t-\n' "${id}" "${arm}" "${profiles}"
      done <<'ROWS'
S01 all-relay-outage nightly,weekly
S01 rolling-outage nightly,weekly
S01 single-relay-outage pr,nightly,weekly
S06 stuck-row-sweep pr,nightly,weekly
S17 closed-prefixes nightly,weekly
S17 full-intake weekly
S19 duplicate-replay weekly
ROWS
      for (( n = 8; n <= ARM_ROWS; n++ )); do
        printf 'S90\tpad-%d\tweekly\t1\t0\t1\t2\tundisturbed\tported\t-\n' "${n}"
      done
    } > "${r}/${ARMS_TSV}"
    {
      printf '[[scenarios]]\nid = "S90"\narms = ['
      for (( n = 8; n <= ARM_ROWS; n++ )); do printf '"pad-%d", ' "${n}"; done
      printf ']\n'
    } >> "${r}/${PROFILE_DIR}/weekly.toml"
    for id in s01_outage s06_row s17_closed s19_replay s90_pad; do
      : > "${r}/${SCENARIO_DIR}/${id}.rs"
      printf 'pub mod %s;\n' "${id}" >> "${r}/${SCENARIO_DIR}/mod.rs"
    done
  }

  echo "[${SELF_NAME}] self-test"

  local ok="${tmp}/ok"; _mk "${ok}"
  _case "a wired lane passes L1" 0 check_ci_calls_the_lane "${ok}"
  _case "a wired lane passes L2" 0 check_slot_names "${ok}"
  _case "a wired lane passes L3" 0 check_self_test_runs "${ok}"
  _case "a wired lane passes L4" 0 check_scan_precedes_upload "${ok}"
  _case "a wired lane passes L7" 0 check_scan_step_survives_the_reaper "${ok}"
  _case "nesting profiles pass L5" 0 check_profiles_nest "${ok}"
  _case "agreeing deadlines pass L6" 0 check_deadlines_agree "${ok}"
  _case "a wired nightly scheduler passes L8" 0 check_nightly_scheduler "${ok}"
  _case "a wired weekly scheduler passes L8" 0 check_weekly_scheduler "${ok}"

  # --- L1.
  local uncalled="${tmp}/uncalled"; _mk "${uncalled}"
  sed -i '/soak-core.yml/d' "${uncalled}/${CI_YML}"
  _case "a lane ci.yml never calls fails" 1 check_ci_calls_the_lane "${uncalled}"

  local noprofile="${tmp}/noprofile"; _mk "${noprofile}"
  sed -i '/profile: pr/d' "${noprofile}/${CI_YML}"
  _case "a call with no profile input fails" 1 check_ci_calls_the_lane "${noprofile}"

  local wrongneeds="${tmp}/wrongneeds"; _mk "${wrongneeds}"
  sed -i 's/needs: \[rust-tooling\]/needs: [rust-tooling, coverage]/' "${wrongneeds}/${CI_YML}"
  _case "a call gated on more than rust-tooling fails" 1 check_ci_calls_the_lane "${wrongneeds}"

  local coreneeds="${tmp}/coreneeds"; _mk "${coreneeds}"
  sed -i 's/needs: \[rust-tooling\]/needs: [rust]/' "${coreneeds}/${CI_YML}"
  _case "a call gated on the core group, which writes no soak cache, fails" 1 check_ci_calls_the_lane "${coreneeds}"

  local coregroup="${tmp}/coregroup"; _mk "${coregroup}"
  sed -i 's/group: tooling/group: core/' "${coregroup}/${CI_YML}"
  _case "a rust-tooling caller that runs the core group fails" 1 check_ci_calls_the_lane "${coregroup}"

  local soakif="${tmp}/soakif"; _mk "${soakif}"
  sed -i "s/inputs.group == 'tooling'/inputs.group == 'core'/" "${soakif}/${RUST_YML}"
  _case "a soak-tooling job whose if: no longer admits the tooling group fails" 1 check_ci_calls_the_lane "${soakif}"

  local commented="${tmp}/commented"; _mk "${commented}"
  sed -i 's|^    uses: ./.github/workflows/soak-core.yml|#    uses: ./.github/workflows/soak-core.yml|' \
    "${commented}/${CI_YML}"
  _case "a commented-out call is not a call" 1 check_ci_calls_the_lane "${commented}"

  # --- L2. The slot must reach the job name, or the issue filer finds no
  #     slot's job.
  local slotless="${tmp}/slotless"; _mk "${slotless}"
  sed -i '/^    name: Soak Core (nightly/d' "${slotless}/${NIGHTLY_YML}"
  _case "a matrix caller with no name: fails" 1 check_slot_names "${slotless}"

  local slotnotnamed="${tmp}/slotnotnamed"; _mk "${slotnotnamed}"
  sed -i 's/^    name: Soak Core (nightly, ${{ matrix.slot }})/    name: Soak Core (nightly)/' \
    "${slotnotnamed}/${NIGHTLY_YML}"
  _case "a matrix caller whose name: drops the matrix key fails" 1 check_slot_names "${slotnotnamed}"

  local nocaller="${tmp}/nocaller"; _mk "${nocaller}"
  sed -i 's|uses: ./.github/workflows/soak-core.yml|uses: ./.github/workflows/elsewhere.yml|' \
    "${nocaller}/${NIGHTLY_YML}" "${nocaller}/${WEEKLY_YML}"
  _case "no matrix caller at all is BROKEN, not clean" 2 check_slot_names "${nocaller}"

  # --- L3.
  local noself="${tmp}/noself"; _mk "${noself}"
  sed -i '/--self-test/d' "${noself}/${RUST_YML}"
  _case "no --self-test of the shipped binary fails" 1 check_self_test_runs "${noself}"

  # --- L4.
  local uploadfirst="${tmp}/uploadfirst"; _mk "${uploadfirst}"
  cat > "${uploadfirst}/${LANE_YML}" <<'YAML'
name: Soak Core
on:
  workflow_call:
jobs:
  e2e_soak_core_pr:
    runs-on: ubuntu-latest
    steps:
      - name: Upload soak evidence
        uses: actions/upload-artifact@v6
        with:
          path: ${{ runner.temp }}/soak-upload/
      - name: Run the soak
        run: bash tooling/e2e/ci/run-with-deadline.sh 6m "soak" -- bash tooling/e2e/ci/run-soak-core.sh pr
YAML
  _case "an upload above the drive fails" 1 check_scan_precedes_upload "${uploadfirst}"

  local nodeadline="${tmp}/nodeadline"; _mk "${nodeadline}"
  sed -i 's|bash tooling/e2e/ci/run-with-deadline.sh 6m "soak-core pr" -- ||' "${nodeadline}/${LANE_YML}"
  _case "a drive with no inner deadline fails" 1 check_scan_precedes_upload "${nodeadline}"

  local noupload="${tmp}/noupload"; _mk "${noupload}"
  sed -i '/upload-artifact/d' "${noupload}/${LANE_YML}"
  _case "a job that uploads nothing fails" 1 check_scan_precedes_upload "${noupload}"

  local ungated="${tmp}/ungated"; _mk "${ungated}"
  sed -i '/logscan_gate host/d' "${ungated}/${RUNNER_SH}"
  _case "a runner that never calls the gate fails" 1 check_scan_precedes_upload "${ungated}"

  local unsourced="${tmp}/unsourced"; _mk "${unsourced}"
  sed -i '/logscan-gate.sh/d' "${unsourced}/${RUNNER_SH}"
  _case "a runner that no longer sources the gate fails" 1 check_scan_precedes_upload "${unsourced}"

  local norunner="${tmp}/norunner"; _mk "${norunner}"
  rm -f "${norunner}/${RUNNER_SH}"
  _case "a missing runner is BROKEN, not clean" 2 check_scan_precedes_upload "${norunner}"

  # --- L4/L7 over every soak-*.yml: a scheduler job that runs the rig itself
  # is read like a lane job, and the file count is pinned.
  local rogue="${tmp}/rogue"; _mk "${rogue}"
  cat >> "${rogue}/${NIGHTLY_YML}" <<'YAML'
  rogue:
    runs-on: ubuntu-latest
    steps:
      - run: cargo run --profile soak --manifest-path tooling/soak/Cargo.toml -- --profile nightly
YAML
  _case "a scheduler job driving the rig without the runner fails L4" 1 check_scan_precedes_upload "${rogue}"

  local roguescan="${tmp}/roguescan"; _mk "${roguescan}"
  cat >> "${roguescan}/${NIGHTLY_YML}" <<'YAML'
  rogue:
    runs-on: ubuntu-latest
    steps:
      - name: Run the soak
        id: soak
        run: bash tooling/e2e/ci/run-with-deadline.sh 90m "soak" -- bash tooling/e2e/ci/run-soak-core.sh nightly
      - name: Upload soak evidence
        uses: actions/upload-artifact@v6
        with:
          path: ${{ runner.temp }}/soak-upload/
YAML
  _case "a scheduler job uploading with no scan step of its own fails L7" 1 check_scan_step_survives_the_reaper "${roguescan}"

  # The keyword hole: the rig driven through the LOCAL wrapper names none of
  # the words a keyword classifier looked for, and uploads nothing. Only a
  # structural skip reads it.
  local localdrive="${tmp}/localdrive"; _mk "${localdrive}"
  cat >> "${localdrive}/${NIGHTLY_YML}" <<'YAML'
  extra:
    runs-on: ubuntu-latest
    steps:
      - run: bash scripts/run_soak_local.sh core --profile nightly
YAML
  _case "a scheduler job running run_soak_local.sh with no upload fails L4" 1 check_scan_precedes_upload "${localdrive}"
  _case "...and fails L7" 1 check_scan_step_survives_the_reaper "${localdrive}"

  local fourth="${tmp}/fourth"; _mk "${fourth}"
  cp "${fourth}/${NIGHTLY_YML}" "${fourth}/.github/workflows/soak-extra.yml"
  _case "a fourth soak-*.yml without moving the pin fails" 1 check_scan_precedes_upload "${fourth}"

  # --- L7: the four ways a scan step stops standing between a REAPED drive and
  # the upload. Each is a shape that looks right in a diff.
  local noscan="${tmp}/noscan"; _mk "${noscan}"
  sed -i '/- name: Scan the soak evidence before upload/,+2d' "${noscan}/${LANE_YML}"
  _case "a job whose only scan is inside the drive fails" 1 check_scan_step_survives_the_reaper "${noscan}"

  local drivekeyed="${tmp}/drivekeyed"; _mk "${drivekeyed}"
  sed -i "s|steps.checkout.outcome == 'success'|steps.soak.outcome == 'success'|" \
    "${drivekeyed}/${LANE_YML}"
  _case "a scan keyed on the drive's own outcome fails" 1 check_scan_step_survives_the_reaper "${drivekeyed}"

  local plaincond="${tmp}/plaincond"; _mk "${plaincond}"
  sed -i "/if: \${{ !cancelled() && steps.checkout.outcome == 'success' }}/d" \
    "${plaincond}/${LANE_YML}"
  _case "a scan step with no condition at all fails (the default is success())" \
    1 check_scan_step_survives_the_reaper "${plaincond}"

  local scanlast="${tmp}/scanlast"; _mk "${scanlast}"
  cat > "${scanlast}/${LANE_YML}" <<'YAML'
name: Soak Core
on:
  workflow_call:
jobs:
  e2e_soak_core_pr:
    runs-on: ubuntu-latest
    steps:
      - name: Checkout
        id: checkout
        uses: actions/checkout@v6
      - name: Run the soak
        id: soak
        run: bash tooling/e2e/ci/run-with-deadline.sh 6m "soak" -- bash tooling/e2e/ci/run-soak-core.sh pr
      - name: Upload soak evidence
        uses: actions/upload-artifact@v6
        with:
          path: ${{ runner.temp }}/soak-upload/
      - name: Scan the soak evidence
        if: ${{ !cancelled() }}
        run: bash tooling/e2e/ci/run-soak-core.sh --scan-only pr
YAML
  _case "a scan step below the upload fails" 1 check_scan_step_survives_the_reaper "${scanlast}"

  # --- L5.
  local notnested="${tmp}/notnested"; _mk "${notnested}"
  printf '[[scenarios]]\nid = "S13"\narms = ["hydration-quarantine"]\n' >> "${notnested}/${PROFILE_DIR}/pr.toml"
  _case "a pr scenario missing from nightly fails" 1 check_profiles_nest "${notnested}"

  # §3.4's subject: the SCENARIO is in both, one of pr's arms is not.
  local armmissing="${tmp}/armmissing"; _mk "${armmissing}"
  sed -i 's/^arms = \["all-relay-outage",$/arms = ["all-relay-outage", "rolling-outage"]/; /^        "single-relay-outage", "rolling-outage"\]/d' \
    "${armmissing}/${PROFILE_DIR}/nightly.toml"
  _case "a pr arm missing from nightly fails, the scenario present in both" 1 check_profiles_nest "${armmissing}"

  local armcomment="${tmp}/armcomment"; _mk "${armcomment}"
  sed -i 's/^        "single-relay-outage", "rolling-outage"\]  # every S01 arm/        # "single-relay-outage",\n        "rolling-outage"]/' \
    "${armcomment}/${PROFILE_DIR}/nightly.toml"
  _case "an arm commented out inside a multi-line array is not declared" 1 check_profiles_nest "${armcomment}"

  local soakskip="${tmp}/soakskip"; _mk "${soakskip}"
  printf 'tooling/soak/scenarios/s01.rs|because\n' >> "${soakskip}/${DRIVE_SKIPS}"
  _case "a drive-skip row naming a soak path fails" 1 check_profiles_nest "${soakskip}"

  local emptytoml="${tmp}/emptytoml"; _mk "${emptytoml}"
  printf 'deadline = "90m"\n' > "${emptytoml}/${PROFILE_DIR}/nightly.toml"
  _case "a profile declaring no scenario is BROKEN, not clean" 2 check_profiles_nest "${emptytoml}"

  # --- L6.
  local mismatch="${tmp}/mismatch"; _mk "${mismatch}"
  printf 'scenarios = ["s01", "s06"]\ndeadline = "5m"\n' > "${mismatch}/${PROFILE_DIR}/pr.toml"
  _case "a TOML deadline that differs from the lane's literal fails" 1 check_deadlines_agree "${mismatch}"

  local secs="${tmp}/secs"; _mk "${secs}"
  printf 'scenarios = ["s01", "s06"]\ndeadline_secs = 360\n' > "${secs}/${PROFILE_DIR}/pr.toml"
  _case "the deadline_secs spelling is accepted and compared in seconds" 0 check_deadlines_agree "${secs}"

  local nodecl="${tmp}/nodecl"; _mk "${nodecl}"
  printf 'scenarios = ["s01", "s06"]\n' > "${nodecl}/${PROFILE_DIR}/pr.toml"
  _case "a profile declaring no deadline at all fails" 1 check_deadlines_agree "${nodecl}"

  # --- L8: every property of the scheduler, broken in turn.
  local nonightly="${tmp}/nonightly"; _mk "${nonightly}"
  rm -f "${nonightly}/${NIGHTLY_YML}"
  _case "no nightly scheduler fails" 1 check_nightly_scheduler "${nonightly}"

  local wrongprofile="${tmp}/wrongprofile"; _mk "${wrongprofile}"
  sed -i 's/^      profile: nightly$/      profile: weekly/' "${wrongprofile}/${NIGHTLY_YML}"
  _case "a scheduler calling a profile other than nightly fails" 1 check_nightly_scheduler "${wrongprofile}"

  local nocron="${tmp}/nocron"; _mk "${nocron}"
  sed -i "/^  schedule:$/d; /cron: '23 0/d" "${nocron}/${NIGHTLY_YML}"
  _case "a scheduler with no cron fails" 1 check_nightly_scheduler "${nocron}"

  local onthehour="${tmp}/onthehour"; _mk "${onthehour}"
  sed -i "s/cron: '23 0 \* \* 1-6'/cron: '0 1 * * 1-6'/" "${onthehour}/${NIGHTLY_YML}"
  _case "a cron on the :00 minute fails" 1 check_nightly_scheduler "${onthehour}"

  # Derived from the tree: a sibling on the soak's own tick reds, whatever day.
  local collide="${tmp}/collide"; _mk "${collide}"
  printf "name: Other\non:\n  schedule:\n    - cron: '23 0 * * 0'\njobs: {}\n" \
    > "${collide}/.github/workflows/other.yml"
  _case "a cron sharing another workflow's (minute, hour) fails" 1 check_nightly_scheduler "${collide}"

  local cancelling="${tmp}/cancelling"; _mk "${cancelling}"
  sed -i 's/cancel-in-progress: false/cancel-in-progress: true/' "${cancelling}/${NIGHTLY_YML}"
  _case "a cancelling concurrency group fails" 1 check_nightly_scheduler "${cancelling}"

  local unchained="${tmp}/unchained"; _mk "${unchained}"
  sed -i '/^    needs: \[prepare\]$/d' "${unchained}/${NIGHTLY_YML}"
  _case "a caller whose needs: does not reach the seed job fails" 1 check_nightly_scheduler "${unchained}"

  local fixedseed="${tmp}/fixedseed"; _mk "${fixedseed}"
  sed -i 's/^      seed: .*/      seed: 0x0123456789abcdef/' "${fixedseed}/${NIGHTLY_YML}"
  _case "a seed not read from the seed job fails" 1 check_nightly_scheduler "${fixedseed}"

  local staticmatrix="${tmp}/staticmatrix"; _mk "${staticmatrix}"
  sed -i 's/^        slot: .*/        slot: [s1, s2, s3, s4]/' "${staticmatrix}/${NIGHTLY_YML}"
  _case "a static matrix that ignores slot_list fails" 1 check_nightly_scheduler "${staticmatrix}"

  local prepgrant="${tmp}/prepgrant"; _mk "${prepgrant}"
  sed -i '0,/^      contents: read$/{/^      contents: read$/d}' "${prepgrant}/${NIGHTLY_YML}"
  _case "a seed job without contents: read fails" 1 check_nightly_scheduler "${prepgrant}"

  local coregrant="${tmp}/coregrant"; _mk "${coregrant}"
  awk '/^      contents: read$/ { if (++k == 2) next } { print }' "${coregrant}/${NIGHTLY_YML}" \
    > "${coregrant}/n.yml" && mv "${coregrant}/n.yml" "${coregrant}/${NIGHTLY_YML}"
  _case "a caller without contents: read fails" 1 check_nightly_scheduler "${coregrant}"

  local oneartifact="${tmp}/oneartifact"; _mk "${oneartifact}"
  sed -i 's/soak-core-nightly-${{ inputs.slot }}-/soak-core-nightly-/' "${oneartifact}/${LANE_YML}"
  _case "a nightly artifact name without the slot fails" 1 check_nightly_scheduler "${oneartifact}"

  # The weekly is held to the same shape; three of its own breaks.
  local noweekly="${tmp}/noweekly"; _mk "${noweekly}"
  rm -f "${noweekly}/${WEEKLY_YML}"
  _case "no weekly scheduler fails" 1 check_weekly_scheduler "${noweekly}"

  local weeklynightly="${tmp}/weeklynightly"; _mk "${weeklynightly}"
  sed -i 's/^      profile: weekly$/      profile: nightly/' "${weeklynightly}/${WEEKLY_YML}"
  _case "a weekly scheduler calling the nightly profile fails" 1 check_weekly_scheduler "${weeklynightly}"

  local weeklyartifact="${tmp}/weeklyartifact"; _mk "${weeklyartifact}"
  sed -i 's/soak-core-weekly-${{ inputs.slot }}-/soak-core-weekly-/' "${weeklyartifact}/${LANE_YML}"
  _case "a weekly artifact name without the slot fails" 1 check_weekly_scheduler "${weeklyartifact}"

  # --- L9: every clause, broken in turn.
  local arms="${tmp}/arms"; _mk_arms "${arms}"
  _case "a table whose every arm is ported, run and compiled passes L9" 0 check_arms_are_accounted_for "${arms}"

  local unported="${tmp}/unported"; _mk_arms "${unported}"
  sed -i '/^S19\t/s/\tported\t/\tunported\t/' "${unported}/${ARMS_TSV}"
  sed -i '/^id = "S19"$/,/^arms/d' "${unported}/${PROFILE_DIR}/weekly.toml"
  _case "an unported row fails" 1 check_arms_are_accounted_for "${unported}"

  # The one finding of an unported scenario does not grow with its source: no
  # file, or a file no module names, adds nothing until a row says ported.
  _one_finding() { # _one_finding <root>
    local said
    said="$(FAILED=0; check_arms_are_accounted_for "$1" 2>&1 >/dev/null || true)"
    [[ "$(grep -c '^FAIL: ' <<<"${said}")" == 1 && "${said}" == *'1 arm(s) are still `unported`, in S19.'* ]] \
      || fail "not the one finding"
  }
  _case "an unported scenario with a compiled file is one finding" 0 _one_finding "${unported}"
  sed -i '/s19_replay/d' "${unported}/${SCENARIO_DIR}/mod.rs"
  _case "an unported scenario whose file no module names is one finding" 0 _one_finding "${unported}"
  rm -f "${unported}/${SCENARIO_DIR}/s19_replay.rs"
  _case "an unported scenario with no file is one finding" 0 _one_finding "${unported}"

  local notable="${tmp}/notable"; _mk_arms "${notable}"
  rm -f "${notable}/${ARMS_TSV}"
  _case "no arms table fails" 1 check_arms_are_accounted_for "${notable}"

  local droppedrow="${tmp}/droppedrow"; _mk_arms "${droppedrow}"
  sed -i '/^S90\tpad-9\t/d' "${droppedrow}/${ARMS_TSV}"
  sed -i 's/"pad-9", //' "${droppedrow}/${PROFILE_DIR}/weekly.toml"
  _case "an arm dropped from the table and its profile alike fails" 1 check_arms_are_accounted_for "${droppedrow}"

  local badstatus="${tmp}/badstatus"; _mk_arms "${badstatus}"
  sed -i '/^S90\tpad-9\t/s/\tported\t/\tPORTED\t/; /^S90\tpad-9\t/s/\tweekly\t/\t-\t/' "${badstatus}/${ARMS_TSV}"
  sed -i 's/"pad-9", //' "${badstatus}/${PROFILE_DIR}/weekly.toml"
  _case "a status that is neither ported nor unported fails" 1 check_arms_are_accounted_for "${badstatus}"

  # Red for its own clause and no other, so neither case leans on a neighbour.
  _only_finding() { # _only_finding <root> <text>
    local said
    said="$(FAILED=0; check_arms_are_accounted_for "$1" 2>&1 >/dev/null || true)"
    [[ "$(grep -c '^FAIL: ' <<<"${said}")" == 1 && "${said}" == *"$2"* ]] || fail "not the one finding"
  }
  _cells_finding() { _only_finding "$1" 'another number of cells'; }
  _twice_finding() { _only_finding "$1" 'more than once (s90/pad-10)'; }
  local badcells="${tmp}/badcells"; _mk_arms "${badcells}"
  sed -i '/^S90\tpad-9\t/s/$/\tone cell too many/' "${badcells}/${ARMS_TSV}"
  sed -i 's/"pad-9", //' "${badcells}/${PROFILE_DIR}/weekly.toml"
  _case "a row with another number of cells is its own finding" 0 _cells_finding "${badcells}"

  # One arm gone and another named twice: the count still meets its pin.
  local duplicate="${tmp}/duplicate"; _mk_arms "${duplicate}"
  sed -i '/^S90\tpad-9\t/s/pad-9/pad-10/' "${duplicate}/${ARMS_TSV}"
  sed -i 's/"pad-9", //' "${duplicate}/${PROFILE_DIR}/weekly.toml"
  _case "an arm named by two rows is its own finding" 0 _twice_finding "${duplicate}"

  local unrun="${tmp}/unrun"; _mk_arms "${unrun}"
  sed -i 's/, "rolling-outage"\]/]/' "${unrun}/${PROFILE_DIR}/weekly.toml"
  _case "a ported arm missing from a profile its row names fails" 1 check_arms_are_accounted_for "${unrun}"

  local rowless="${tmp}/rowless"; _mk_arms "${rowless}"
  sed -i 's/"stuck-row-sweep"/"stuck-row-sweep", "no-such-row"/' "${rowless}/${PROFILE_DIR}/nightly.toml"
  _case "a profile naming an arm with no row fails" 1 check_arms_are_accounted_for "${rowless}"

  local nomod="${tmp}/nomod"; _mk_arms "${nomod}"
  sed -i 's/^pub mod s06_row;/\/\/ pub mod s06_row;/' "${nomod}/${SCENARIO_DIR}/mod.rs"
  _case "a ported scenario whose file no module names fails" 1 check_arms_are_accounted_for "${nomod}"

  local strayfile="${tmp}/strayfile"; _mk_arms "${strayfile}"
  : > "${strayfile}/${SCENARIO_DIR}/s42_stray.rs"
  _case "a scenario file with no row fails" 1 check_arms_are_accounted_for "${strayfile}"

  local nofile="${tmp}/nofile"; _mk_arms "${nofile}"
  rm -f "${nofile}/${SCENARIO_DIR}/s06_row.rs"
  _case "a ported scenario with no file fails" 1 check_arms_are_accounted_for "${nofile}"

  # One ported row is enough to hold a scenario to its file.
  local halfported="${tmp}/halfported"; _mk_arms "${halfported}"
  sed -i '/\tfull-intake\t/s/\tported\t/\tunported\t/' "${halfported}/${ARMS_TSV}"
  sed -i 's/, "full-intake"//' "${halfported}/${PROFILE_DIR}/weekly.toml"
  rm -f "${halfported}/${SCENARIO_DIR}/s17_closed.rs"
  _two_findings() { # _two_findings <root>
    [[ "$(FAILED=0; check_arms_are_accounted_for "$1" 2>&1 >/dev/null | grep -c '^FAIL: ')" == 2 ]] \
      || fail "a missing file hid behind an unported row"
  }
  _case "a half-ported scenario with no file is its own finding" 0 _two_findings "${halfported}"

  # --- the landing window.
  local absent="${tmp}/absent"; _mk "${absent}"
  rm -rf "${absent}/tooling/soak"
  _case "L5 is inert while the profiles are absent" 0 check_profiles_nest "${absent}"
  _case "L6 is inert while the profiles are absent" 0 check_deadlines_agree "${absent}"

  if (( fails )); then
    echo "self-test: FAILED" >&2
    return 1
  fi
  if (( checked != SELF_TEST_FIXTURES )); then
    echo "self-test: ran ${checked} fixture(s), expected exactly ${SELF_TEST_FIXTURES}. A fixture was added or removed without moving the pin." >&2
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
  if [[ "${1:-}" == "--arms" ]]; then
    check_arms_are_accounted_for "${REPO_ROOT}"
    exit $?
  fi
  if [[ $# -gt 0 ]]; then
    echo "usage: $(basename "$0") [--arms | --self-test]" >&2
    exit 2
  fi

  run_all "${REPO_ROOT}"

  if (( BROKEN )); then
    echo >&2
    echo "This guard could not see the chain it checks. That is not a clean bill" >&2
    echo "of health: an extractor that stops matching reports every link as intact." >&2
    exit 2
  fi
  if (( FAILED )); then
    echo >&2
    echo "A soak rig nothing runs is the most expensive form of the failure mode" >&2
    echo "docs/CI_HARDENING_BACKLOG.md catalogues: written, reviewed, green on its" >&2
    echo "own fixtures, executed nowhere. See docs/SOAK_LANE.md." >&2
    exit 1
  fi
  log "OK — ci.yml drives the pr profile, each nightly slot is named, the artifact is self-tested, the gate stands before every upload and again in a step no reaping can skip, the profiles and deadlines agree, and every arm is ported."
}

main "$@"
