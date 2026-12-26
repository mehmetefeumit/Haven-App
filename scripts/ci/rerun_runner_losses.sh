#!/usr/bin/env bash
#
# Re-run the jobs a hosted-runner loss killed — and nothing else, ever.
#
# ## Why this exists
#
# CI run 32672237999 was 34 jobs green and one red, and the red one never
# reached a verdict. `E2E Integration Tests (Android) / e2e_integration` (job
# 97275651481) died nine seconds after `Phase 4/4 — Driving test` started, 23.5
# minutes into a 45-minute budget, on two runner-written lines: a shutdown
# signal and `The operation was canceled.` Every following step is `cancelled`
# or `skipped`; the suite reported nothing. There was no OOM, no disk pressure
# (103 GB free), no timeout and no concurrency cancellation, and the lane had
# passed in the four runs before it. The machine went away.
#
# Re-running exactly that job is the only honest response, and doing it by hand
# is what does not happen at 01:00.
#
# ## Why this is not a retry, and must never become one
#
# A retry re-rolls the dice on a failure. This re-runs a job that produced no
# result at all. That distinction is the entire safety argument, and it survives
# only while the admitted evidence stays the line the RUNNER writes as it is
# being taken down. tooling/e2e/ci/ios-flake-lib.sh states the same rule for the
# iOS lane and is worth re-reading before widening anything here: retrying
# anything else is how a reproducible failure becomes a green on the second
# attempt.
#
# So, four properties, each pinned by a `--self-test` fixture:
#
#   * TWO admitted classes and nothing else: a `failure` job whose log carries
#     ONE runner-written signature, matched ANCHORED to the start of a runner
#     log line — not as a substring (fixtures 6 and 7), and not merely preceded
#     by some timestamp, which a step printing a captured log satisfies (7b) —
#     and a `cancelled` job a host-wide egress block cost its runner (below).
#   * PER-JOB judgement. A run holding one genuine failure and one runner loss
#     re-runs the runner loss and leaves the genuine failure red (fixtures O2,
#     K2).
#   * FAIL CLOSED. Evidence that cannot be fetched, or arrives empty, is never a
#     runner loss — absence of evidence is not evidence (fixtures 8, 9, O3, K10,
#     K11, K15, R2, R5, R6).
#   * ONCE. Only the first attempt of a run is ever considered (A1-A5, O1, K17),
#     and a run a newer one has superseded is never re-run (R1, R4, R7).
#
# Measured, not assumed. Of the 74 failed jobs this repository produced between
# 2026-08-13 and 2026-08-23, 73 have a log the API still serves, and the
# anchored signature occurs in exactly ONE of them — the job above. (The
# seventy-fourth no longer returns a log at all, which is the fail-closed path
# rather than a verdict, and is why that path is not hypothetical.) Genuine
# failures end `##[error]Process completed with exit code N` or `##[error]The
# process '/usr/bin/sh' failed…`; a concurrency cancel ends `##[error]The
# operation was canceled.` alone. A step that runs out its `timeout-minutes`
# concludes `failure`, not `cancelled` (job 145314202302, fixture 4), so it
# meets this class, carries no shutdown line, and stays red.
#
# ## The second class: a host-wide egress block costs the runner its job
#
# A step that blocks the RUNNER HOST's outbound 80/443 — the iOS launch gate's
# pf block (run-launch-gate-ios.sh) and setup-network-guard.sh's block of TCP
# 80/443 on OUTPUT, both refusals when the losses below happened and both drops
# today — blocks the runner agent too. The listener renews its job
# lock over a new HTTPS connection every 60 s; when the block starves one,
# actions/runner's RenewJobRequestAsync (src/Runner.Listener/JobDispatcher.cs,
# v2.338.2, its run-service overload) reads `request.LockedUntil` from a
# `request` it never assigns, the renewal task faults, the listener abandons
# the job, and the job ends `cancelled` in the blocked step with no verdict.
# That chain is read from the runner's source and from correlation; no
# runner's own log has shown it. A refusal failed a renewal at once; a drop
# fails one only after about 320 s of unbroken block (docs/LAUNCH_GATE.md), so
# such a loss is rarer now, not ruled out. Measured over
# the 282 CI runs created 2026-11-14 to 2026-12-09: 19 jobs, every one in a
# step that installs such a block — 16 iOS launch gates, 2 Android launch
# gates, one E2E Core Flow (Android) — the first on 2026-11-16
# (docs/LAUNCH_GATE.md).
#
# What GitHub records for such a job is exactly what a concurrency cancel or a
# human leaves: conclusion `cancelled`, the running step `cancelled`, the
# runner's `The operation was canceled.`. The run's conclusion cannot tell them
# apart either: an attempt concludes `cancelled` when the run was cancelled AND
# when its first non-success job to finish was a cancelled one — 11 of the 18
# launch-gate cases. So the admitting evidence is structural, read by this
# script from the attempt's own job list, and every part must hold:
#
#   b1 the job is the attempt's ONLY `cancelled` job: a run-level cancel —
#      concurrency or a human — cancels every job in progress or queued;
#   b2 another job, created before this one ended, finished `success` or
#      `failure` strictly after it: a run-level cancel would have cancelled it.
#      A dependent job is created only once its needs complete, so a `verdict`
#      that runs after anything is excluded by `created_at` without being
#      named; equal timestamps (one-second resolution) never qualify (K5b,
#      K5d). b2 RESTS on one property of the watched workflows, pinned by
#      fixtures W5-W7c: every job whose `if:` can run past a cancellation
#      (`always()`, `cancelled()`, `failure()`) needs, directly, every job that
#      holds a declared step, so it cannot exist before such a job ends;
#   c  its FIRST cancelled step is a HOST_BLOCKED_STEPS entry marked `rerun`,
#      by the step name the API reports — a name fixtures W1-W4 derive from
#      the workflow files in both directions;
#   e  it ran less than its job cap minus one minute (K5e-K5g, the cap pinned
#      to the workflow files by W9): a job that ran out its job-level
#      `timeout-minutes` ends `cancelled` too, and that refusal holds whatever
#      the timeout's wording;
#   d  its log carries the runner's anchored `The operation was canceled.` and
#      no anchored job- or step-timeout line. The step line is observed (fixture
#      4); the job line is not, and is believed to be written only as an
#      annotation, so this check refuses it if it ever appears and nothing
#      relies on it.
#
# and a VETO that can only refuse, b3: the job's check-run annotations must be
# fetched and parsed, must carry the runner's `The operation was canceled.`
# (proof the list is populated), and must carry no concurrency cancel, no user
# cancel and no timeout. Rot direction, honestly: if GitHub reworded any of
# those annotations, b3 alone would admit what it should refuse — the UNSAFE
# way — which is why b1, b2 and e are the evidence that admits and b3 only
# ever adds a refusal. Over that survey b1+b2 alone already split the cases exactly: they
# admit all 19, and refuse all six run-level cancels whose one cancelled job,
# or whose launch gate cancelled mid-step, could otherwise pass for one.
#
# ## A superseded run is never re-run
#
# ci.yml's concurrency group is `${{ github.workflow }}-${{ github.ref }}` with
# `cancel-in-progress: true`. A re-run keeps the run's GITHUB_REF ("The
# workflow will also use the same `GITHUB_SHA` (commit SHA) and `GITHUB_REF`
# (git ref) of the original event",
# https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs),
# so its attempt evaluates to the same group, and a run entering a group with
# `cancel-in-progress` cancels the one in progress there
# (https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/control-workflow-concurrency).
# Re-running an old run could therefore cancel the newer run for the same ref
# and leave the newest commit without a verdict. That is derived from those two
# pages, not observed in this repository, and the guard is kept either way: no
# job is re-run while a later run of the same workflow, event and branch exists
# (for a pull_request run, of the same pull request), and an answer that cannot
# be had re-runs nothing. Both classes pass through it — the shutdown class had
# the same hazard before. A pull_request run that names no single open pull
# request (merged or closed before the run completed, or a fork's) cannot be
# placed: it is left red and the step exits 2 (R5). RESIDUAL HAZARD, not a red:
# a run created between that check and the re-run request is not seen, so the
# re-run goes ahead and can cancel it.
#
# ## Real losses this leaves red, for a person
#
# Two declared jobs lost in one attempt (b1); a loss with no job left running to
# outlive it (b2); a loss inside a step that is not declared — the Android
# gates' `Report egress observations` runs while the guard is still installed
# (c); a loss in the last minute of a job's budget, or of the smaller cap where
# two jobs share a step (e); a missing runner cancellation annotation (b3); a
# run in which someone re-ran a job before this fired (the listing holds
# another attempt); a superseded or unplaceable run (above); and the gate
# cancelled again on its own re-run (attempt 2 is never considered).

# ## Loop safety
#
# A sanctioned re-run creates attempt 2 of the SAME workflow run, and that
# attempt's completion fires `workflow_run` again — GitHub suppresses only the
# `requested` activity type on a re-run, not `completed`
# (https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#workflow_run).
# Refusing every attempt but the first is therefore what bounds this at one
# re-run per run; it is load-bearing, not belt-and-braces. `run_attempt` is a
# required property of the `workflow_run` payload, so an absent value means the
# caller is wrong about what it is passing — which is why the gate refuses it.
#
# ## Blast radius of one re-run
#
# `POST /repos/{owner}/{repo}/actions/jobs/{job_id}/rerun` is documented as
# "Re-run a job and its dependent jobs in a workflow run"
# (https://docs.github.com/en/rest/actions/workflow-runs). Dependents exist only
# for a job something `needs:` — in ci.yml that is `rust`, `rust-tooling`,
# `guards`, `gradle-deps` and `relay-image`, and every job is one of
# `verdict`'s. Whatever
# needed them was skipped when they failed, so re-running those too is the
# correct result rather than collateral. A ci.yml E2E lane's one dependent is
# `verdict`, which a re-run of the lane must re-judge.
#
# Soak Nightly does, and both of its cases are intended. `file-issue` needs
# `core`, and runs INSIDE the soak run while this workflow fires only once the
# whole run has completed — so a slot the runner lost has already been filed
# as `no-verdict` by the time its re-run exists, and attempt 2 re-runs the slot
# AND `file-issue` (PLAN §8 OQ-I: such an issue may be stale on a re-run night).
# A lost `prepare` re-runs the WHOLE run, since every slot and `file-issue`
# need it; that is safe because `prepare` derives each slot's seed from the
# run's `created_at`, which a re-run keeps, so attempt 2 repeats the same
# experiment under the same run id. A soak slot's own red — any rc the rig
# returns — ends `Process completed with exit code N` like every genuine
# failure and is never re-run: a 135-minute schedule is never re-rolled.
#
# UNMEASURED, and left that way on purpose: what a SECOND `…/rerun` POST does
# once an earlier one in the same pass has already opened attempt 2. Either it
# opens a further attempt — still one re-run per qualifying job, every one of
# which the attempt gate then refuses — or it answers 403, which this script
# reports as its OWN failure and exits 2 on (fixture O4), never as a verdict.
# Both are loud and neither re-runs anything twice. Over the measured history of
# 74 failed jobs the signature qualified exactly one, so the case has not arisen.
#
# ## Usage
#
#   scripts/ci/rerun_runner_losses.sh              # driven by rerun-runner-losses.yml
#   scripts/ci/rerun_runner_losses.sh --classify <job-log>   # the shutdown class only
#   scripts/ci/rerun_runner_losses.sh --self-test  # offline; loopback only
#
# `--self-test` drives the REAL `curl` against a 127.0.0.1 server it starts
# itself, and reads the workflow files of this checkout, so it needs curl,
# python3, jq and git. A missing one is reported as a
# named FAILED fixture — never as a skip, because a stub nobody checked is what
# this gate exists to stop reporting green.
#
# Environment (the orchestrating run):
#   GH_TOKEN                  token carrying `actions: write` and `checks: read`
#   GITHUB_REPOSITORY         owner/repo
#   HAVEN_RERUN_RUN_ID        github.event.workflow_run.id
#   HAVEN_RERUN_RUN_ATTEMPT   github.event.workflow_run.run_attempt
#
# Exit codes:
#   0  every failed and cancelled job was judged and the decisions were reported
#   1  --classify only: this log is NOT a runner loss (leave the job red)
#   2  misconfiguration, the API refused a request this script had to make, or
#      a pull_request run names no single open pull request; every decision is
#      reported first, and nothing it could not judge is re-run

set -euo pipefail

SCRIPT_NAME="rerun_runner_losses"

misconfig() { printf '%s: %s\n' "${SCRIPT_NAME}" "$*" >&2; exit 2; }

# ---------------------------------------------------------------------------
# The one admitted signature
# ---------------------------------------------------------------------------

# Defined HERE and nowhere else in the repository — fixture P2 re-derives that
# by scanning the tree, and the workflow never names it because this script
# writes it into the annotation itself. A second copy is not a style problem: it
# is a copy that can be narrowed, widened or corrected on its own, and a
# classifier whose signature disagrees with the string its caller claims to look
# for is worse than no classifier.
#
# Only the runner writes this line, and only while being taken down. Rot
# direction, stated because nothing hermetic can pin a literal owned by the
# Actions runner: if GitHub changes the wording, nothing matches, nothing is
# re-run, and runner losses simply stay red — noisier, never quieter. The unsafe
# direction (a literal that starts matching genuine failures) is not reachable
# from a wording change, only from someone editing this line.
#
# A step CAN forge the line: `::error::…` emitted by a job renders in the log
# exactly like a runner-written `##[error]…`. The consequence is bounded and
# uninteresting — a job wins itself one re-run, which anyone able to push to the
# branch already has for free — and nothing in this repository prints the phrase
# (fixture P2), so no accident produces it.
readonly RUNNER_SHUTDOWN_SIGNATURE='##[error]The runner has received a shutdown signal'

# Every line of a job log fetched from the API is `<RFC3339 timestamp> <text>`.
# Requiring the timestamp is what turns "the log contains the signature" into
# "the runner emitted the signature": with no anchor, a step that merely PRINTS
# the string — a grep pattern echoed by `##[group]Run …`, a diagnostic, this
# file quoted into a log — satisfies a substring match, `##[error]` prefix and
# all. Fixture 7 is that exact line and must not qualify.
readonly LOG_TIMESTAMP_RE='[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]+Z'

# ERE-escape, so the signature keeps exactly one definition: `##[error]` is a
# bracket expression to `grep -E`, and hand-writing an escaped second copy is
# precisely the drift the single definition exists to prevent.
_ere_escape() { printf '%s' "$1" | sed 's/[][\\.^$*+?(){}|]/\\&/g'; }

runner_loss_line_re() {
  printf '^%s %s' "${LOG_TIMESTAMP_RE}" "$(_ere_escape "${RUNNER_SHUTDOWN_SIGNATURE}")"
}

# runner_loss_log_qualifies <log> — 0 (true) iff this log carries the admitted
# runner-shutdown line. An absent or empty log returns 1: it cannot show a
# runner loss it does not contain, and "we could not read it" must never be the
# benign case (the rule scan-logs-for-secrets.sh had to learn the hard way).
#
# Reads the file directly rather than through a pipe: under `pipefail` a
# `producer | grep -q` reports FAILURE on a SUCCESSFUL match once grep exits
# early and the producer takes SIGPIPE — a fault invisible on fixtures and
# visible only on a multi-megabyte CI log.
runner_loss_log_qualifies() {
  local log="${1:-}"
  [[ -s "${log}" ]] || return 1
  LC_ALL=C grep -aqE -- "$(runner_loss_line_re)" "${log}"
}

# classify_log <log> — prints `<verdict><TAB><reason>` and returns 0 only for a
# runner loss. The reason reaches the step summary, so each path says what was
# actually observed: "we never read the log" and "the log says this failed on
# its own" are different facts and must not share a sentence.
classify_log() {
  local log="${1:-}"
  if [[ ! -f "${log}" ]]; then
    printf 'not-proven\tits log could not be fetched, so nothing was judged\n'
    return 1
  fi
  if [[ ! -s "${log}" ]]; then
    printf 'not-proven\tits log arrived empty, so nothing was judged\n'
    return 1
  fi
  if runner_loss_log_qualifies "${log}"; then
    printf 'runner-loss\tthe runner was shut down mid-job; the job reached no verdict\n'
    return 0
  fi
  printf 'not-proven\tno runner-shutdown line — this failure is the job'\''s own\n'
  return 1
}

# rerun_attempt_allowed <attempt> — 0 (true) only for the very first attempt of
# a run. String equality on purpose: the payload carries an integer, so anything
# that is not exactly `1` is either a later attempt we must never chain from or
# a caller we cannot trust.
rerun_attempt_allowed() { [[ "${1:-}" == "1" ]]; }

# ---------------------------------------------------------------------------
# The second class: a cancelled job a host-wide egress block cost its runner
# ---------------------------------------------------------------------------

