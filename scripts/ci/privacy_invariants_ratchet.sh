#!/usr/bin/env bash
#
# check_privacy_invariants.sh, ratcheted against the commit this CI run
# compares itself with (scripts/ci/lib/ci_baseline.sh).
#
# The ratchet compares the privacy-invariant manifest with the baseline's, so
# an invariant cannot be deleted or weakened in the same change that breaks
# it. It needs the baseline commit, which a shallow checkout does not hold;
# this fetches it once. With no baseline to compare with (a schedule, a
# dispatch, a local run, a newly created branch) every rule still runs, only
# the comparison does not.
#
# The baseline is the commit the change is BUILT ON, never the live tip of the
# default branch: on a push to main that is the previous tip, so a direct push
# that deletes an invariant is caught. Anchoring on the tip was wrong twice: a
# tag build (release-build.yml then ran this check too) fetched a main that had
# moved on and reported every newer invariant as `.deleted`, a phantom
# weakening; and on a push to main the tip IS the pushed commit, so the
# baseline equalled HEAD and the ratchet was silently vacuous on the one path
# with no branch protection in front of it. The check's own default with no
# flag is `origin/main`, that same live tip, so the ref is always named here.
# privacy-manifest-author.yml does not name one, on purpose: its branch is cut
# from main's tip, so the two coincide, and its proposals are additive by
# construction.
#
# A pull_request or push run that is NOT handed its baseline fails (rc 2)
# instead of running without the ratchet: the old inline step fell back to
# `--no-ratchet` whenever the variables were empty, so a caller that stopped
# passing them would have switched the ratchet off and stayed green.
#
# Usage:
#   privacy_invariants_ratchet.sh              (CI: PR_BASE_SHA, PUSH_BEFORE,
#                                               GITHUB_EVENT_NAME from the step)
#   privacy_invariants_ratchet.sh --self-test
#
# Exit: the check's own; 2 when the baseline is owed and missing.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib/ci_baseline.sh
source "${HERE}/lib/ci_baseline.sh"

ratchet() {
  local check="${PRIVACY_INVARIANTS_CHECK:-${HERE}/check_privacy_invariants.sh}" baseline
  baseline="$(ci_baseline)" || return 2
  if [[ -z "${baseline}" ]]; then
    echo "::notice::no base commit for this event — running every rule, skipping only the ratchet comparison"
    bash "${check}" --no-ratchet
    return
  fi
  ci_baseline_fetch "${baseline}"
  bash "${check}" --baseline-ref "${baseline}"
}

self_test() {
  local fails=0 head
  SELF_TEST_TMP="$(mktemp -d)"; local tmp="${SELF_TEST_TMP}"
  trap 'rm -rf "${SELF_TEST_TMP}"' EXIT
  head="$(git -C "${HERE}" rev-parse HEAD)"
  # The stub records the arguments it was run with, and fails when told to.
  printf '#!/usr/bin/env bash\nprintf "%%s\\n" "$*" > "%s/argv"\nexit "${STUB_RC:-0}"\n' "${tmp}" \
    > "${tmp}/check.sh"

  _case() { # _case <label> <want-rc> <want-argv|-> <env assignments...>
    local label="$1" want_rc="$2" want_argv="$3" got_rc=0 got_argv='-'
    shift 3
    rm -f "${tmp}/argv"
    (
      cd "${HERE}"
      unset GITHUB_EVENT_NAME PR_BASE_SHA PUSH_BEFORE STUB_RC
      export PRIVACY_INVARIANTS_CHECK="${tmp}/check.sh"
      for kv in "$@"; do export "${kv?}"; done
      ratchet
    ) >/dev/null 2>&1 || got_rc=$?
    [[ -f "${tmp}/argv" ]] && got_argv="$(cat "${tmp}/argv")"
    if [[ "${got_rc}" == "${want_rc}" && "${got_argv}" == "${want_argv}" ]]; then
      printf '  PASS %s\n' "${label}"
    else
      printf '  FAIL %s (want rc=%s argv=%s, got rc=%s argv=%s)\n' \
        "${label}" "${want_rc}" "${want_argv}" "${got_rc}" "${got_argv}" >&2
      fails=$((fails + 1))
    fi
  }

  echo "privacy_invariants_ratchet --self-test"
  _case 'a pull request ratchets against its base' 0 "--baseline-ref ${head}" \
    GITHUB_EVENT_NAME=pull_request "PR_BASE_SHA=${head}"
  _case 'a pull request handed no base FAILS and runs nothing' 2 - \
    GITHUB_EVENT_NAME=pull_request PR_BASE_SHA= "PUSH_BEFORE=${head}"
  _case 'a push ratchets against the commit before it' 0 "--baseline-ref ${head}" \
    GITHUB_EVENT_NAME=push "PUSH_BEFORE=${head}"
  _case 'a push handed no previous commit FAILS and runs nothing' 2 - \
    GITHUB_EVENT_NAME=push PUSH_BEFORE=
  _case "a new branch's push (all-zero before) runs every rule unratcheted" 0 '--no-ratchet' \
    GITHUB_EVENT_NAME=push "PUSH_BEFORE=${CI_BASELINE_ZERO}"
  _case 'a scheduled run runs every rule unratcheted' 0 '--no-ratchet' \
    GITHUB_EVENT_NAME=schedule
  _case 'a local run runs every rule unratcheted' 0 '--no-ratchet'
  _case "the check's failure is the wrapper's" 1 "--baseline-ref ${head}" \
    GITHUB_EVENT_NAME=pull_request "PR_BASE_SHA=${head}" STUB_RC=1

  if (( fails )); then
    echo "privacy_invariants_ratchet --self-test: ${fails} case(s) FAILED" >&2
    return 1
  fi
  echo "OK: privacy_invariants_ratchet --self-test passed (8/8)"
}

if [[ "${1:-}" == "--self-test" ]]; then
  self_test
else
  ratchet
fi
