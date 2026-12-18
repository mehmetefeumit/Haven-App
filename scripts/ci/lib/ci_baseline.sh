# shellcheck shell=bash
#
# The commit a CI run compares itself with, sourced by run_guards.sh and
# privacy_invariants_ratchet.sh.
#
# A pull request compares with its base, a push with the commit the branch
# pointed at before it. The caller's step passes both as PR_BASE_SHA and
# PUSH_BEFORE (`github.event.pull_request.base.sha`, `github.event.before`).
#
# Fail closed: an empty value on a pull_request or push event means the step
# did not pass it on, and a comparison that silently stopped happening would
# stay green for good. Only the all-zero `before` GitHub sends for a newly
# created branch, and events with no base at all (schedule, dispatch, a local
# run), compare with nothing.

readonly CI_BASELINE_ZERO='0000000000000000000000000000000000000000'

# ci_baseline — prints the baseline commit, or nothing when the event has none.
# Returns 2, printing why on stderr, when the event must have one and it is
# missing.
ci_baseline() {
  local event="${GITHUB_EVENT_NAME:-}"
  case "${event}" in
    pull_request|pull_request_target)
      if [[ -z "${PR_BASE_SHA:-}" ]]; then
        echo "ERROR: a ${event} run with no PR_BASE_SHA: the step does not pass the base commit on" >&2
        return 2
      fi
      printf '%s\n' "${PR_BASE_SHA}" ;;
    push)
      if [[ -z "${PUSH_BEFORE:-}" ]]; then
        echo "ERROR: a push run with no PUSH_BEFORE: the step does not pass the previous commit on" >&2
        return 2
      fi
      [[ "${PUSH_BEFORE}" == "${CI_BASELINE_ZERO}" ]] || printf '%s\n' "${PUSH_BEFORE}" ;;
    *) ;;
  esac
}

# ci_baseline_fetch <sha> — makes the commit readable in a shallow checkout.
# Fetches only when it is not already there, so several callers in one run
# fetch it once.
ci_baseline_fetch() {
  git cat-file -e "$1^{commit}" 2>/dev/null && return 0
  git fetch --no-tags --depth=1 origin "$1"
}