# The steps that block the runner HOST's outbound 80/443, by the name the jobs
# API reports, each marked with what a cancellation there gets: `rerun` is the
# second class, `leave` stays red for a human. Fixtures W1-W4 derive the set
# from .github/workflows in both directions — every step an installer below
# matches is listed, and every step carrying a listed name installs one — so a
# rename, a new blocked lane or a name reused elsewhere fails the guard rather
# than switching a lane on or off unseen. The scope is the block, not the
# launch gate (docs/LAUNCH_GATE.md); narrowing it back to the two gates is
# marking the last five rows `leave`. The Android lanes of tooling/e2e/lanes.json
# are read as `lane.sh render` writes them, one job per row, since the template
# holds neither a row's step name nor its cap.
#
# The middle field is the SMALLEST job `timeout-minutes` among the jobs holding
# that step (fixture W9 derives it), because a job that ran out its job cap
# ends `cancelled` too, and what the server writes for that is not shown to
# reach the log: a cancelled job that ran within a minute of the cap is left
# red. The error is on the safe side — a real loss in the last minute of a
# job's budget, or of the smaller cap where two jobs share a step, stays red.
readonly -a HOST_BLOCKED_STEPS=(
  'rerun|360|Launch the candidate offline'                   # launch-gate-ios.yml
  'rerun|163|Run the launch gate on the emulator'            # launch-gate-android.yml, API 34 178, API 35 163
  'rerun|141|Run e2e_combined on the emulator'               # e2e-android.yml, poll 141, live-sync 157
  'rerun|110|Run the provider-toggle proof on the emulator'  # e2e-location-provider-toggle.yml
  'rerun|112|Drive behind the egress guard'                  # e2e-android-lanes.yml, rows with egress-guard
  'rerun|118|Run e2e_profile_sharing on the emulator'        # e2e-profile.yml
  'rerun|134|Run e2e_profile_ui_photo on the emulator'       # e2e-profile.yml
)

# What installs such a block, as a step spells it: Python regular expressions,
# read only by the W fixtures. setup-network-guard.sh has one mode, and its
# `install` puts a DROP of TCP 80/443 (a REJECT until 2026-12-12) on the
# host's OUTPUT chain for every uid; run-launch-gate-ios.sh blocks with pf whenever it is handed a simulator
# rather than `--release-egress` or `--self-test`. app-egress-gate.sh filters
# inside the emulator and run-b9-network-reconnect.sh only the relay's port,
# so neither starves the runner agent and neither is listed.
readonly -a HOST_BLOCK_INSTALLERS=(
  'tooling/e2e/ci/setup-network-guard\.sh install\b'
  'tooling/e2e/ci/run-launch-gate-ios\.sh +[^-\s]'
)

# The runner writes this message as an annotation and, behind `##[error]`, as
# the log line, so it is defined once.
readonly RUNNER_CANCEL_MESSAGE='The operation was canceled.'
readonly RUNNER_CANCEL_LINE="##[error]${RUNNER_CANCEL_MESSAGE}"

# These only ever refuse, and matching more is the safe direction. The step
# literal is GitHub's (job 145314202302, fixture 4), in the job log. The job
# literal is NOT observed in this repository: no job in the survey ran out its
# job cap, and actions/runner v2.338.2's sources do not contain it, so it is
# believed to be a server-written annotation, with the log carrying only the
# runner's `The operation was canceled.`. Both are therefore refused anywhere
# after an anchored `##[error]` in the log (fixtures 3, 4, K8, K9) AND anywhere
# in an annotation (K14b); neither is what the second class relies on for a
# job timeout — the elapsed-time refusal in HOST_BLOCKED_STEPS is, because a
# reworded message would slip past both.
readonly JOB_TIMEOUT_PHRASE='has exceeded the maximum execution time'
readonly STEP_TIMEOUT_PHRASE='has timed out after'

# The annotations the server writes on a job a run-level cancel took, verified
# on run 45793786476 (concurrency) and run 45012923371 (a user). Matched on
# these fixed prefixes only, and never echoed: the user one names the user.
readonly CONCURRENCY_CANCEL_PREFIX='Canceling since a higher priority waiting request'
readonly USER_CANCEL_PREFIX='The run was canceled by'

_anchored_error_re() { # <ERE for what follows `##[error]`>
  printf '^%s %s%s' "${LOG_TIMESTAMP_RE}" "$(_ere_escape '##[error]')" "$1"
}

# cancelled_jobs_rows <jobs-json> <attempt> — one row per `cancelled` job,
# fields split by US (0x1f), because a job with no cancelled step has an empty
# field that a whitespace IFS would swallow: id, name, its first cancelled step, how many jobs of the attempt were cancelled
# (b1), how many other jobs prove the run was not cancelled when it ended (b2),
# how many seconds it ran (-1 when that cannot be read), and how many jobs of
# the listing belong to another attempt. A timestamp in any other shape than
# the API's is not compared: string order is time order only for that one
# shape.
cancelled_jobs_rows() {
  jq -r --arg attempt "$2" '
    def ts: type == "string" and test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$");
    [.[].jobs[]] as $all
    | [$all[] | select(.conclusion == "cancelled")] as $cancelled
    | ([$all[] | select((.run_attempt | tostring) != $attempt)] | length) as $foreign
    | $cancelled[] as $j
    | [ $j.id, $j.name,
        ([$j.steps[]? | select(.conclusion == "cancelled")] | sort_by(.number) | .[0].name // ""),
        ($cancelled | length),
        (if ($j.completed_at | ts) then
           [$all[] | select(.id != $j.id
              and (.conclusion == "success" or .conclusion == "failure")
              and (.created_at | ts) and (.completed_at | ts)
              and .created_at < $j.completed_at and .completed_at > $j.completed_at)]
           | length
         else 0 end),
        (if ($j.started_at | ts) and ($j.completed_at | ts) then
           ($j.completed_at | fromdateiso8601) - ($j.started_at | fromdateiso8601)
         else -1 end),
        $foreign ]
    | map(tostring) | join("\u001f")' "$1"
}

# blocked_step_decision <step> — prints `<decision> <job-cap-minutes>` for a
# listed step.
blocked_step_decision() {
  local row rest
  for row in "${HOST_BLOCKED_STEPS[@]}"; do
    rest="${row#*|}"
    if [[ "${rest#*|}" == "$1" ]]; then
      printf '%s %s\n' "${row%%|*}" "${rest%%|*}"
      return 0
    fi
  done
  return 1
}

# judge_cancellation_shape <first-cancelled-step> <b2-count> <elapsed-s> — c,
# b2, then the job cap; b1 is judged once per attempt by main. Every judge_* prints
# `<verdict><TAB><reason>` like classify_log, and returns 0 only to admit.
judge_cancellation_shape() {
  local step="$1" overlap="$2" elapsed="$3" decision='' cap=''
  if [[ -z "${step}" ]]; then
    printf 'not-proven\tno step of it was cancelled, so no blocked step was cut short\n'
    return 1
  fi
  read -r decision cap < <(blocked_step_decision "${step}" || true) || true
  case "${decision}" in
    rerun) ;;
    leave)
      # shellcheck disable=SC2016 # Markdown backticks, not an expansion
      printf 'not-proven\tcancelled in `%s`, a blocked step left to a human\n' "${step}"
      return 1 ;;
    *)
      # shellcheck disable=SC2016 # Markdown backticks, not an expansion
      printf 'not-proven\tcancelled in `%s`, which is not a declared egress-blocked step\n' "${step}"
      return 1 ;;
  esac
  if [[ ! "${overlap}" =~ ^[1-9][0-9]*$ ]]; then
    printf 'not-proven\tno job queued or running when it ended went on to a result, so a run-level cancel is not ruled out\n'
    return 1
  fi
  if [[ ! "${elapsed}" =~ ^[0-9]+$ ]]; then
    printf 'not-proven\tits start or end time could not be read, so a job timeout is not ruled out\n'
    return 1
  fi
  if ((elapsed >= (cap - 1) * 60)); then
    printf 'not-proven\tit ran to within a minute of the smallest job cap for this step, so a job timeout is not ruled out\n'
    return 1
  fi
  return 0
}

# judge_cancel_annotations <annotations-json> — b3. Returns 0 when nothing
# vetoes, 1 on a veto, 3 when the list could not be read: that last is the API
# not answering a request this judgement needed, which main makes loud — a
# token without `checks: read` must not read as a tidy refusal.
judge_cancel_annotations() {
  local f="$1" found=''
  if [[ ! -s "${f}" ]]; then
    printf 'not-proven\tits annotations could not be fetched, so nothing was judged\n'
    return 3
  fi
  found="$(jq -r --arg cancel "${RUNNER_CANCEL_MESSAGE}" \
              --arg conc "${CONCURRENCY_CANCEL_PREFIX}" --arg user "${USER_CANCEL_PREFIX}" \
              --arg jt "${JOB_TIMEOUT_PHRASE}" --arg st "${STEP_TIMEOUT_PHRASE}" '
    [.[][] | .message | strings] as $m
    | if ($m | any(startswith($conc))) then "concurrency"
      elif ($m | any(startswith($user))) then "user"
      elif ($m | any(contains($jt) or contains($st))) then "timeout"
      elif ($m | any(. == $cancel)) then "runner"
      else "none" end' "${f}" 2>/dev/null)" || found=''
  case "${found}" in
    runner) return 0 ;;
    concurrency)
      printf 'not-proven\tits annotations record a concurrency cancel\n'
      return 1 ;;
    user)
      printf 'not-proven\tits annotations record a user cancelling the run\n'
      return 1 ;;
    timeout)
      printf 'not-proven\tits annotations record a timeout, which is a result\n'
      return 1 ;;
    none)
      # shellcheck disable=SC2016 # Markdown backticks, not an expansion
      printf 'not-proven\tits annotations carry no runner `%s`, so they cannot be shown complete\n' \
        "${RUNNER_CANCEL_MESSAGE}"
      return 1 ;;
    *)
      printf 'not-proven\tits annotations did not parse, so nothing was judged\n'
      return 3 ;;
  esac
}

# judge_cancel_log <log> — d. Read from the file for the reason
# runner_loss_log_qualifies gives.
judge_cancel_log() {
  local log="${1:-}"
  if [[ ! -f "${log}" ]]; then
    printf 'not-proven\tits log could not be fetched, so nothing was judged\n'
    return 1
  fi
  if [[ ! -s "${log}" ]]; then
    printf 'not-proven\tits log arrived empty, so nothing was judged\n'
    return 1
  fi
  if LC_ALL=C grep -aqE -- "$(_anchored_error_re ".*$(_ere_escape "${JOB_TIMEOUT_PHRASE}")")" "${log}"; then
    printf 'not-proven\tits log records a job timeout — the job ran out its budget, which is a result\n'
    return 1
  fi
  if LC_ALL=C grep -aqE -- "$(_anchored_error_re ".*$(_ere_escape "${STEP_TIMEOUT_PHRASE}")")" "${log}"; then
    printf 'not-proven\tits log records a step timeout — the step ran out its budget, which is a result\n'
    return 1
  fi
  if ! LC_ALL=C grep -aqE -- "$(_anchored_error_re "$(_ere_escape "${RUNNER_CANCEL_MESSAGE}")")" "${log}"; then
    printf 'not-proven\tno runner-written cancellation line in its log\n'
    return 1
  fi
  printf 'egress-loss\tthe runner lost the job inside a host-wide egress block; the job reached no verdict\n'
  return 0
}

# ---------------------------------------------------------------------------
# The run
# ---------------------------------------------------------------------------

# Both sinks, always. Measured 2026-09-21: the step of run 35541175084 judged
# thirteen failed jobs and wrote NOTHING between its `##[endgroup]` and `Post job
# cleanup` — every line had gone to the step summary, which no REST endpoint
# serves, so the record of what was judged existed only as a web page. The log is
# the copy `gh run view --log` and the log scanner can read.
summary() {
  printf '%s\n' "$*"
  [[ -z "${GITHUB_STEP_SUMMARY:-}" ]] || printf '%s\n' "$*" >>"${GITHUB_STEP_SUMMARY}"
}

# failed_jobs_tsv <jobs-json> — `id<TAB>name` for every job the run reports as
# `failure`, the shutdown class's candidates. The runner-loss job of run
# 32672237999 is reported as `failure` (its killed step is `failure`, the rest
# `cancelled`/`skipped`). A `cancelled` job is what a concurrency cancel and a
# human pressing the button leave too, so it is never judged by this class's
# log alone: cancelled_jobs_rows feeds the second class, whose structural
# evidence is what tells those apart.
failed_jobs_tsv() {
  jq -r '.[].jobs[] | select(.conclusion == "failure") | [.id, .name] | @tsv' "$1"
}

# fetch_job_log <repo> <job-id> <dest> — the plain-text log of ONE job.
#
# curl, not `gh api`: log bodies carry terminal escape sequences, which gh
# refuses to emit without `--allow-escape-sequences` — a flag whose presence
# depends on the runner image's gh version, so a version skew would silently
# switch this whole feature off. `-L` follows the documented 302 to the
# short-lived signed URL; `-f` turns an HTTP error into a non-zero exit and
# leaves no file, which is exactly the fail-closed input classify_log expects.
#
# Named so the C fixtures measure THESE flags against the real binary instead of
# a retyped approximation. The two bounds are not politeness: without them one
# stalled connection eats the whole 15-minute budget rerun-runner-losses.yml
# gives this job, the job is cancelled, and every judgement it had already made
# is lost along with the annotation. A log that has not arrived in 60 s is the
# fail-closed `not-proven` case, which leaves a job red — the safe direction.
readonly -a CURL_FETCH_FLAGS=(-fsSL --connect-timeout 15 --max-time 60)

fetch_job_log() {
  curl "${CURL_FETCH_FLAGS[@]}" \
    -H "Authorization: Bearer ${GH_TOKEN}" \
    -H 'Accept: application/vnd.github+json' \
    -H 'X-GitHub-Api-Version: 2022-11-28' \
    "https://api.github.com/repos/${1}/actions/jobs/${2}/logs" -o "${3}"
}

request_rerun() {
  gh api --method POST "repos/${1}/actions/jobs/${2}/rerun" --silent
}

# fetch_annotations <repo> <job-id> <dest> — the job's check-run annotations
# (the job id is its check run's id), every page, as an array of pages.
fetch_annotations() {
  gh api --paginate --slurp "repos/${1}/check-runs/${2}/annotations?per_page=100" >"${3}" 2>/dev/null
}

# run_supersession <repo> <run-id> <work-dir> — 0 when no later run of the same
# workflow, event and branch exists (for a pull_request run, of the same pull
# request), 1 when one does, 2 when the API did not answer, 3 when a
# pull_request run names no single open pull request — the API lists only open
# ones, so a pull request merged or closed before the run completed, or a
# fork's, leaves nothing to compare. Branch names
# repeat across pull requests here (one branch has carried three), so a
# pull_request run must name exactly one pull request, and a later run on the
# branch that names none — a closed pull request's — counts as possibly the
# same one. The first page of the branch's runs is newest first and must reach
# back to this run itself, or a later run could sit on a page not read.
run_supersession() {
  local repo="$1" run_id="$2" work="$3" wf='' event='' branch='' number='' prs='' found=''
  gh api "repos/${repo}/actions/runs/${run_id}" >"${work}/run.json" 2>/dev/null || return 2
  jq -r '[.workflow_id, .event, .head_branch, .run_number,
          ([.pull_requests[]?.number | tostring] | join(","))] | @tsv' \
    "${work}/run.json" >"${work}/run.tsv" 2>/dev/null || return 2
  IFS=$'\t' read -r wf event branch number prs <"${work}/run.tsv" || return 2
  [[ "${wf}" =~ ^[0-9]+$ && "${number}" =~ ^[0-9]+$ && -n "${event}" && -n "${branch}" ]] \
    || return 2
  if [[ "${event}" == pull_request && ! "${prs}" =~ ^[0-9]+$ ]]; then
    return 3
  fi
  gh api -X GET "repos/${repo}/actions/workflows/${wf}/runs" \
    -f branch="${branch}" -f event="${event}" -f per_page=100 \
    >"${work}/runs.json" 2>/dev/null || return 2
  found="$(jq -r --argjson id "${run_id}" --argjson n "${number}" \
              --arg event "${event}" --arg pr "${prs}" '
    .workflow_runs as $r
    | if ($r | any(.id == $id)) | not then "unknown"
      elif [$r[] | select(.run_number > $n)
              | select($event != "pull_request"
                       or (.pull_requests | length) == 0
                       or any(.pull_requests[]; (.number | tostring) == $pr))]
           | length > 0
      then "superseded" else "current" end' "${work}/runs.json" 2>/dev/null)" || return 2
  case "${found}" in
    current) return 0 ;;
    superseded) return 1 ;;
    *) return 2 ;;
  esac
}

main() {
  local repo="${GITHUB_REPOSITORY:-}" run_id="${HAVEN_RERUN_RUN_ID:-}"
  local attempt="${HAVEN_RERUN_RUN_ATTEMPT:-}"
  [[ -n "${repo}" && -n "${run_id}" ]] \
    || misconfig 'GITHUB_REPOSITORY and HAVEN_RERUN_RUN_ID are required'
  command -v jq >/dev/null 2>&1 || misconfig 'jq is required'

  summary "### Runner-loss re-runs — run ${run_id}, attempt ${attempt:-<unset>}"
  summary ''

  if ! rerun_attempt_allowed "${attempt}"; then
    summary 'Nothing considered: only the first attempt of a run may be re-run,' \
            'and a sanctioned re-run reports itself here as a later attempt.'
    return 0
  fi

  local work
  work="$(mktemp -d)"
  # shellcheck disable=SC2064  # expand now: the trap must not depend on a live var
  trap "rm -rf '${work}'" EXIT

  # `filter=latest` is redundant while the attempt gate above holds — attempt 1
  # IS the latest — and is sent anyway so the query never depends on that.
  gh api --paginate --slurp \
    "repos/${repo}/actions/runs/${run_id}/jobs?filter=latest&per_page=100" \
    >"${work}/jobs.json" \
    || misconfig "could not list the jobs of run ${run_id}"

  # Materialised rather than streamed from a process substitution, because a jq
  # that fails there is indistinguishable from a run with no failed jobs — and
  # "nothing failed" is the one wrong answer this script must never give itself.
  failed_jobs_tsv "${work}/jobs.json" >"${work}/failed.tsv" \
    || misconfig "could not read the job list of run ${run_id}"
  cancelled_jobs_rows "${work}/jobs.json" "${attempt}" >"${work}/cancelled.rows" \
    || misconfig "could not read the job list of run ${run_id}"

  # `admit` holds `id<TAB>name<TAB>reason` until the supersession check below
  # has answered for the whole run.
  local -a admit=() rerun=() left=()
  local id name verdict log ann step ncancelled overlap elapsed foreign rc
  local refused=0 unanswered=0 unplaced=0 not_considered=''
  while IFS=$'\t' read -r id name; do
    [[ -n "${id}" ]] || continue
    log="${work}/${id}.log"
    fetch_job_log "${repo}" "${id}" "${log}" || rm -f "${log}"
    if verdict="$(classify_log "${log}")"; then
      admit+=("${id}"$'\t'"${name}"$'\t'"${verdict#*$'\t'}")
    else
      left+=("${name} — ${verdict#*$'\t'}")
    fi
  done <"${work}/failed.tsv"

  while IFS=$'\x1f' read -r id name step ncancelled overlap elapsed foreign; do
    [[ -n "${id}" ]] || continue
    # Judged for the attempt, not per job, and said once: a run-level cancel
    # leaves dozens of cancelled jobs, and one line each would bury the rest.
    if [[ "${foreign}" != 0 ]]; then
      not_considered='No cancelled job considered: the job list holds jobs of another attempt, so it does not describe the attempt judged here.'
      break
    fi
    if [[ "${ncancelled}" != 1 ]]; then
      not_considered="No cancelled job considered: ${ncancelled} jobs of this attempt were cancelled, which is what a run-level cancel (concurrency or a human) leaves."
      break
    fi
    if ! verdict="$(judge_cancellation_shape "${step}" "${overlap}" "${elapsed}")"; then
      left+=("${name} — ${verdict#*$'\t'}")
      continue
    fi
    ann="${work}/${id}.annotations.json"
    fetch_annotations "${repo}" "${id}" "${ann}" || rm -f "${ann}"
    rc=0
    verdict="$(judge_cancel_annotations "${ann}")" || rc=$?
    if ((rc != 0)); then
      left+=("${name} — ${verdict#*$'\t'}")
      ((rc != 3)) || unanswered=1
      continue
    fi
    log="${work}/${id}.log"
    fetch_job_log "${repo}" "${id}" "${log}" || rm -f "${log}"
    if verdict="$(judge_cancel_log "${log}")"; then
      admit+=("${id}"$'\t'"${name}"$'\t'"${verdict#*$'\t'}")
    else
      left+=("${name} — ${verdict#*$'\t'}")
    fi
  done <"${work}/cancelled.rows"

  local supersession=0 entry reason
  if ((${#admit[@]} > 0)); then
    run_supersession "${repo}" "${run_id}" "${work}" || supersession=$?
  fi
  for entry in "${admit[@]}"; do
    IFS=$'\t' read -r id name reason <<<"${entry}"
    case "${supersession}" in
      0)
        if request_rerun "${repo}" "${id}"; then
          rerun+=("${name} — ${reason}")
        else
          # Judged actionable and the API would not act: that is this script
          # failing, not a verdict, so it is reported AND made red below.
          left+=("${name} — classified as a runner loss, but the re-run was refused")
          refused=1
        fi
        ;;
      1)
        left+=("${name} — classified as a runner loss, but a newer run for the same ref exists, and a re-run would join its concurrency group")
        ;;
      3)
        left+=("${name} — classified as a runner loss, but the run names no single open pull request, so whether a newer run for the same pull request exists cannot be established, and it was not re-run")
        unplaced=1
        ;;
      *)
        left+=("${name} — classified as a runner loss, but whether a newer run for the same ref exists could not be established, so it was not re-run")
        unanswered=1
        ;;
    esac
  done

  summary "Failed jobs are re-run only when the log carries \`${RUNNER_SHUTDOWN_SIGNATURE}\`."
  summary "Cancelled jobs are re-run only when the job is the attempt's one cancelled job," \
          'a job queued or running when it ended went on to a result, its first cancelled' \
          'step is a declared egress-blocked step, it ended more than a minute short of the' \
          'smallest job cap for that step, its annotations carry the runner'\''s' \
          "\`${RUNNER_CANCEL_MESSAGE}\` and no concurrency, user or timeout annotation, and its log carries" \
          "\`${RUNNER_CANCEL_LINE}\` and no timeout line."
  summary 'Neither is re-run while a newer run for the same ref exists.'
  summary ''
  if ((${#rerun[@]} == 0 && ${#left[@]} == 0)) && [[ -z "${not_considered}" ]]; then
    summary 'No failed or cancelled jobs in this run.'
  fi
  if [[ -n "${not_considered}" ]]; then
    summary "${not_considered}"
    summary ''
  fi
  if ((${#rerun[@]} > 0)); then
    summary "**Re-run (${#rerun[@]})**"
    for entry in "${rerun[@]}"; do summary "- ${entry}"; done
    summary ''
  fi
  if ((${#left[@]} > 0)); then
    summary "**Left red (${#left[@]})**"
    for entry in "${left[@]}"; do summary "- ${entry}"; done
    summary ''
  fi

  ((refused == 0)) || misconfig 'a sanctioned re-run was refused by the API'
  ((unanswered == 0)) \
    || misconfig 'the API did not answer a request a judgement needed; what it blocked was left red'
  ((unplaced == 0)) \
    || misconfig 'a runner loss in a pull_request run that names no single open pull request was left red: whether a newer run for the same pull request exists cannot be established'
}

# ---------------------------------------------------------------------------
# --self-test — offline. No gh, no runner, no packet past 127.0.0.1.
# ---------------------------------------------------------------------------

# Pinned by equality against the fixtures that actually ran, because a fixture
# that stops running is the one way a deleted fixture reports success.
readonly SELF_TEST_FIXTURES=104

# The shutdown line below is the ONLY re-typed copy of the signature in this
# repository, and it is re-typed on purpose: these are the bytes CI run
# 32672237999 actually produced for job 97275651481, copied from
# `GET /actions/jobs/97275651481/logs`. Fixture P1 asserts the pinned constant
# is still a substring of them, so a constant edited on its own fails here
# instead of quietly matching nothing for the rest of the repository's life.
_verbatim_runner_loss_log() {
  cat <<'EOF'
2026-08-23T23:29:56.1158980Z Phase 4/4 — Driving test on emulator-5554 (timeout 10m, connect-watchdog 120s, up to 3 attempt(s))...
2026-08-23T23:30:05.6454212Z ##[group]Run docker logs strfry > /tmp/strfry.log 2>&1 || true
2026-08-23T23:30:05.7050585Z ##[error]The runner has received a shutdown signal. This can happen when the runner service is stopped, or a manually started runner is canceled.
2026-08-23T23:30:07.8622575Z ##[error]The operation was canceled.
2026-08-23T23:30:07.9918865Z Cleaning up orphan processes
EOF
}

self_test() {
  local tmp fails=0 n=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  # The ONE counter every fixture goes through, so the pin above cannot drift
  # from the fixtures that ran. `<detail>` is a file printed only on failure:
  # the old harness swallowed the driven script's output, and a fixture that
  # fails without evidence cost an hour when `jq is required` was the whole
  # story.
  _ok() { # <0-if-passed> <label> [detail-file]
    n=$((n + 1))
    if [[ "$1" == 0 ]]; then
      printf '  PASS %s\n' "$2"
      return 0
    fi
    printf '  FAIL %s\n' "$2" >&2
    [[ -z "${3:-}" || ! -s "${3:-}" ]] || sed 's/^/        | /' "$3" >&2
    fails=1
    return 0
  }

  _expect() { # <want-rc> <label> <log>
    local want="$1" label="$2" log="$3" got=0
    classify_log "${log}" >/dev/null 2>&1 || got=$?
    if [[ "${got}" == "${want}" ]]; then
      _ok 0 "${label}"
    else
      _ok 1 "${label} (want rc=${want}, got rc=${got})"
    fi
  }

  printf 'self-test: %s\n' "${SCRIPT_NAME}"
  printf -- '--- classification ---\n'

  # (1) THE CASE THIS EXISTS FOR. Verbatim bytes from job 97275651481.
  _verbatim_runner_loss_log >"${tmp}/runner-loss.log"
  _expect 0 '(1) the CI run 32672237999 runner loss is re-run' "${tmp}/runner-loss.log"

  # (2) A GENUINE TEST FAILURE — the shape every red E2E lane has: the step
  #     exits non-zero and the runner reports the process, never itself.
  printf '%s\n' \
    '2026-08-23T20:06:30.1000000Z 00:41 +7 -1: e2e_permission_revocation [E]' \
    '2026-08-23T20:06:30.2000000Z   Expected: <2>  Actual: <1>' \
    "2026-08-23T20:06:34.7277270Z ##[error]The process '/usr/bin/sh' failed with exit code 1" \
    >"${tmp}/test-failure.log"
  _expect 1 '(2) a genuine test failure is left red' "${tmp}/test-failure.log"

  # (3) A JOB-LEVEL TIMEOUT line in the log. A lane that cannot finish inside
  #     its budget has produced a result; re-running it hides that for another
  #     45 minutes. This line's place in the log is NOT observed — the job
  #     timeout is believed to be a server-written annotation — so this pins
  #     only that the line, if it appears, refuses.
  printf '%s\n' \
    '2026-08-23T23:50:00.1000000Z Phase 4/4 — Driving test on emulator-5554' \
    '2026-08-23T23:51:00.2000000Z ##[error]The job running on runner GitHub Actions 5 has exceeded the maximum execution time of 45 minutes.' \
    '2026-08-23T23:51:00.3000000Z ##[error]The operation was canceled.' \
    >"${tmp}/job-timeout.log"
  _expect 1 '(3) a job-level timeout is left red' "${tmp}/job-timeout.log"

  # (4) A STEP-LEVEL TIMEOUT. Different literal, same rule. The timeout line is
  #     verbatim from job 145314202302 (run 47407483999), whose step ran out
  #     its 7 minutes and concluded `failure`, so this class is the one that
  #     meets it; the second class refuses the same line on its own (K9).
  printf '%s\n' \
    "2026-12-04T20:37:29.2788429Z ##[error]The action 'Fetch this run's Gradle dependencies' has timed out after 7 minutes." \
    '2026-12-04T20:37:29.3078579Z ##[error]Process completed with exit code 3.' \
    >"${tmp}/step-timeout.log"
  _expect 1 '(4) a step-level timeout is left red' "${tmp}/step-timeout.log"

  # (5) CANCELLED BY CONCURRENCY. Verbatim tail of job 94011693726, which
  #     `cancel-in-progress` killed when the branch was pushed again. GitHub
  #     records such a job as `cancelled`, so failed_jobs_tsv never offers it —
  #     but this classifier must refuse it on its own, so the guarantee does
  #     not rest on a conclusion string alone (the second class's refusals of
  #     a run-level cancel are K3-K5 and K12-K13).
  printf '%s\n' \
    '2026-08-12T04:52:02.9773954Z ##[error]The operation was canceled.' \
    '2026-08-12T04:52:06.9310972Z Terminate orphan process: pid (27971) (sh)' \
    >"${tmp}/concurrency-cancel.log"
  _expect 1 '(5) a concurrency cancellation is left red' "${tmp}/concurrency-cancel.log"

  # (6) THE PHRASE WITHOUT THE `##[error]` PREFIX. A step that talks ABOUT the
  #     signature must not be able to nominate its own job for a re-run. The
  #     phrase is taken from the constant with the prefix stripped rather than
  #     re-typed, so this fixture cannot decay into passing on a casing
  #     difference instead of on the missing prefix.
  printf '%s\n' \
    "2026-08-23T23:30:05.1000000Z diagnostics: no line matching \"${RUNNER_SHUTDOWN_SIGNATURE#*]}\" in /tmp/job.log" \
    '2026-08-23T23:30:06.2000000Z ##[error]Process completed with exit code 1.' \
    >"${tmp}/echoed-phrase.log"
  _expect 1 '(6) a log that merely mentions the phrase is left red' "${tmp}/echoed-phrase.log"

  # (7) THE PREFIX, EMBEDDED. Exactly what `##[group]Run …` echoes when a step
  #     greps for this signature: prefix and all, mid-line. This is the fixture
  #     that makes "require the `##[error]` prefix" mean something — a substring
  #     match accepts this line, prefix included, and would re-run the job.
  printf '%s\n' \
    "2026-08-23T23:30:05.1000000Z ##[group]Run grep -c '${RUNNER_SHUTDOWN_SIGNATURE}' /tmp/job.log" \
    '2026-08-23T23:30:06.2000000Z ##[error]Process completed with exit code 1.' \
    >"${tmp}/embedded-prefix.log"
  _expect 1 '(7) the signature quoted mid-line is left red' "${tmp}/embedded-prefix.log"

  # (7b) A CAPTURED RUNNER LOG, PRINTED BY A STEP. The runner stamps the line it
  #      is given, and the line it is given is itself `<timestamp> ##[error]…` —
  #      the shape any step that cats a job log produces, this repository's own
  #      log scanners included. The timestamp requirement alone is SATISFIED
  #      here; only anchoring to the start of the line refuses it, and without
  #      this fixture that anchor could be dropped with every other one green.
  printf '%s\n' \
    "2026-09-20T22:16:47.1000000Z 2026-08-23T23:30:05.7050585Z ${RUNNER_SHUTDOWN_SIGNATURE}." \
    '2026-09-20T22:16:47.2000000Z ##[error]Process completed with exit code 1.' \
    >"${tmp}/echoed-runner-log.log"
  _expect 1 '(7b) a captured runner log printed by a step is left red' \
    "${tmp}/echoed-runner-log.log"

  # (8)/(9) FAIL CLOSED — no log at all, and a log that arrived empty.
  _expect 1 '(8) an unfetchable log is left red' "${tmp}/absent.log"
  : >"${tmp}/empty.log"
  _expect 1 '(9) an empty log is left red' "${tmp}/empty.log"

  # (10) …and the unreadable cases must SAY they were unreadable. The annotation
  #      is the only place a human learns a job was never judged, and "no
  #      runner-shutdown line" would be a lie about what was observed.
  _ok "$([[ "$(classify_log "${tmp}/absent.log" || true)" == *'could not be fetched'* ]] \
          && echo 0 || echo 1)" \
      '(10) an unfetchable log is reported as unread, not as judged'

  printf -- '--- the attempt gate ---\n'
  _attempt() { # <want-rc> <label> <attempt>
    local want="$1" label="$2" got=0
    rerun_attempt_allowed "${3-}" || got=$?
    if [[ "${got}" == "${want}" ]]; then
      _ok 0 "${label}"
    else
      _ok 1 "${label} (want rc=${want}, got rc=${got})"
    fi
  }
  _attempt 0 '(A1) attempt 1 is considered'                1
  _attempt 1 '(A2) attempt 2 — the re-run itself — is not' 2
  _attempt 1 '(A3) attempt 3 is not'                       3
  _attempt 1 '(A4) an absent attempt is not'               ''
  _attempt 1 '(A5) a non-numeric attempt is not'           'latest'

  printf -- '--- the signature is pinned in one place ---\n'
  # (P1) The constant must still match the bytes GitHub emitted. This guards the
  #      direction fixture 1 cannot: fixture 1 keeps passing if the constant and
  #      the verbatim log are edited together, but a constant narrowed on its
  #      own stops being a substring of the real line here.
  _ok "$(LC_ALL=C grep -qF -- "${RUNNER_SHUTDOWN_SIGNATURE}" <(_verbatim_runner_loss_log) \
          && echo 0 || echo 1)" \
      '(P1) the pinned literal still occurs in the real CI log'

  # (P2) …and occurs in no other file that could act on it or describe it. The
  #      header claims nothing in this REPOSITORY prints the phrase, so the scan
  #      is the whole tree — ~1280 files, 54 ms measured — and not the four
  #      directories it used to cover, which left a Dart or Rust fixture free to
  #      print the line into a CI log and nominate its own job. Untracked files
  #      count: a workflow added alongside this script is untracked until it is
  #      committed, and a scan blind to that would bless the drift it exists to
  #      catch. `scratchpad/` is the one exclusion, because a working note
  #      quoting this line neither ships nor runs, and a guard that reds on
  #      somebody's analysis of it is a guard nobody keeps.
  local -a others=()
  local repo_root f
  if repo_root="$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel 2>/dev/null)"; then
    while IFS= read -r f; do
      if [[ ! "${repo_root}/${f}" -ef "${BASH_SOURCE[0]}" ]] \
        && LC_ALL=C grep -qF -- "${RUNNER_SHUTDOWN_SIGNATURE}" "${repo_root}/${f}" 2>/dev/null; then
        others+=("${f}")
      fi
    done < <(git -C "${repo_root}" ls-files --cached --others --exclude-standard \
               -- . ':(exclude)scratchpad')
    if ((${#others[@]} == 0)); then
      _ok 0 '(P2) the signature is defined in exactly one file'
    else
      _ok 1 "(P2) the signature is duplicated in: ${others[*]}"
    fi
  else
    _ok 1 '(P2) not a git checkout — the single-definition scan could not run'
  fi

  printf -- '--- end to end, with gh and curl stubbed ---\n'
  _orchestrator_fixtures "${tmp}" || fails=1

  printf -- '--- the curl stub, measured against the real binary ---\n'
  _real_curl_fixtures "${tmp}" "${tmp}/bin" || fails=1

  printf -- '--- the second class, pinned to the workflow files ---\n'
  _workflow_fixtures "${tmp}" || fails=1

  printf '\n'
  if ((fails != 0)); then
    printf '%s --self-test: FAILED — the re-run gate cannot be trusted.\n' "${SCRIPT_NAME}" >&2
    return 1
  fi
  if ((n != SELF_TEST_FIXTURES)); then
    printf '%s --self-test: ran %d fixture(s), expected exactly %d. A fixture was added or removed without moving the pin — the one way a deleted fixture reports success.\n' \
      "${SCRIPT_NAME}" "${n}" "${SELF_TEST_FIXTURES}" >&2
    return 1
  fi
  printf 'OK: %s --self-test passed (%d/%d fixtures).\n' \
    "${SCRIPT_NAME}" "${n}" "${SELF_TEST_FIXTURES}"
  return 0
}

# The orchestrator fixtures drive `main` itself with `gh` and `curl` replaced by
# stubs on PATH. They exist because every predicate above can be correct while
# `main` consults none of them — the failure mode the iOS lane hit when a sound
# classifier sat behind a retry action that decided on its own.
_orchestrator_fixtures() { # <tmp>
  local tmp="$1" fails=0 bin="$1/bin"
  mkdir -p "${bin}"

  # `gh` stub: serves the jobs listing from a fixture and records each re-run
  # request. Records EVERY call, so a fixture can assert the attempt gate
  # stopped the run before the network was touched at all.
  #
  # Failure is MODELLED, not imagined. Measured 2026-09-21 against this
  # repository: `gh api --silent` on an HTTP error exits 1, prints nothing on
  # stdout and renders exactly `gh: <message> (HTTP <code>)` on stderr. The
  # re-run endpoint is documented 201/403 and is never called from a test, so
  # the 403 comes from the REST reference and its rendering from that
  # measurement. Without this the stub was a `gh` that could not fail, and the
  # two paths where the API refuses were the untested ones.
  cat >"${bin}/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >>"${STUB_CALLS}"
_http_error() { printf 'gh: %s (HTTP %s)\n' "$2" "$1" >&2; exit 1; }
case "$*" in
  */rerun*)
    for a in "$@"; do
      case "${a}" in
        */rerun)
          a="${a##*/jobs/}"; a="${a%/rerun}"
          case " ${STUB_GH_RERUN_403:-} " in
            *" ${a} "*) _http_error 403 'Forbidden' ;;
          esac
          printf '%s\n' "${a}" >>"${STUB_RERUNS}"
          ;;
      esac
    done
    ;;
  */annotations*)
    for a in "$@"; do
      case "${a}" in
        */annotations*) a="${a##*/check-runs/}"; a="${a%%/*}" ;;
        *) continue ;;
      esac
      [[ -f "${STUB_ANN_DIR}/${a}.json" ]] || _http_error 404 'Not Found'
      cat "${STUB_ANN_DIR}/${a}.json"
    done
    ;;
  *"/jobs?"*)
    [[ -z "${STUB_GH_JOBS_404:-}" ]] || _http_error 404 'Not Found'
    cat "${STUB_JOBS_JSON}"
    ;;
  */actions/workflows/*/runs*)
    [[ -z "${STUB_GH_WF_RUNS_404:-}" ]] || _http_error 404 'Not Found'
    printf '%s\n' "$*" >>"${STUB_WF_QUERIES}"
    cat "${STUB_WF_RUNS_JSON}"
    ;;
  */actions/runs/*)
    [[ -z "${STUB_GH_RUN_404:-}" ]] || _http_error 404 'Not Found'
    cat "${STUB_RUN_JSON}"
    ;;
  *) echo "unexpected gh call: $*" >&2; exit 9 ;;
esac
STUB

  # `curl` stub: serves `${STUB_LOG_DIR}/<job-id>.log` when it exists. Its two
  # failure shapes are the ones fixtures C1-C6 re-measure against the real
  # binary in this same run, so this can no longer drift from the tool it
  # impersonates: a miss is `-f`'s HTTP error — rc 22, NO output file, one line
  # on stderr — and `<job-id>.partial` is a transfer that died mid-body, which
  # exits 18 leaving the bytes it did receive ON DISK. Nothing asserts the rc-18
  # wording (it carries a byte count a fixture has no declared length for), so
  # it is not invented here; the rc and the residue are what production meets.
  cat >"${bin}/curl" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
url=""; out=""
while (($#)); do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    https://*|http://*) url="$1"; shift ;;
    *) shift ;;
  esac
done
id="${url##*/jobs/}"; id="${id%/logs}"
if [[ -f "${STUB_LOG_DIR}/${id}.partial" ]]; then
  cp "${STUB_LOG_DIR}/${id}.partial" "${out}"
  exit 18
fi
if [[ ! -f "${STUB_LOG_DIR}/${id}.log" ]]; then
  printf 'curl: (22) The requested URL returned error: 404\n' >&2
  exit 22
fi
cp "${STUB_LOG_DIR}/${id}.log" "${out}"
STUB
  chmod +x "${bin}/gh" "${bin}/curl"

  local logs="${tmp}/stublogs"
  mkdir -p "${logs}"
  _verbatim_runner_loss_log >"${logs}/97275651481.log"
  cp "${tmp}/test-failure.log" "${logs}/97249491991.log"

  # The API's shape, not a sketch of it. Measured 2026-09-21 on run 35536892150:
  # `--paginate --slurp` yields an ARRAY OF PAGE OBJECTS, each `{"total_count",
  # "jobs"}`, and a job carries `status` alongside `conclusion`. The vocabulary
  # below is the one that repository's last 25 runs actually produced —
  # success, skipped, failure, cancelled, and `in_progress` with a NULL
  # conclusion (3 of 340 jobs) — so `select(.conclusion == "failure")` is
  # exercised against every value it can meet rather than against three.
  cat >"${tmp}/jobs.json" <<'JSON'
[{"total_count":6,"jobs":[
  {"id":97275651481,"run_id":32672237999,"run_attempt":1,"workflow_name":"CI","status":"completed","conclusion":"failure","name":"E2E Integration Tests (Android) / e2e_integration"},
  {"id":97249491991,"run_id":32672237999,"run_attempt":1,"workflow_name":"CI","status":"completed","conclusion":"failure","name":"E2E Permission Revocation (Android) / e2e_permission_revocation"},
  {"id":97275651000,"run_id":32672237999,"run_attempt":1,"workflow_name":"CI","status":"completed","conclusion":"success","name":"Rust Checks / haven-core"},
  {"id":97275651001,"run_id":32672237999,"run_attempt":1,"workflow_name":"CI","status":"completed","conclusion":"cancelled","name":"E2E Core Flow (Android) / e2e_android"},
  {"id":97275651002,"run_id":32672237999,"run_attempt":1,"workflow_name":"CI","status":"completed","conclusion":"skipped","name":"Build Verification / build_android_arm64"},
  {"id":97275651003,"run_id":32672237999,"run_attempt":1,"workflow_name":"CI","status":"in_progress","conclusion":null,"name":"E2E Core Flow (iOS) / e2e_ios"}
]}]
JSON

  # The same run split the way the API really splits it once a run outgrows one
  # page, with the runner loss stranded on page 2.
  cat >"${tmp}/jobs-paged.json" <<'JSON'
[{"total_count":3,"jobs":[
  {"id":97249491991,"run_id":32672237999,"run_attempt":1,"workflow_name":"CI","status":"completed","conclusion":"failure","name":"E2E Permission Revocation (Android) / e2e_permission_revocation"},
  {"id":97275651000,"run_id":32672237999,"run_attempt":1,"workflow_name":"CI","status":"completed","conclusion":"success","name":"Rust Checks / haven-core"}
]},
{"total_count":3,"jobs":[
  {"id":97275651481,"run_id":32672237999,"run_attempt":1,"workflow_name":"CI","status":"completed","conclusion":"failure","name":"E2E Integration Tests (Android) / e2e_integration"}
]}]
JSON

  # The run and its branch's runs, for the supersession check: by default the
  # run is the newest of its pull request, with one older run behind it. The
  # shapes are the API's (`GET /actions/runs/{id}` and
  # `GET /actions/workflows/{id}/runs`, measured 2026-12-12 on run 48996694663).
  cat >"${tmp}/run.json" <<'JSON'
{"id":32672237999,"workflow_id":227378858,"event":"pull_request","head_branch":"feature","run_number":200,"run_attempt":1,"pull_requests":[{"number":83}]}
JSON
  cat >"${tmp}/runs-current.json" <<'JSON'
{"total_count":2,"workflow_runs":[
  {"id":32672237999,"run_number":200,"event":"pull_request","head_branch":"feature","pull_requests":[{"number":83}]},
  {"id":32672230000,"run_number":199,"event":"pull_request","head_branch":"feature","pull_requests":[{"number":83}]}
]}
JSON

  local calls="${tmp}/calls" reruns="${tmp}/reruns" sum="${tmp}/summary.md"
  local out="${tmp}/main.out" wfq="${tmp}/wf-queries"
  _drive() { # <attempt> <log-dir> [NAME=VALUE ...]
    : >"${calls}"; : >"${reruns}"; : >"${sum}"; : >"${out}"; : >"${wfq}"
    local attempt="$1" logdir="$2" kv
    shift 2
    ( export PATH="${bin}:${PATH}" \
             STUB_CALLS="${calls}" STUB_RERUNS="${reruns}" \
             STUB_JOBS_JSON="${tmp}/jobs.json" STUB_LOG_DIR="${logdir}" \
             STUB_ANN_DIR="${tmp}/no-annotations-here" \
             STUB_RUN_JSON="${tmp}/run.json" STUB_WF_RUNS_JSON="${tmp}/runs-current.json" \
             STUB_WF_QUERIES="${wfq}" \
             GITHUB_STEP_SUMMARY="${sum}" GH_TOKEN=stub \
             GITHUB_REPOSITORY='mehmetefeumit/Haven-App' \
             HAVEN_RERUN_RUN_ID=32672237999 HAVEN_RERUN_RUN_ATTEMPT="${attempt}"
      for kv in "$@"; do export "${kv?}"; done
      main ) >"${out}" 2>&1
  }
  _check() { _ok "$1" "$2" "${out}"; }

  # (O1) LOOP SAFETY, END TO END. Attempt 2 is what a sanctioned re-run reports
  #      back, and it must cost nothing: no listing, no log fetch, no re-run.
  local rc=0
  _drive 2 "${logs}" || rc=$?
  _check "$([[ "${rc}" == 0 ]] && echo 0 || echo 1)" '(O1) attempt 2 exits cleanly'
  _check "$([[ ! -s "${calls}" ]] && echo 0 || echo 1)" '(O1) attempt 2 makes no API call at all'

  # (O2) PER-JOB, NOT PER-RUN. One runner loss and one genuine failure in the
  #      same run: exactly one re-run, and it is the runner loss.
  rc=0
  _drive 1 "${logs}" || rc=$?
  _check "$([[ "${rc}" == 0 ]] && echo 0 || echo 1)" '(O2) a mixed run exits cleanly'
  _check "$([[ "$(cat "${reruns}")" == '97275651481' ]] && echo 0 || echo 1)" \
         '(O2) exactly the runner-loss job is re-run; the genuine failure stays red'
  _check "$(grep -q "e2e_permission_revocation.*this failure is the job" "${sum}" && echo 0 || echo 1)" \
         '(O2) the annotation names the failure it deliberately left alone'
  # …the one cancelled job meets the second class, which leaves it red for its
  #  own reason (no step of it was cancelled), and skipped and in-progress jobs
  #  are candidates of neither: exactly two lines, and neither of them names one.
  _check "$(grep -qxF '**Left red (2)**' "${sum}" \
            && grep -q 'e2e_android — no step of it was cancelled' "${sum}" \
            && ! grep -qE 'build_android_arm64|e2e_ios' "${sum}" && echo 0 || echo 1)" \
         '(O2) the cancelled job is judged by the second class; skipped and in-progress are not candidates'
  # `${out}` is main's own stdout and stderr. Run 35541175084 judged thirteen
  # jobs and left not one word in its log, because every line went to a step
  # summary no API serves; this is the fixture that reds if it goes back.
  _check "$(grep -q 'e2e_integration.*the runner was shut down' "${out}" && echo 0 || echo 1)" \
         '(O2) …and the decision reaches the job log, not only the step summary'

  # (O3) FAIL CLOSED, END TO END. Same run, but no log can be fetched for any
  #      job: nothing may be re-run, and the summary must say why.
  rc=0
  _drive 1 "${tmp}/no-logs-here" || rc=$?
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] \
            && grep -q 'could not be fetched' "${sum}" && echo 0 || echo 1)" \
         '(O3) unreadable logs re-run nothing and say so'

  # (O4) THE API REFUSES A SANCTIONED RE-RUN. Judged actionable and not acted on
  #      is this script failing, not a verdict, so it must go RED rather than
  #      report a tidy nothing — the one path that makes this workflow visible.
  rc=0
  _drive 1 "${logs}" 'STUB_GH_RERUN_403=97275651481' || rc=$?
  # rc 2 alone would also be satisfied by a misconfigured run that never got as
  # far as judging anything, so each of these reads the reason too.
  _check "$([[ "${rc}" == 2 && ! -s "${reruns}" ]] \
            && grep -q 'a sanctioned re-run was refused' "${out}" && echo 0 || echo 1)" \
         '(O4) a re-run the API refuses exits 2, not 0'
  _check "$(grep -q 'the re-run was refused' "${sum}" && echo 0 || echo 1)" \
         '(O4) …and the annotation says so instead of claiming a re-run'

  # (O5) A FETCH THAT DIED MID-BODY. Fixture C5 measures that real curl leaves
  #      those bytes on disk; `|| rm -f` is what deletes them. The fragment here
  #      DOES carry the shutdown line, and the job is still left red: a
  #      truncated fetch is not evidence, because nothing says what the rest of
  #      the log held. Delete the `rm -f` and this fixture re-runs the job.
  local partial="${tmp}/partiallogs"
  mkdir -p "${partial}"
  cp "${tmp}/test-failure.log" "${partial}/97249491991.log"
  head -3 "${tmp}/runner-loss.log" >"${partial}/97275651481.partial"
  rc=0
  _drive 1 "${partial}" || rc=$?
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] && echo 0 || echo 1)" \
         '(O5) a log whose fetch died mid-body is deleted, not judged'
  _check "$(grep -q 'e2e_integration.*could not be fetched' "${sum}" && echo 0 || echo 1)" \
         '(O5) …and is reported as unread, not as a failure of its own'

  # (O6) THE LISTING ITSELF REFUSED. "Nothing failed" is the one wrong answer
  #      this script must never give itself, so an unreadable listing is exit 2.
  rc=0
  _drive 1 "${logs}" 'STUB_GH_JOBS_404=1' || rc=$?
  _check "$([[ "${rc}" == 2 && ! -s "${reruns}" ]] \
            && grep -q 'could not list the jobs' "${out}" && echo 0 || echo 1)" \
         '(O6) a jobs listing the API refuses exits 2 and re-runs nothing'

  # (O7) MORE THAN ONE PAGE. `--paginate --slurp` returns an array of pages, and
  #      a run over 100 jobs really is several; a selector reading only the
  #      first would silently stop judging everything past it.
  rc=0
  _drive 1 "${logs}" "STUB_JOBS_JSON=${tmp}/jobs-paged.json" || rc=$?
  _check "$([[ "${rc}" == 0 && "$(cat "${reruns}")" == '97275651481' ]] && echo 0 || echo 1)" \
         '(O7) a runner loss on the second page is still judged and re-run'

  # (S1-S3) SOAK NIGHTLY, the second workflow this watches. Two matrix slots
  #      that differ ONLY in their slot — same caller, same inner job id — one
  #      whose runner was shut down mid-drive and one the rig itself failed
  #      (rc 1, a finding). The verdict must come from the logs alone.
  cat >"${tmp}/jobs-soak.json" <<'JSON'
[{"total_count":6,"jobs":[
  {"id":98100000001,"run_id":36300000000,"run_attempt":1,"workflow_name":"Soak Nightly","status":"completed","conclusion":"success","name":"Derive the slot seeds"},
  {"id":98100000011,"run_id":36300000000,"run_attempt":1,"workflow_name":"Soak Nightly","status":"completed","conclusion":"success","name":"Soak Core (nightly, s1) / e2e_soak_core_nightly"},
  {"id":98100000012,"run_id":36300000000,"run_attempt":1,"workflow_name":"Soak Nightly","status":"completed","conclusion":"failure","name":"Soak Core (nightly, s2) / e2e_soak_core_nightly"},
  {"id":98100000013,"run_id":36300000000,"run_attempt":1,"workflow_name":"Soak Nightly","status":"completed","conclusion":"failure","name":"Soak Core (nightly, s3) / e2e_soak_core_nightly"},
  {"id":98100000014,"run_id":36300000000,"run_attempt":1,"workflow_name":"Soak Nightly","status":"completed","conclusion":"success","name":"Soak Core (nightly, s4) / e2e_soak_core_nightly"},
  {"id":98100000021,"run_id":36300000000,"run_attempt":1,"workflow_name":"Soak Nightly","status":"completed","conclusion":"success","name":"file-issue"}
]}]
JSON
  local soaklogs="${tmp}/soaklogs"
  mkdir -p "${soaklogs}"
  printf '%s\n' \
    '2026-10-03T00:58:11.1000000Z ##[group]Run bash tooling/e2e/ci/run-with-deadline.sh 90m "soak-core nightly" -- bash tooling/e2e/ci/run-soak-core.sh nightly' \
    "2026-10-03T01:12:40.7050585Z ${RUNNER_SHUTDOWN_SIGNATURE}. This can happen when the runner service is stopped, or a manually started runner is canceled." \
    '2026-10-03T01:12:42.8622575Z ##[error]The operation was canceled.' \
    >"${soaklogs}/98100000012.log"
  printf '%s\n' \
    '2026-10-03T00:58:11.1000000Z ##[group]Run bash tooling/e2e/ci/run-with-deadline.sh 90m "soak-core nightly" -- bash tooling/e2e/ci/run-soak-core.sh nightly' \
    '2026-10-03T02:21:07.2000000Z ##[error]Process completed with exit code 1.' \
    >"${soaklogs}/98100000013.log"
  rc=0
  _drive 1 "${soaklogs}" "STUB_JOBS_JSON=${tmp}/jobs-soak.json" || rc=$?
  _check "$([[ "${rc}" == 0 && "$(cat "${reruns}")" == '98100000012' ]] && echo 0 || echo 1)" \
         '(S1) the soak slot whose runner was shut down is re-run, its name playing no part'
  _check "$(! grep -qx '98100000013' "${reruns}" && echo 0 || echo 1)" \
         '(S2) the soak slot the rig itself failed stays red — a soak is never re-rolled'
  _check "$(grep -qF 'Soak Core (nightly, s3) / e2e_soak_core_nightly — no runner-shutdown line' "${sum}" && echo 0 || echo 1)" \
         '(S3) the annotation names the soak slot it left alone'

  _second_class_fixtures "${tmp}" || fails=1

  return "${fails}"
}

# The second class, end to end, on real data: job lists, logs and annotations
# of the cases themselves. A job list keeps only the jobs its judgement reads —
# the cancelled job, the job that went on to a result after it, the run's
# genuine failure and `verdict` — with every value verbatim from
# `GET /actions/runs/{id}/attempts/1/jobs`, and an annotation list keeps only
# the fields the judgement reads, verbatim from
# `GET /check-runs/{id}/annotations`. Each fixture below goes red when the
# condition it is named for is removed from the code.
_second_class_fixtures() { # <tmp>; runs inside _orchestrator_fixtures' scope
  local tmp="$1" fails=0 rc=0 d="$1/k"
  mkdir -p "${d}/logs" "${d}/ann"

  _steps_json() { # `<number>|<name>|<conclusion>` lines on stdin
    jq -Rn '[inputs | split("|")
             | {number: (.[0] | tonumber), name: .[1], status: "completed", conclusion: .[2]}]'
  }

  # K1 — run 47687010866: the iOS launch gate lost on 2026-12-07, the attempt's
  # only non-success job but `verdict`, so the attempt concluded `cancelled`.
  _steps_json >"${d}/ios-steps.json" <<'STEPS'
1|Set up job|success
2|Checkout|success
3|Select Xcode|success
4|Setup Rust|success
5|Cache cargo|success
6|Build the runtime log scanner|success
7|Setup Flutter|success
8|Get Flutter dependencies|success
9|Build the candidate simulator app|success
10|Build the launch-gate UI tests|success
11|Check the candidate can load|success
12|Check the candidate's iOS SDK|success
13|Probe the candidate for SQLCipher's logger|success
14|Package the candidate simulator app|skipped
15|Rotate the needle directory|success
16|Boot iOS simulator|success
17|Launch the candidate offline|cancelled
18|Release the egress block|success
19|Verdict|failure
20|Build the app's XCTest bundle|skipped
21|Run the app's XCTest bundle|skipped
22|Report the app's XCTest bundle|skipped
23|Scan the launch-gate summary before upload|skipped
24|Upload the launch-gate summary|skipped
25|Upload the candidate simulator app|skipped
26|Discard needle manifests|success
50|Post Setup Flutter|success
51|Post Cache cargo|skipped
52|Post Checkout|success
53|Complete job|success
STEPS
  jq -n --slurpfile s "${d}/ios-steps.json" '[{total_count: 4, jobs: [
    {id: 146268482034, run_id: 47687010866, run_attempt: 1, status: "completed", conclusion: "cancelled",
     name: "Launch Gate (iOS) / Simulator launch, relaunch and upgrade",
     created_at: "2026-12-06T22:11:09Z", started_at: "2026-12-07T09:00:10Z", completed_at: "2026-12-07T09:30:45Z",
     steps: $s[0]},
    {id: 146268482065, run_id: 47687010866, run_attempt: 1, status: "completed", conclusion: "success",
     name: "E2E Core Flow (iOS, live-sync) / e2e_ios",
     created_at: "2026-12-06T22:11:09Z", started_at: "2026-12-07T08:50:45Z", completed_at: "2026-12-07T09:46:17Z"},
    {id: 146268482433, run_id: 47687010866, run_attempt: 1, status: "completed", conclusion: "success",
     name: "E2E Real GPS (iOS) / e2e_ios_real_gps",
     created_at: "2026-12-06T22:11:09Z", started_at: "2026-12-07T05:24:06Z", completed_at: "2026-12-07T06:03:32Z"},
    {id: 146564602637, run_id: 47687010866, run_attempt: 1, status: "completed", conclusion: "failure",
     name: "All jobs passed",
     created_at: "2026-12-07T10:27:47Z", started_at: "2026-12-07T10:27:49Z", completed_at: "2026-12-07T10:27:53Z"}
  ]}]' >"${d}/k1.json"
  cat >"${d}/logs/146268482034.log" <<'EOF2'
2026-12-07T09:23:51.2331030Z ##[group]Attempt 1
2026-12-07T09:29:58.1191720Z ##[error]The operation was canceled.
2026-12-07T09:29:58.1412030Z ##[group]Run bash tooling/e2e/ci/run-launch-gate-ios.sh --release-egress
2026-12-07T09:29:59.6045060Z ##[error]iOS launch gate: the runner recorded no verdict (outcome cancelled)
2026-12-07T09:29:59.6134750Z ##[error]Process completed with exit code 1.
EOF2
  cat >"${d}/ann/146268482034.json" <<'JSON'
[[{"path":".github","start_line":5,"end_line":5,"annotation_level":"warning","title":"","message":"Node.js 20 is deprecated. The following actions target Node.js 20 but are being forced to run on Node.js 24: nick-fields/retry@v3. For more information see: https://github.blog/changelog/2025-09-19-deprecation-of-node-20-on-github-actions-runners/"},
  {"path":".github","start_line":30,"end_line":30,"annotation_level":"failure","title":"","message":"Process completed with exit code 1."},
  {"path":".github","start_line":29,"end_line":29,"annotation_level":"failure","title":"","message":"iOS launch gate: the runner recorded no verdict (outcome cancelled)"},
  {"path":".github","start_line":27,"end_line":27,"annotation_level":"failure","title":"","message":"The operation was canceled."}]]
JSON

  _k() { # <jobs-json> [NAME=VALUE ...] — drive main on the second class
    local jobs="$1"
    shift
    rc=0
    _drive 1 "${d}/logs" "STUB_JOBS_JSON=${jobs}" "STUB_ANN_DIR=${d}/ann" "$@" || rc=$?
  }
  _rerun_is() { [[ "$(cat "${reruns}")" == "$1" ]]; }
  _variant() { # <src> <dest> <jq-filter over each job> — a mutation of real data
    jq "[.[] | .jobs |= map($3)]" "$1" >"$2"
  }

  _k "${d}/k1.json"
  _check "$([[ "${rc}" == 0 ]] && _rerun_is 146268482034 \
            && grep -q 'Simulator launch, relaunch and upgrade — the runner lost the job inside a host-wide egress block' "${sum}" \
            && echo 0 || echo 1)" \
         '(K1) run 47687010866: the iOS launch gate the runner lost is re-run'

  # K2 — run 47470325524: the same loss behind a genuine failure that finished
  # first (Localization), so the attempt concluded `failure`. Only the gate is
  # re-run; the genuine failure is the shutdown class's, and stays red.
  _steps_json >"${d}/ios-steps-k2.json" <<'STEPS'
1|Set up job|success
2|Checkout|success
3|Select Xcode|success
4|Setup Rust|success
5|Cache cargo|success
6|Build the runtime log scanner|success
7|Setup Flutter|success
8|Get Flutter dependencies|success
9|Build the candidate simulator app|success
10|Build the launch-gate UI tests|success
11|Check the candidate can load|success
12|Check the candidate's iOS SDK|success
13|Probe the candidate for SQLCipher's logger|success
14|Package the candidate simulator app|skipped
15|Rotate the needle directory|success
16|Boot iOS simulator|success
17|Launch the candidate offline|cancelled
18|Release the egress block|success
19|Verdict|failure
20|Run the app's XCTest bundle|skipped
21|Scan the launch-gate summary before upload|skipped
22|Upload the launch-gate summary|skipped
23|Upload the candidate simulator app|skipped
24|Discard needle manifests|success
46|Post Setup Flutter|success
47|Post Cache cargo|skipped
48|Post Checkout|success
49|Complete job|success
STEPS
  jq -n --slurpfile s "${d}/ios-steps-k2.json" '[{total_count: 5, jobs: [
    {id: 145524808395, run_id: 47470325524, run_attempt: 1, status: "completed", conclusion: "failure",
     name: "Localization / ARB parity + gen-l10n",
     created_at: "2026-12-05T03:20:30Z", started_at: "2026-12-05T04:35:19Z", completed_at: "2026-12-05T04:35:50Z"},
    {id: 145564370451, run_id: 47470325524, run_attempt: 1, status: "completed", conclusion: "cancelled",
     name: "Launch Gate (iOS) / Simulator launch, relaunch and upgrade",
     created_at: "2026-12-05T05:39:44Z", started_at: "2026-12-05T15:27:54Z", completed_at: "2026-12-05T15:49:30Z",
     steps: $s[0]},
    {id: 145564370526, run_id: 47470325524, run_attempt: 1, status: "completed", conclusion: "success",
     name: "E2E Core Flow (iOS, live-sync) / e2e_ios",
     created_at: "2026-12-05T05:39:44Z", started_at: "2026-12-05T10:09:28Z", completed_at: "2026-12-05T10:59:26Z"},
    {id: 145564370787, run_id: 47470325524, run_attempt: 1, status: "completed", conclusion: "success",
     name: "E2E Real GPS (iOS) / e2e_ios_real_gps",
     created_at: "2026-12-05T05:39:44Z", started_at: "2026-12-05T17:05:54Z", completed_at: "2026-12-05T17:52:18Z"},
    {id: 145768332816, run_id: 47470325524, run_attempt: 1, status: "completed", conclusion: "failure",
     name: "All jobs passed",
     created_at: "2026-12-05T17:52:18Z", started_at: "2026-12-05T17:52:20Z", completed_at: "2026-12-05T17:52:25Z"}
  ]}]' >"${d}/k2.json"
  cat >"${d}/logs/145564370451.log" <<'EOF2'
2026-12-05T15:47:16.4098940Z ##[group]Attempt 1
2026-12-05T15:48:52.0515680Z ##[error]The operation was canceled.
2026-12-05T15:48:54.0305200Z ##[group]Run bash tooling/e2e/ci/run-launch-gate-ios.sh --release-egress
2026-12-05T15:49:03.3280130Z ##[error]iOS launch gate: the runner recorded no verdict (outcome cancelled)
2026-12-05T15:49:03.3284360Z ##[error]Process completed with exit code 1.
EOF2
  cat >"${d}/logs/145524808395.log" <<'EOF2'
2026-12-05T04:35:47.6890226Z haven/lib/l10n/app_localizations.dart
2026-12-05T04:35:47.6905806Z ##[error]Process completed with exit code 1.
2026-12-05T04:35:47.7084627Z Post job cleanup.
EOF2
  cp "${d}/ann/146268482034.json" "${d}/ann/145564370451.json"
  _k "${d}/k2.json"
  _check "$([[ "${rc}" == 0 ]] && _rerun_is 145564370451 \
            && grep -q 'ARB parity + gen-l10n — no runner-shutdown line' "${sum}" \
            && echo 0 || echo 1)" \
         '(K2) run 47470325524: only the gate is re-run; the genuine failure beside it stays red'
  # All jobs passed is a `failure` too, and the shutdown class leaves it red.
  _check "$(grep -qxF '**Left red (2)**' "${sum}" && echo 0 || echo 1)" \
         '(K2) …and both failures are reported left red, the gate alone re-run'

  # K3 — b1. The same attempt with a SECOND cancelled job, one that ended
  # before the gate, so b2 still holds and only b1 can refuse.
  _variant "${d}/k1.json" "${d}/k3.json" \
    'if .id == 146268482433 then .conclusion = "cancelled" else . end'
  _k "${d}/k3.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] \
            && grep -q 'No cancelled job considered: 2 jobs of this attempt were cancelled' "${sum}" \
            && echo 0 || echo 1)" \
         '(K3) b1: a second cancelled job in the attempt re-runs nothing'

  # K4 — the real run-level cancel. Run 45793786476: concurrency cancelled 11
  # jobs within seconds, the Android API 35 launch gate among them in its
  # blocked step. Two of the other ten are kept.
  _steps_json >"${d}/and35-steps.json" <<'STEPS'
1|Set up job|success
2|Checkout|success
3|Free disk space|success
4|Setup Rust|success
5|Cache cargo|success
6|Build the runtime log scanner|success
7|Rotate the needle directory|success
8|Receive the candidate|success
9|Point the runner at the baseline|success
10|Enable KVM group perms|success
11|Provision the Android SDK|success
12|AVD cache|success
13|Create AVD snapshot|success
14|Run the launch gate on the emulator|cancelled
15|Report egress observations|success
16|Remove network egress guard|success
17|Scan the launch-gate summaries before upload|skipped
18|Upload the launch-gate summaries|skipped
19|Discard needle manifests|success
37|Post Cache cargo|skipped
38|Post Checkout|success
39|Complete job|success
STEPS
  jq -n --slurpfile s "${d}/and35-steps.json" '[{total_count: 3, jobs: [
    {id: 139835188933, run_id: 45793786476, run_attempt: 1, status: "completed", conclusion: "cancelled",
     name: "E2E Core Flow (iOS) / e2e_ios",
     created_at: "2026-11-26T10:08:16Z", started_at: "2026-11-26T10:32:39Z", completed_at: "2026-11-26T10:51:44Z"},
    {id: 139835189405, run_id: 45793786476, run_attempt: 1, status: "completed", conclusion: "cancelled",
     name: "E2E Relay Management (Android) / e2e_relay_management",
     created_at: "2026-11-26T10:08:16Z", started_at: "2026-11-26T10:21:03Z", completed_at: "2026-11-26T10:48:50Z"},
    {id: 139852532747, run_id: 45793786476, run_attempt: 1, status: "completed", conclusion: "cancelled",
     name: "Launch Gate (Android) / Release APK: launch, relaunch and upgrade (API 35)",
     created_at: "2026-11-26T10:40:21Z", started_at: "2026-11-26T10:40:22Z", completed_at: "2026-11-26T10:48:46Z",
     steps: $s[0]}
  ]}]' >"${d}/k4.json"
  cat >"${d}/ann/139852532747.json" <<'JSON'
[[{"path":".github","start_line":1,"end_line":1,"annotation_level":"failure","title":"","message":"Canceling since a higher priority waiting request for CI-refs/pull/83/merge exists"},
  {"path":".github","start_line":6,"end_line":6,"annotation_level":"warning","title":"","message":"Node.js 20 is deprecated. The following actions target Node.js 20 but are being forced to run on Node.js 24: actions/cache/restore@v4, actions/download-artifact@v6. For more information see: https://github.blog/changelog/2025-09-19-deprecation-of-node-20-on-github-actions-runners/"},
  {"path":".github","start_line":350,"end_line":350,"annotation_level":"failure","title":"","message":"The operation was canceled."}]]
JSON
  _k "${d}/k4.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] && echo 0 || echo 1)" \
         '(K4) run 45793786476, a real concurrency cancel mid-gate, re-runs nothing'

  # K5 — b2. K1 without the job that outlived the gate: what is left ended
  # before it (Real GPS) or was created after it (`verdict`, a dependent), and
  # neither shows the run was still alive when the gate ended.
  jq '[.[] | .jobs |= map(select(.id != 146268482065))]' "${d}/k1.json" >"${d}/k5.json"
  _k "${d}/k5.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] \
            && grep -q 'no job queued or running when it ended went on to a result' "${sum}" \
            && echo 0 || echo 1)" \
         '(K5) b2: no job alive at the gate'\''s end that went on to a result — nothing re-run'
  # K5b — a job that ended in the gate's own second proves nothing: one-second
  # resolution cannot order them.
  _variant "${d}/k1.json" "${d}/k5b.json" \
    'if .id == 146268482065 then .completed_at = "2026-12-07T09:30:45Z" else . end'
  _k "${d}/k5b.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] && echo 0 || echo 1)" \
         '(K5b) b2: an equal timestamp never qualifies'
  # K5d — a job created in the second the gate ended was created by its end:
  # the shape of a `verdict` that needs it (run 47413758834).
  _variant "${d}/k1.json" "${d}/k5d.json" \
    'if .id == 146268482065 then .created_at = "2026-12-07T09:30:45Z" else . end'
  _k "${d}/k5d.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] && echo 0 || echo 1)" \
         '(K5d) b2: a job created in the second the gate ended never qualifies'
  # K5e-K5g — the job cap, 360 for this step: a cancelled job that ran within a
  # minute of it may have been the job timeout, whose wording is not relied on.
  _variant "${d}/k1.json" "${d}/k5e.json" \
    'if .id == 146268482034 then .started_at = "2026-12-07T03:31:46Z" else . end'
  _k "${d}/k5e.json"
  _check "$([[ "${rc}" == 0 ]] && _rerun_is 146268482034 && echo 0 || echo 1)" \
         '(K5e) the cap: a second short of its last minute is still re-run'
  _variant "${d}/k1.json" "${d}/k5f.json" \
    'if .id == 146268482034 then .started_at = "2026-12-07T03:31:45Z" else . end'
  _k "${d}/k5f.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] \
            && grep -q 'upgrade — it ran to within a minute of the smallest job cap for this step, so a job timeout is not ruled out' "${sum}" \
            && echo 0 || echo 1)" \
         '(K5f) the cap: a job that reached its last minute is left red'
  _variant "${d}/k1.json" "${d}/k5g.json" \
    'if .id == 146268482034 then .started_at = "2026-12-07 09:00:10" else . end'
  _k "${d}/k5g.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] \
            && grep -q 'its start or end time could not be read' "${sum}" && echo 0 || echo 1)" \
         '(K5g) the cap: a start time that cannot be read is left red'
  # K5c — the one job that outlived the gate ended `skipped`: not a result, so
  # it proves nothing about the run being alive.
  _variant "${d}/k1.json" "${d}/k5c.json" \
    'if .id == 146268482065 then .conclusion = "skipped" else . end'
  _k "${d}/k5c.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] && echo 0 || echo 1)" \
         '(K5c) b2: only a job that went on to success or failure qualifies'

  # K6 — c. The first cancelled step is not a declared one, though a declared
  # step after it was cancelled too.
  _variant "${d}/k1.json" "${d}/k6.json" \
    'if .id == 146268482034 then .steps |= map(if .name == "Boot iOS simulator" then .conclusion = "cancelled" else . end) else . end'
  _k "${d}/k6.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] \
            && grep -qF "cancelled in \`Boot iOS simulator\`, which is not a declared egress-blocked step" "${sum}" \
            && echo 0 || echo 1)" \
         '(K6) c: a job whose FIRST cancelled step is not declared is left red'
  # K6b — c's `leave` rows, the one edit that narrows the class: such a step is
  # left red with its own reason.
  local leave_out="${d}/leave.out" leave_rc=0
  ( blocked_step_decision() { printf 'leave 360\n'; }
    judge_cancellation_shape 'Launch the candidate offline' 3 414 ) >"${leave_out}" || leave_rc=$?
  _ok "$([[ "${leave_rc}" == 1 ]] && grep -q 'a blocked step left to a human' "${leave_out}" \
          && echo 0 || echo 1)" "(K6b) c: a step marked \`leave\` is left red" "${leave_out}"

  # K7-K10 — d, on K1's job list with its log replaced.
  local kl="${d}/logs-d"
  _k_log() { # <label> <want-reason> — K1 driven with ${kl}/146268482034.log
    rc=0
    _drive 1 "${kl}" "STUB_JOBS_JSON=${d}/k1.json" "STUB_ANN_DIR=${d}/ann" || rc=$?
    _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] \
              && grep -q "^- Launch Gate (iOS) / Simulator launch, relaunch and upgrade — .*$2" "${sum}" && echo 0 || echo 1)" "$1"
  }
  mkdir -p "${kl}"
  grep -v 'The operation was canceled' "${d}/logs/146268482034.log" >"${kl}/146268482034.log"
  _k_log '(K7) d: no runner-written cancellation line — nothing re-run' 'no runner-written cancellation line'
  # K7b/K7c — the line only QUOTED, as fixtures 7 and 7b for the shutdown class:
  # mid-line in a step's echo, and a captured runner log a step printed.
  { grep -v 'The operation was canceled' "${d}/logs/146268482034.log"
    printf '%s\n' "2026-12-07T09:29:58.1191720Z ##[group]Run grep -c '${RUNNER_CANCEL_LINE}' /tmp/job.log"
  } >"${kl}/146268482034.log"
  _k_log '(K7b) d: the cancellation line quoted mid-line — nothing re-run' 'no runner-written cancellation line'
  { grep -v 'The operation was canceled' "${d}/logs/146268482034.log"
    printf '%s\n' "2026-12-07T09:29:58.1191720Z 2026-12-07T09:29:58.1191720Z ${RUNNER_CANCEL_LINE}"
  } >"${kl}/146268482034.log"
  _k_log '(K7c) d: a captured runner log printed by a step — nothing re-run' 'no runner-written cancellation line'
  { cat "${d}/logs/146268482034.log"
    printf '%s\n' '2026-08-23T23:51:00.2000000Z ##[error]The job running on runner GitHub Actions 5 has exceeded the maximum execution time of 45 minutes.'
  } >"${kl}/146268482034.log"
  _k_log '(K8) d: a job-timeout line — nothing re-run' 'records a job timeout'
  { cat "${d}/logs/146268482034.log"
    printf '%s\n' "2026-12-04T20:37:29.2788429Z ##[error]The action 'Fetch this run's Gradle dependencies' has timed out after 7 minutes."
  } >"${kl}/146268482034.log"
  _k_log '(K9) d: a step-timeout line — nothing re-run' 'records a step timeout'
  : >"${kl}/146268482034.log"
  _k_log '(K10) d: a log that arrived empty — nothing re-run' 'its log arrived empty'
  rm -f "${kl}/146268482034.log"
  _k_log '(K10) d: an unfetchable log — nothing re-run' 'its log could not be fetched'

  # K11-K15 — b3, on K1 with its annotations replaced.
  local ka="${d}/ann-b3"
  mkdir -p "${ka}"
  _k_ann() { # <label> <want-rc> <want-reason>
    rc=0
    _drive 1 "${d}/logs" "STUB_JOBS_JSON=${d}/k1.json" "STUB_ANN_DIR=${ka}" || rc=$?
    _check "$([[ "${rc}" == "$2" && ! -s "${reruns}" ]] && grep -q "$3" "${sum}" && echo 0 || echo 1)" "$1"
  }
  _k_ann '(K11) b3: annotations that cannot be fetched re-run nothing, and exit 2' 2 \
         'its annotations could not be fetched'
  jq '[[.[0][], {"path":".github","start_line":1,"end_line":1,"annotation_level":"failure","title":"","message":"Canceling since a higher priority waiting request for CI-refs/pull/83/merge exists"}]]' \
    "${d}/ann/146268482034.json" >"${ka}/146268482034.json"
  _k_ann '(K12) b3: a concurrency-cancel annotation vetoes' 0 'record a concurrency cancel'
  # The handle is a placeholder: the real one names a person.
  jq '[[.[0][], {"path":".github","start_line":1,"end_line":1,"annotation_level":"failure","title":"","message":"The run was canceled by @HANDLE."}]]' \
    "${d}/ann/146268482034.json" >"${ka}/146268482034.json"
  _k_ann '(K13) b3: a user-cancel annotation vetoes' 0 'record a user cancelling the run'
  _check "$(! grep -q 'HANDLE' "${sum}" "${out}" && echo 0 || echo 1)" \
         '(K13) …and no annotation text, the handle included, reaches the summary or the log'
  jq '[[.[0][] | select(.message != "The operation was canceled.")]]' \
    "${d}/ann/146268482034.json" >"${ka}/146268482034.json"
  _k_ann '(K14) b3: no runner cancellation annotation — the list is not shown complete' 0 \
         'carry no runner'
  # K14b-K14d — a timeout recorded as an annotation, matched anywhere in the
  # message. The two job wordings are unverified examples, not observed here;
  # the step one is job 145314202302's.
  local tw
  for tw in 'The job running on runner GitHub Actions 1000000123 has exceeded the maximum execution time of 360 minutes.' \
            'The job has exceeded the maximum execution time of 6h0m0s' \
            "The action 'Launch the candidate offline' has timed out after 183 minutes."; do
    jq --arg m "${tw}" '[[.[0][], {"path":".github","start_line":1,"end_line":1,"annotation_level":"failure","title":"","message":$m}]]' \
      "${d}/ann/146268482034.json" >"${ka}/146268482034.json"
    _k_ann "(K14b) b3: a timeout annotation vetoes (${tw:0:24}…)" 0 'record a timeout'
  done
  printf '%s\n' '<html>rate limited</html>' >"${ka}/146268482034.json"
  _k_ann '(K15) b3: annotations that do not parse re-run nothing, and exit 2' 2 'did not parse'

  # K16 — a: the conclusion. The same shape on a job concluded `failure` is
  # the shutdown class's, whose signature it lacks.
  _variant "${d}/k1.json" "${d}/k16.json" \
    'if .id == 146268482034 then .conclusion = "failure" else . end'
  _k "${d}/k16.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] \
            && grep -q 'Simulator launch, relaunch and upgrade — no runner-shutdown line' "${sum}" \
            && echo 0 || echo 1)" \
         "(K16) a: a \`failure\` job of the same shape is judged by the shutdown rule alone"

  # K17 — the attempt. Attempt 2 costs nothing; and a listing that holds a job
  # of another attempt does not describe the attempt judged.
  _k "${d}/k1.json"
  rc=0
  _drive 2 "${d}/logs" "STUB_JOBS_JSON=${d}/k1.json" "STUB_ANN_DIR=${d}/ann" || rc=$?
  _check "$([[ "${rc}" == 0 && ! -s "${calls}" ]] && echo 0 || echo 1)" \
         '(K17) attempt 2 of the K1 run makes no API call at all'
  _variant "${d}/k1.json" "${d}/k17.json" \
    'if .id == 146268482433 then .run_attempt = 2 else . end'
  _k "${d}/k17.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] \
            && grep -q 'holds jobs of another attempt' "${sum}" && echo 0 || echo 1)" \
         '(K17) a listing mixing attempts re-runs no cancelled job'

  # K18 — run 47685068659: the Android launch gate (API 34), lost behind a
  # genuine failure (Permission Revocation). Its log and annotation are the
  # evidence directory's, verbatim.
  _steps_json >"${d}/and-steps.json" <<'STEPS'
1|Set up job|success
2|Checkout|success
3|Free disk space|success
4|Setup Rust|success
5|Cache cargo|success
6|Build the runtime log scanner|success
7|Rotate the needle directory|success
8|Receive the candidate|success
9|Point the runner at the baseline|success
10|Enable KVM group perms|success
11|Provision the Android SDK|success
12|Run the launch gate on the emulator|cancelled
13|Report egress observations|success
14|Remove network egress guard|success
15|Check every APK keeps its name-instantiated constructors|skipped
16|Check every APK ships no Google services|skipped
17|Check the release manifest's startup initializers|skipped
18|Scan the launch-gate summaries before upload|skipped
19|Upload the launch-gate summaries|skipped
20|Discard needle manifests|success
39|Post Cache cargo|skipped
40|Post Checkout|success
41|Complete job|success
STEPS
  jq -n --slurpfile s "${d}/and-steps.json" '[{total_count: 4, jobs: [
    {id: 146234677736, run_id: 47685068659, run_attempt: 1, status: "completed", conclusion: "success",
     name: "E2E Real GPS (iOS) / e2e_ios_real_gps",
     created_at: "2026-12-06T20:27:56Z", started_at: "2026-12-07T06:12:54Z", completed_at: "2026-12-07T06:33:58Z"},
    {id: 146234677745, run_id: 47685068659, run_attempt: 1, status: "completed", conclusion: "failure",
     name: "E2E Permission Revocation (Android) / e2e_permission_revocation",
     created_at: "2026-12-06T20:27:56Z", started_at: "2026-12-06T22:53:26Z", completed_at: "2026-12-06T23:12:39Z"},
    {id: 146290201975, run_id: 47685068659, run_attempt: 1, status: "completed", conclusion: "cancelled",
     name: "Launch Gate (Android) / Release APK: launch, relaunch and upgrade (API 34, no Google APIs)",
     created_at: "2026-12-06T23:17:53Z", started_at: "2026-12-07T02:27:30Z", completed_at: "2026-12-07T02:32:16Z",
     steps: $s[0]},
    {id: 146491165611, run_id: 47685068659, run_attempt: 1, status: "completed", conclusion: "failure",
     name: "All jobs passed",
     created_at: "2026-12-07T08:13:37Z", started_at: "2026-12-07T08:13:39Z", completed_at: "2026-12-07T08:13:43Z"}
  ]}]' >"${d}/k18.json"
  cat >"${d}/logs/146290201975.log" <<'EOF2'
2026-12-07T02:31:57.4402483Z [launch-gate] fresh: onboarded to SETUP_HELD; restarting cold
2026-12-07T02:31:59.3308435Z [launch-gate] fresh: launched cold
2026-12-07T02:32:12.8736271Z ##[error]The operation was canceled.
2026-12-07T02:32:12.8784766Z ##[group]Run bash tooling/e2e/ci/setup-network-guard.sh report
EOF2
  cp "${tmp}/test-failure.log" "${d}/logs/146234677745.log"
  cat >"${d}/ann/146290201975.json" <<'JSON'
[[{"path":".github","start_line":331,"end_line":331,"annotation_level":"failure","title":"","message":"The operation was canceled."}]]
JSON
  _k "${d}/k18.json"
  _check "$([[ "${rc}" == 0 ]] && _rerun_is 146290201975 \
            && grep -q 'e2e_permission_revocation — no runner-shutdown line' "${sum}" \
            && echo 0 || echo 1)" \
         '(K18) run 47685068659: the Android API 34 gate is re-run, its genuine-failure neighbour left red'

  # K19 — run 47677569845: the one loss outside a launch gate, E2E Core Flow
  # (Android) in its drive under setup-network-guard.sh. The block, not the
  # gate, is what is declared. Its supersession answer is stubbed as current:
  # the real run now names no pull request (PR 110 merged before it ended), so
  # it is R5's case and is left red.
  _steps_json >"${d}/e2e-steps.json" <<'STEPS'
1|Set up job|success
2|Checkout|success
3|Free disk space|success
4|Setup Java|success
5|Setup Rust|success
6|Cache cargo|success
7|Build the runtime log scanner|success
8|Fetch this run's Gradle dependencies|success
9|Install this run's Gradle dependencies|success
10|Setup Flutter|success
11|Get Flutter dependencies|success
12|Mint the wire-journal sentinel|success
13|Build E2E test APK|success
14|Enable KVM group perms|success
15|Provision the Android SDK|success
16|Start strfry relay|success
17|Start gated-inbox strfry relay|success
18|Start recording wire proxy|success
19|Run e2e_combined on the emulator|cancelled
20|Report egress observations|success
21|Remove network egress guard|success
22|Stop recording wire proxy|success
23|Proxy declaration channel stayed healthy|skipped
24|Wire privacy oracles|skipped
25|App egress verdict|skipped
26|Summarize wire journal|skipped
27|Upload egress observation|success
28|Collect strfry logs|success
29|Capture host + emulator diagnostics|success
30|Scan captured logs for secrets before upload|skipped
31|Upload failure artifacts|skipped
32|Discard needle manifests|success
33|Tear down strfry relay|success
63|Post Setup Flutter|success
64|Post Cache cargo|skipped
65|Post Setup Java|success
66|Post Checkout|success
67|Complete job|success
STEPS
  jq -n --slurpfile s "${d}/e2e-steps.json" '[{total_count: 3, jobs: [
    {id: 146192849652, run_id: 47677569845, run_attempt: 1, status: "completed", conclusion: "cancelled",
     name: "E2E Core Flow (Android) / e2e_android",
     created_at: "2026-12-06T18:19:04Z", started_at: "2026-12-06T18:19:28Z", completed_at: "2026-12-06T18:39:16Z",
     steps: $s[0]},
    {id: 146192849819, run_id: 47677569845, run_attempt: 1, status: "completed", conclusion: "success",
     name: "E2E Real GPS (iOS) / e2e_ios_real_gps",
     created_at: "2026-12-06T18:19:04Z", started_at: "2026-12-06T18:21:51Z", completed_at: "2026-12-06T19:14:20Z"},
    {id: 146305470845, run_id: 47677569845, run_attempt: 1, status: "completed", conclusion: "failure",
     name: "All jobs passed",
     created_at: "2026-12-07T00:05:35Z", started_at: "2026-12-07T01:35:31Z", completed_at: "2026-12-07T01:35:36Z"}
  ]}]' >"${d}/k19.json"
  cat >"${d}/logs/146192849652.log" <<'EOF2'
2026-12-06T18:37:51.8622937Z Phase 4/4 — Driving test on emulator-5554 (timeout 12m, connect-watchdog 300s, up to 3 attempt(s))...
2026-12-06T18:39:10.7885312Z ##[error]The operation was canceled.
2026-12-06T18:39:10.7934609Z ##[group]Run bash tooling/e2e/ci/setup-network-guard.sh report
EOF2
  cat >"${d}/ann/146192849652.json" <<'JSON'
[[{"path":".github","start_line":348,"end_line":348,"annotation_level":"failure","title":"","message":"The operation was canceled."}]]
JSON
  _k "${d}/k19.json"
  _check "$([[ "${rc}" == 0 ]] && _rerun_is 146192849652 && echo 0 || echo 1)" \
         '(K19) run 47677569845'\''s jobs and annotations admit E2E Core Flow (Android), its supersession stubbed as current'

  # R1-R7 — a superseded run is never re-run, whichever class admitted the job.
  # K1 is the admitted case throughout, except R1b, the shutdown class.
  _runs() { # <file> <json-array-of-runs>
    printf '{"total_count":0,"workflow_runs":%s}\n' "$2" >"$1"
  }
  _runs "${d}/runs-newer.json" \
    '[{"id":32672239999,"run_number":201,"event":"pull_request","head_branch":"feature","pull_requests":[{"number":83}]},
      {"id":32672237999,"run_number":200,"event":"pull_request","head_branch":"feature","pull_requests":[{"number":83}]}]'
  _k "${d}/k1.json" "STUB_WF_RUNS_JSON=${d}/runs-newer.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] \
            && grep -q 'a newer run for the same ref exists' "${sum}" && echo 0 || echo 1)" \
         '(R1) a newer run of the same pull request: the gate is not re-run'
  _check "$(grep -q -- '-f branch=feature -f event=pull_request' "${wfq}" && echo 0 || echo 1)" \
         '(R1) …and the runs were asked for by the run'\''s own branch and event'
  rc=0
  _drive 1 "${logs}" "STUB_WF_RUNS_JSON=${d}/runs-newer.json" || rc=$?
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] \
            && grep -q 'e2e_integration — classified as a runner loss, but a newer run' "${sum}" \
            && echo 0 || echo 1)" \
         '(R1b) …nor is a shutdown-class runner loss, which had the same hazard before'
  _k "${d}/k1.json" 'STUB_GH_WF_RUNS_404=1'
  _check "$([[ "${rc}" == 2 && ! -s "${reruns}" ]] \
            && grep -q 'could not be established' "${sum}" && echo 0 || echo 1)" \
         '(R2) a runs listing the API refuses re-runs nothing, and exits 2'
  _k "${d}/k1.json" 'STUB_GH_RUN_404=1'
  _check "$([[ "${rc}" == 2 && ! -s "${reruns}" ]] && echo 0 || echo 1)" \
         '(R2b) …and so does a run the API will not describe'
  _runs "${d}/runs-other-pr.json" \
    '[{"id":32672239999,"run_number":201,"event":"pull_request","head_branch":"feature","pull_requests":[{"number":84}]},
      {"id":32672237999,"run_number":200,"event":"pull_request","head_branch":"feature","pull_requests":[{"number":83}]},
      {"id":32672230000,"run_number":199,"event":"pull_request","head_branch":"feature","pull_requests":[{"number":83}]}]'
  _k "${d}/k1.json" "STUB_WF_RUNS_JSON=${d}/runs-other-pr.json"
  _check "$([[ "${rc}" == 0 ]] && _rerun_is 146268482034 && echo 0 || echo 1)" \
         '(R3) only older runs of its pull request (a newer one of ANOTHER on the same branch): re-run'
  _runs "${d}/runs-closed-pr.json" \
    '[{"id":32672239999,"run_number":201,"event":"pull_request","head_branch":"feature","pull_requests":[]},
      {"id":32672237999,"run_number":200,"event":"pull_request","head_branch":"feature","pull_requests":[{"number":83}]}]'
  _k "${d}/k1.json" "STUB_WF_RUNS_JSON=${d}/runs-closed-pr.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] && echo 0 || echo 1)" \
         '(R4) a newer run on the branch naming no pull request may be the same one: not re-run'
  jq '.pull_requests = []' "${tmp}/run.json" >"${d}/run-no-pr.json"
  _k "${d}/k1.json" "STUB_RUN_JSON=${d}/run-no-pr.json"
  _check "$([[ "${rc}" == 2 && ! -s "${reruns}" ]] \
            && grep -q 'the run names no single open pull request, so whether a newer run for the same pull request exists cannot be established' "${sum}" \
            && grep -q 'a runner loss in a pull_request run that names no single open pull request was left red' "${out}" \
            && ! grep -q 'the API did not answer' "${out}" && echo 0 || echo 1)" \
         '(R5) a pull_request run that names no pull request cannot be placed: nothing re-run, exit 2, and said so'
  _runs "${d}/runs-page-without-self.json" \
    '[{"id":32672239999,"run_number":199,"event":"pull_request","head_branch":"feature","pull_requests":[{"number":83}]}]'
  _k "${d}/k1.json" "STUB_WF_RUNS_JSON=${d}/runs-page-without-self.json"
  _check "$([[ "${rc}" == 2 && ! -s "${reruns}" ]] && echo 0 || echo 1)" \
         '(R6) a page that does not reach back to the run itself proves nothing: exit 2'
  jq '.event = "push" | .head_branch = "main" | .pull_requests = []' "${tmp}/run.json" >"${d}/run-push.json"
  _runs "${d}/runs-push-newer.json" \
    '[{"id":32672239999,"run_number":201,"event":"push","head_branch":"main","pull_requests":[]},
      {"id":32672237999,"run_number":200,"event":"push","head_branch":"main","pull_requests":[]}]'
  _k "${d}/k1.json" "STUB_RUN_JSON=${d}/run-push.json" "STUB_WF_RUNS_JSON=${d}/runs-push-newer.json"
  _check "$([[ "${rc}" == 0 && ! -s "${reruns}" ]] && echo 0 || echo 1)" \
         '(R7) a push run with a newer push to its branch is not re-run'

  return "${fails}"
}

# The workflow files, read by the W fixtures. One parser for the layout every
# workflow here uses (jobs at two spaces, their keys at four, steps at six),
# so a file it cannot read yields steps nobody declared — a red, not a pass.
# Modes:
#   blocked — c's list against the tree, in both directions;
#   b2      — what b2 rests on: every job whose `if:` can run past a
#             cancellation needs every job that holds a declared step.
# Prints one line per problem, and for b2 one `note:` per watched workflow.
_workflow_check() { # <root> <mode> <py-file>
  local root="$1" mode="$2" py="$3"
  cat >"${py}" <<'PY'
import os, re, sys

root, mode = sys.argv[1], sys.argv[2]
rows = [r.split("|", 2) for r in os.environ["W_BLOCKED"].split("\n") if r]
installers = [re.compile(p) for p in os.environ["W_INSTALLERS"].split("\n") if p]
declared = {name for _, _, name in rows}
rerun = {name for decision, _, name in rows if decision == "rerun"}
wfdir = os.path.join(root, ".github", "workflows")
problems, notes = [], []

def unq(v):
    v = v.strip()
    if len(v) >= 2 and v[0] == v[-1] and v[0] in "'\"":
        return v[1:-1]
    return re.sub(r"\s+#.*$", "", v)

def parse(path):
    jobs, injobs, job, field, step = {}, False, None, None, None
    for line in open(path, encoding="utf-8").read().split("\n"):
        if re.match(r"^jobs:\s*$", line):
            injobs = True
            continue
        if not injobs:
            continue
        if line[:1] not in ("", " ", "#"):
            injobs = False
            continue
        m = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line)
        if m:
            job = jobs.setdefault(m.group(1), {"name": None, "uses": None, "if": "", "needs": [],
                                               "timeout": None, "steps": []})
            field, step = None, None
            continue
        if job is None:
            continue
        m = re.match(r"^    ([A-Za-z_-]+):\s*(.*)$", line)
        if m:
            field, step, val = m.group(1), None, m.group(2)
            if field == "name":
                job["name"] = unq(val)
            elif field == "uses":
                job["uses"] = unq(val)
            elif field == "if":
                job["if"] = val
            elif field == "timeout-minutes":
                job["timeout"] = unq(val)
            elif field == "needs" and val.strip():
                job["needs"] = [unq(x) for x in val.strip().strip("[]").split(",") if x.strip()]
            continue
        if field == "if" and line.startswith("      "):
            job["if"] += " " + line.strip()
        elif field == "needs" and re.match(r"^      - \S", line):
            job["needs"].append(unq(line.strip()[2:]))
        elif field == "steps":
            m = re.match(r"^      - (.*)$", line)
            if m:
                step = {"name": None, "body": []}
                job["steps"].append(step)
                n = re.match(r"name:\s*(.*)$", m.group(1))
                if n:
                    step["name"] = unq(n.group(1))
                else:
                    step["body"].append(m.group(1))
            elif step is not None and (line.startswith("        ") or not line.strip()):
                n = re.match(r"^        name:\s*(.*)$", line)
                if n and step["name"] is None:
                    step["name"] = unq(n.group(1))
                elif not line.strip().startswith("#"):
                    step["body"].append(line)
    return jobs

def installs(step):
    body = "\n".join(step["body"])
    return any(p.search(body) for p in installers)

files = sorted(f for f in os.listdir(wfdir) if f.endswith((".yml", ".yaml")))
model = {f: parse(os.path.join(wfdir, f)) for f in files}

if mode == "blocked":
    if len(declared) != len(rows):
        problems.append("HOST_BLOCKED_STEPS lists a step name twice")
    derived = set()
    for f, jobs in model.items():
        for key, job in jobs.items():
            for st in job["steps"]:
                if installs(st):
                    if not st["name"]:
                        problems.append(f"{f}:{key}: an unnamed step installs a host-wide block")
                    else:
                        derived.add(st["name"])
                elif st["name"] in declared:
                    problems.append(f"{f}:{key}: step '{st['name']}' carries a declared name and installs no block")
    for n in sorted(derived - declared):
        problems.append(f"step '{n}' installs a host-wide block and is not in HOST_BLOCKED_STEPS")
    for n in sorted(declared - derived):
        problems.append(f"HOST_BLOCKED_STEPS names '{n}', which no step that installs a block carries")

elif mode == "b2":
    watched = re.search(r"workflows:\s*\[([^\]]*)\]",
                        open(os.path.join(wfdir, "rerun-runner-losses.yml"), encoding="utf-8").read())
    names = [unq(n) for n in watched.group(1).split(",")] if watched else []
    if not names:
        problems.append("rerun-runner-losses.yml watches no workflow this check can read")
    by_name = {}
    for f in files:
        m = re.search(r"^name:\s*(.+)$", open(os.path.join(wfdir, f), encoding="utf-8").read(), re.M)
        if m:
            by_name[unq(m.group(1))] = f

    def called(job):
        u = job["uses"] or ""
        return u[len("./.github/workflows/"):] if u.startswith("./.github/workflows/") else None

    def holds(f, seen=()):
        return any(any(st["name"] in rerun for st in j["steps"])
                   or (called(j) and called(j) not in seen and holds(called(j), seen + (f,)))
                   for j in model.get(f, {}).values())

    # A status function drops the implicit success(); of them only
    # `!cancelled()` is false once a run is cancelled.
    def can_outlive_cancel(cond):
        return re.search(r"\b(always|cancelled|failure)\(\)", re.sub(r"!\s*cancelled\(\)", "", cond))

    def status_jobs(f, seen=()):
        out = []
        for key, j in model.get(f, {}).items():
            if can_outlive_cancel(j["if"]):
                out.append((f, key))
            c = called(j)
            if c and c not in seen:
                out += status_jobs(c, seen + (f,))
        return out

    for n in names:
        f = by_name.get(n)
        if f is None:
            problems.append(f"watched workflow '{n}' has no file")
            continue
        jobs = model[f]
        holders = {k for k, j in jobs.items()
                   if any(st["name"] in rerun for st in j["steps"]) or (called(j) and holds(called(j)))}
        notes.append(f"note: {n}: {len(holders)} job(s) hold a declared step")
        for wf, key in status_jobs(f):
            if wf != f:
                problems.append(f"{wf}:{key}: a called workflow's job can run past a cancellation; b2's proof covers only {f}'s own jobs")
                continue
            # Direct needs only: nothing in the tree needs more, and it is stricter.
            for h in sorted(holders - set(jobs[key]["needs"])):
                problems.append(f"{f}:{key}: can run past a cancellation and does not need '{h}', which holds a declared step")

elif mode == "caps":
    # A cap is an integer, or `${{ <input> && N || M }}`, which can only be N
    # or M; anything else cannot be bounded here.
    caps = {}
    for f, jobs in model.items():
        for key, job in jobs.items():
            if not any(st["name"] in declared for st in job["steps"]):
                continue
            t = job["timeout"] or ""
            m = re.fullmatch(r"(\d+)", t) or re.fullmatch(r"\$\{\{\s*[\w.]+\s*&&\s*(\d+)\s*\|\|\s*(\d+)\s*\}\}", t)
            if not m:
                problems.append(f"{f}:{key}: its job timeout-minutes is not an integer this check can bound")
                continue
            low = min(int(x) for x in m.groups())
            for st in job["steps"]:
                if st["name"] in declared:
                    caps[st["name"]] = min(caps.get(st["name"], low), low)
    for _, cap, name in rows:
        if name in caps and str(caps[name]) != cap:
            problems.append(f"HOST_BLOCKED_STEPS gives '{name}' a job cap of {cap}; the smallest job holding it has {caps[name]}")

print("\n".join(problems + notes))
PY
  W_BLOCKED="$(printf '%s\n' "${HOST_BLOCKED_STEPS[@]}")" \
  W_INSTALLERS="$(printf '%s\n' "${HOST_BLOCK_INSTALLERS[@]}")" \
    python3 -I "${py}" "${root}" "${mode}"
}

_workflow_fixtures() { # <tmp>
  local tmp="$1" fails=0 root="" out="$1/w.out" py="$1/w.py" m="$1/wmut" rc=0
  local -a labels=(
    '(W1) every step that installs a host-wide block is declared, and every declared step installs one'
    '(W2) a declared step renamed in its workflow fails W1'
    '(W3) a new step that installs a block, undeclared, fails W1'
    '(W4) a declared name reused by a step that installs no block fails W1'
    '(W5) every job that can run past a cancellation needs every job holding a declared step'
    '(W5) …and Soak Nightly holds none, so its file-issue can never vouch for a candidate'
    '(W6) verdict losing its need on a gate fails W5'
    '(W7) a called workflow gaining an always() job fails W5'
    '(W7b) a declared step two calls deep still binds verdict'
    '(W8) the trigger runs for a cancelled run, with the token b3 reads annotations with'
    '(W8) …and a trigger narrowed back to failure fails it'
    '(W7c) a called workflow gaining a failure() job fails W5'
    '(W9) each declared step'\''s job cap is the smallest cap of the jobs holding it'
    '(W9) …and a job cap changed in its workflow fails it'
    '(W9) …and a job cap this check cannot bound fails it'
    '(W9) …and the smallest cap is taken across jobs, not the last one parsed'
    '(W10) a manifest row whose guarded drive loses its name fails W1'
  )
  root="$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel 2>/dev/null)" || root=""
  # From here on, root is the workflow tree as the lanes run it.
  # shellcheck source=lib/lane_render.sh
  if [[ -z "${root}" ]] || ! command -v python3 >/dev/null 2>&1 \
     || ! source "${root}/scripts/ci/lib/lane_render.sh" \
     || ! lane_render_workflows "${root}" "${tmp}/wroot/.github/workflows"; then
    local l
    for l in "${labels[@]}"; do _ok 1 "${l} — NOT RUN: needs a git checkout, python3 and the rendered lanes"; done
    return 1
  fi
  root="${tmp}/wroot"
  _w() { # <want: clean|problem> <label> <root> <mode> [ERE a problem must match]
    rc=0
    _workflow_check "$3" "$4" "${py}" >"${out}" 2>&1 || rc=$?
    local problems
    problems="$(grep -v '^note: ' "${out}" || true)"
    if [[ "$1" == clean ]]; then
      _ok "$([[ "${rc}" == 0 && -z "${problems}" ]] && echo 0 || echo 1)" "$2" "${out}"
    else
      _ok "$([[ "${rc}" == 0 && -n "${problems}" ]] && grep -qE -- "$5" <<<"${problems}" \
              && echo 0 || echo 1)" "$2" "${out}"
    fi
  }
  _mutant() { # <file> <python expression over s> — a copy of the tree's workflows, one file edited
    rm -rf "${m}"
    mkdir -p "${m}/.github"
    cp -R "${root}/.github/workflows" "${m}/.github/workflows"
    python3 -I -c 'import sys; p=sys.argv[1]; s=open(p).read(); t=eval(sys.argv[2]); assert t != s; open(p,"w").write(t)' \
      "${m}/.github/workflows/$1" "$2"
  }

  _w clean "${labels[0]}" "${root}" blocked
  _mutant launch-gate-ios.yml 's.replace("- name: Launch the candidate offline", "- name: Launch the candidate", 1)'
  _w problem "${labels[1]}" "${m}" blocked "'Launch the candidate'.*not in HOST_BLOCKED_STEPS"
  _mutant launch-gate-android.yml 's.replace("run: bash tooling/e2e/ci/setup-network-guard.sh report", "run: bash tooling/e2e/ci/setup-network-guard.sh install", 1)'
  _w problem "${labels[2]}" "${m}" blocked "'Report egress observations'.*not in HOST_BLOCKED_STEPS"
  _mutant launch-gate-ios.yml 's.replace("- name: Release the egress block", "- name: Launch the candidate offline", 1)'
  _w problem "${labels[3]}" "${m}" blocked "carries a declared name and installs no block"
  _w clean "${labels[4]}" "${root}" b2
  _ok "$(grep -qxF 'note: Soak Nightly: 0 job(s) hold a declared step' "${out}" \
          && grep -qE '^note: CI: [1-9][0-9]* job\(s\) hold a declared step$' "${out}" && echo 0 || echo 1)" \
      "${labels[5]}" "${out}"
  _mutant ci.yml 's.replace("      - launch-gate-ios\n", "", 1)'
  _w problem "${labels[6]}" "${m}" b2 "verdict: can run past a cancellation and does not need 'launch-gate-ios'"
  _mutant e2e-profile.yml 's.replace("\n    runs-on:", "\n    if: always()\n    runs-on:", 1)'
  _w problem "${labels[7]}" "${m}" b2 "e2e-profile.yml:.*a called workflow's job can run past a cancellation"
  _mutant ci.yml 's.replace("uses: ./.github/workflows/e2e-location-provider-toggle.yml", "uses: ./.github/workflows/nest.yml", 1).replace("      - e2e-location-provider-toggle\n", "", 1)'
  printf 'name: Nest\non:\n  workflow_call:\njobs:\n  inner:\n    uses: ./.github/workflows/e2e-location-provider-toggle.yml\n' \
    >"${m}/.github/workflows/nest.yml"
  _w problem "${labels[8]}" "${m}" b2 "verdict: can run past a cancellation and does not need 'e2e-location-provider-toggle'"
  _trigger() { # <root> — 0 when the trigger admits both conclusions and grants checks: read
    local f="$1/.github/workflows/rerun-runner-losses.yml" body
    body="$(grep -v '^[[:space:]]*#' "${f}")" || return 1
    grep -qE "^    if: .*conclusion == 'failure'" <<<"${body}" \
      && grep -qE "^    if: .*conclusion == 'cancelled'" <<<"${body}" \
      && grep -qE '^      checks: read$' <<<"${body}"
  }
  _ok "$(_trigger "${root}" && echo 0 || echo 1)" "${labels[9]}"
  _mutant rerun-runner-losses.yml "s.replace(\" || github.event.workflow_run.conclusion == 'cancelled'\", '', 1)"
  _ok "$(_trigger "${m}" && echo 1 || echo 0)" "${labels[10]}"
  _mutant e2e-profile.yml 's.replace("\n    runs-on:", "\n    if: failure()\n    runs-on:", 1)'
  _w problem "${labels[11]}" "${m}" b2 "e2e-profile.yml:.*a called workflow's job can run past a cancellation"
  _w clean "${labels[12]}" "${root}" caps
  _mutant launch-gate-ios.yml 's.replace("\n    timeout-minutes: 360\n", "\n    timeout-minutes: 359\n", 1)'
  _w problem "${labels[13]}" "${m}" caps "'Launch the candidate offline' a job cap of 360; the smallest job holding it has 359"
  # shellcheck disable=SC2016 # a workflow expression, not a shell one
  _mutant e2e-profile.yml 's.replace("\n    timeout-minutes: 118\n", "\n    timeout-minutes: ${{ inputs.cap }}\n", 1)'
  _w problem "${labels[14]}" "${m}" caps "e2e-profile.yml:e2e_profile_android: its job timeout-minutes is not an integer this check can bound"
  # API 34's job is parsed before API 35's (163): below it, it must win.
  _mutant launch-gate-android.yml 's.replace("\n    timeout-minutes: 178\n", "\n    timeout-minutes: 150\n", 1)'
  _w problem "${labels[15]}" "${m}" caps "'Run the launch gate on the emulator' a job cap of 163; the smallest job holding it has 150"
  _mutant e2e-android-lanes.yml 's.replace("- name: Drive behind the egress guard", "- name: Drive", 1)'
  _w problem "${labels[16]}" "${m}" blocked "'Drive' installs a host-wide block and is not in HOST_BLOCKED_STEPS"
  return "${fails}"
}

# The curl stub above STATES what `curl -f` does. This measures it, in the same
# run, against the real binary and a server on 127.0.0.1 — offline, on a port
# the kernel picks — so the fake and the tool cannot drift apart unnoticed. A
# missing binary is six named FAILED fixtures, never a skip: the count stays
# pinned, and "we could not check the stub" reads as what it is.
_real_curl_fixtures() { # <tmp> <stub-bin-dir>
  local tmp="$1" bin="$2" fails=0
  local -a labels=(
    '(C1) real curl -f on an HTTP error exits 22 and writes no file'
    '(C2) the curl stub fails exactly as real curl does'
    '(C3) real curl on a refused connection exits 7 and writes no file'
    '(C4) real curl past --max-time exits 28 and writes no file'
    '(C5) real curl leaves the bytes it got when a transfer dies mid-body'
    '(C6) the curl stub leaves them too, and exits as real curl did'
  )
  _cannot_run() { # <reason>
    local l
    for l in "${labels[@]}"; do _ok 1 "${l} — NOT RUN: $1"; done
  }

  # (C7) Needs no binary, so it is judged before the others can be skipped.
  #      Without both bounds one stalled fetch eats the workflow's whole budget
  #      and the job is cancelled with every judgement still unwritten — and no
  #      behavioural fixture can catch that without waiting out the timeout.
  local flags=" ${CURL_FETCH_FLAGS[*]} "
  _ok "$([[ "${flags}" == *' --connect-timeout '* && "${flags}" == *' --max-time '* ]] \
          && echo 0 || echo 1)" \
      '(C7) the production fetch is bounded by --connect-timeout and --max-time'

  local -a missing=()
  local b
  for b in curl python3; do
    command -v "${b}" >/dev/null 2>&1 || missing+=("${b}")
  done
  if ((${#missing[@]} > 0)); then
    _cannot_run "${missing[*]} absent"
    return 1
  fi

  local py="${tmp}/loopback.py"
  cat >"${py}" <<'PY'
import http.server, socket, socketserver, time

BODY = b"2026-08-23T23:30:05.7050585Z ##[error]The runner has received a shutdown signal.\n"


class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def do_GET(self):
        if self.path == "/ok":
            self.send_response(200)
            self.send_header("Content-Length", str(len(BODY)))
            self.end_headers()
            self.wfile.write(BODY)
        elif self.path == "/stall":
            # Longer than any --max-time a fixture uses, so the abort is the
            # client's decision and never a race with this thread.
            time.sleep(15)
        elif self.path == "/truncated":
            self.send_response(200)
            self.send_header("Content-Length", str(len(BODY) * 4))
            self.end_headers()
            self.wfile.write(BODY)
            self.wfile.flush()
            self.close_connection = True
            self.connection.close()
        else:
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()


class S(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

    def handle_error(self, *a):
        pass


srv = S(("127.0.0.1", 0), H)
shut = socket.socket()
shut.bind(("127.0.0.1", 0))
refused = shut.getsockname()[1]
shut.close()
# listen() already happened in the constructor, so a reader that has seen this
# line can connect without polling for readiness.
print(srv.server_address[1], refused, flush=True)
srv.serve_forever()
PY

  local pipe="${tmp}/port.fifo" srv_err="${tmp}/loopback.err" pfd srv_pid
  mkfifo "${pipe}"
  # O_RDWR on a fifo never blocks, so the bounded `read` below is the only wait
  # in this function: no sleep ever stands in for readiness.
  exec {pfd}<>"${pipe}"
  python3 "${py}" >"${pipe}" 2>"${srv_err}" &
  srv_pid=$!
  # shellcheck disable=SC2064  # expand now: the reap must not depend on a live var
  trap "kill ${srv_pid} 2>/dev/null; wait ${srv_pid} 2>/dev/null; exec ${pfd}>&-" EXIT

  local live='' refused=''
  if ! read -r -t 30 -u "${pfd}" live refused || [[ -z "${live}" || -z "${refused}" ]]; then
    _cannot_run 'the loopback server never reported a port'
    kill "${srv_pid}" 2>/dev/null || true
    wait "${srv_pid}" 2>/dev/null || true
    exec {pfd}>&-
    trap - EXIT
    return 1
  fi

  # Never the port, never the host: a FAIL line carries the exit codes and
  # nothing that identifies where it connected (Rule 15).
  local base="http://127.0.0.1:${live}" detail="${tmp}/curl.detail"
  local real_rc=0 real_err='' stub_rc=0 stub_err=''

  rm -f "${tmp}/c1.out"
  real_err="$( { curl "${CURL_FETCH_FLAGS[@]}" "${base}/missing" -o "${tmp}/c1.out"; } 2>&1 )" \
    || real_rc=$?
  printf 'real: rc=%s\n' "${real_rc}" >"${detail}"
  _ok "$([[ "${real_rc}" == 22 && ! -e "${tmp}/c1.out" ]] && echo 0 || echo 1)" \
      "${labels[0]}" "${detail}"

  # The stub is driven through the same argv production builds, so a flag change
  # in fetch_job_log is a flag change here.
  rm -f "${tmp}/c2.out"
  stub_err="$( { STUB_LOG_DIR="${tmp}/no-logs-here" "${bin}/curl" "${CURL_FETCH_FLAGS[@]}" \
                   'https://api.github.com/repos/o/r/actions/jobs/1/logs' \
                   -o "${tmp}/c2.out"; } 2>&1 )" || stub_rc=$?
  printf 'real: rc=%s err=%s\nstub: rc=%s err=%s\n' \
    "${real_rc}" "${real_err}" "${stub_rc}" "${stub_err}" >"${detail}"
  _ok "$([[ "${stub_rc}" == "${real_rc}" && ! -e "${tmp}/c2.out" \
            && "${stub_err}" == "${real_err}" ]] && echo 0 || echo 1)" \
      "${labels[1]}" "${detail}"

  rm -f "${tmp}/c3.out"
  real_rc=0
  curl "${CURL_FETCH_FLAGS[@]}" "http://127.0.0.1:${refused}/ok" -o "${tmp}/c3.out" \
    >/dev/null 2>&1 || real_rc=$?
  printf 'real: rc=%s\n' "${real_rc}" >"${detail}"
  _ok "$([[ "${real_rc}" == 7 && ! -e "${tmp}/c3.out" ]] && echo 0 || echo 1)" \
      "${labels[2]}" "${detail}"

  # The production flags with --max-time overridden, because a fixture cannot
  # wait out the 60 s the real fetch is allowed; the flag under test is the one
  # fetch_job_log passes.
  rm -f "${tmp}/c4.out"
  real_rc=0
  curl "${CURL_FETCH_FLAGS[@]}" --max-time 1 "${base}/stall" -o "${tmp}/c4.out" \
    >/dev/null 2>&1 || real_rc=$?
  printf 'real: rc=%s\n' "${real_rc}" >"${detail}"
  _ok "$([[ "${real_rc}" == 28 && ! -e "${tmp}/c4.out" ]] && echo 0 || echo 1)" \
      "${labels[3]}" "${detail}"

  # The measurement `|| rm -f` in fetch_job_log exists for: a failed transfer
  # CAN leave a half-log behind, and a half-log must never be classified.
  rm -f "${tmp}/c5.out"
  real_rc=0
  curl "${CURL_FETCH_FLAGS[@]}" "${base}/truncated" -o "${tmp}/c5.out" \
    >/dev/null 2>&1 || real_rc=$?
  printf 'real: rc=%s\n' "${real_rc}" >"${detail}"
  _ok "$([[ "${real_rc}" == 18 && -s "${tmp}/c5.out" ]] && echo 0 || echo 1)" \
      "${labels[4]}" "${detail}"

  mkdir -p "${tmp}/stubpartial"
  head -3 "${tmp}/runner-loss.log" >"${tmp}/stubpartial/1.partial"
  rm -f "${tmp}/c6.out"
  stub_rc=0
  STUB_LOG_DIR="${tmp}/stubpartial" "${bin}/curl" "${CURL_FETCH_FLAGS[@]}" \
    'https://api.github.com/repos/o/r/actions/jobs/1/logs' -o "${tmp}/c6.out" \
    >/dev/null 2>&1 || stub_rc=$?
  printf 'real: rc=%s\nstub: rc=%s\n' "${real_rc}" "${stub_rc}" >"${detail}"
  _ok "$([[ "${stub_rc}" == "${real_rc}" && -s "${tmp}/c6.out" ]] && echo 0 || echo 1)" \
      "${labels[5]}" "${detail}"

  kill "${srv_pid}" 2>/dev/null || true
  wait "${srv_pid}" 2>/dev/null || true
  exec {pfd}>&-
  trap - EXIT
  return "${fails}"
}

case "${1:-}" in
  '')          main ;;
  --self-test) self_test ;;
  --classify)
    [[ -n "${2:-}" ]] || misconfig 'usage: --classify <job-log>'
    classify_log "$2"
    ;;
  -h|--help)   sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//; $d' ;;
  *)           misconfig "unknown argument: $1" ;;
esac
