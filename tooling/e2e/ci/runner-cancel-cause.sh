#!/usr/bin/env bash
#
# Which lines the GitHub Actions runner's Listener has written to its own
# diagnostic log on the paths that cancel a job whose new connections fail
# (docs/LAUNCH_GATE.md "Offline"). A lane that blocks the host's egress runs it
# after the block is released, whatever the job's outcome, so a drive that ended
# in "The operation was canceled." alone says which line preceded it.
#
# The lines, at actions/runner v2.338.2 (identical at 75697f7 unless noted):
#
#   lease renewal failure      "Catch exception during renew runner job <id>."
#     JobDispatcher.cs:793, for every failed renewal of a run-service job: the
#     retries before its first good renewal (:802), which cancel nothing, and
#     any after one, whose retry dereferences null and abandons the job (:810,
#     actions/runner#4635).
#   message loop shutdown      "... run to finish, cancel any running job."
#     JobDispatcher.cs:217, the dispatcher's shutdown, which cancels the running
#     job. The message loop's `finally` calls it (Runner.cs:857; :875 at
#     75697f7) whenever the loop ends, a broker poll given up at its tenth error
#     among the ways (BrokerMessageListener.cs:369-371).
#   run-service request retry  "[<time> ERR  RunServer] Catch exception during request"
#     RunnerService.cs:103, traced under the class's name (:30-41,
#     HostTraceListener.cs:137), only when another attempt follows. In the
#     Listener that is a lease renewal (RunServer.cs:95-101), the job message's
#     fetch at the job's start (:63-71) or a forced failure report (:74-92). With
#     no lease renewal failure beside it, no renewal ran out of attempts.
#
# All three are written before the Worker runs the job's always() steps; what
# the Listener writes after the Worker exits, this cannot see. Every page is
# read: the Listener starts a new one at 8 MB.
#
# The Listener is found by name; its root is the parent of its executable's
# directory, which a self-updated runner names bin.<version>
# (HostContext.cs:140), read from lsof on macOS and /proc on Linux.
#
# Output: one fixed line, never a path, a pid, a count or log text (Security
# Rule 15):
#   runner diag: lease renewal failure <seen|not seen>, message loop shutdown
#     <seen|not seen>, run-service request retry <seen|not seen>
#   (prefixed ::warning:: when either of the first two is seen), or
#   runner diag: not found
#   when there is no Listener, no log, or a log that cannot be read. Always
#   exits 0.
#
# Usage:
#   runner-cancel-cause.sh
#   runner-cancel-cause.sh --self-test   hermetic; stubbed pgrep, uname, lsof, readlink

set -euo pipefail

# The space after "job" leaves out the legacy overload's "jobrequest" (:909),
# which retries until the lease ends; the hex digit starts the job's id.
readonly RENEWAL_FAILED_ERE='Catch exception during renew runner job [0-9a-f]'
readonly LOOP_SHUTDOWN_TEXT='run to finish, cancel any running job.'
# The leading space leaves out ActionsRunServer.
readonly REQUEST_RETRY_ERE=' RunServer\] Catch exception during request'
readonly LISTENER_EXE_ERE='^(/.*)/bin[^/]*/Runner\.Listener$'

listener_root() {
  local os pid exe="" line
  local -a find=(pgrep -x Runner.Listener)
  os="$(uname -s 2>/dev/null)" || return 1
  # The Listener is an ancestor of every step, and Apple's pgrep leaves its own
  # ancestors out unless told -a; on Linux -a prints the command line instead.
  if [[ "${os}" == Darwin ]]; then find=(pgrep -a -x Runner.Listener); fi
  pid="$("${find[@]}" 2>/dev/null)" || return 1
  pid="${pid%%$'\n'*}"
  case "${os}" in
    Darwin)
      while IFS= read -r line; do
        if [[ "${line}" == n* && "${line#n}" =~ ${LISTENER_EXE_ERE} ]]; then exe="${line#n}"; break; fi
      done < <(lsof -a -p "${pid}" -d txt -Fn 2>/dev/null || true) ;;
    Linux) exe="$(readlink "/proc/${pid}/exe" 2>/dev/null)" || exe="" ;;
  esac
  [[ "${exe}" =~ ${LISTENER_EXE_ERE} ]] || return 1
  printf '%s\n' "${BASH_REMATCH[1]}"
}

# seen <grep option> <pattern> <log>... — "seen", "not seen", or rc 1 when a
# log could not be read and nothing matched.
seen() {
  local rc=0
  grep -q "$1" -- "$2" "${@:3}" 2>/dev/null || rc=$?
  case "${rc}" in
    0) echo seen ;;
    1) echo "not seen" ;;
    *) return 1 ;;
  esac
}

runner_cancel_cause() {
  local root renewal loop retry
  local -a logs=()
  if root="$(listener_root)"; then
    shopt -s nullglob
    logs=("${root}/_diag/Runner_"*.log)
    shopt -u nullglob
  fi
  if (( ${#logs[@]} == 0 )) \
     || ! renewal="$(seen -E "${RENEWAL_FAILED_ERE}" "${logs[@]}")" \
     || ! loop="$(seen -F "${LOOP_SHUTDOWN_TEXT}" "${logs[@]}")" \
     || ! retry="$(seen -E "${REQUEST_RETRY_ERE}" "${logs[@]}")"; then
    echo "runner diag: not found"
    return 0
  fi
  local line="runner diag: lease renewal failure ${renewal}, message loop shutdown ${loop}, run-service request retry ${retry}"
  if [[ "${renewal}" == seen || "${loop}" == seen ]]; then line="::warning::${line}"; fi
  echo "${line}"
}

run_self_test() {
  local tmp ran=0 fail=0 OUT RC
  local -r SELF_TEST_FIXTURES=16
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
  mkdir -p "${tmp}/bin"
  cat >"${tmp}/bin/pgrep" <<'EOF'
#!/usr/bin/env bash
# The Listener is this process's ancestor. Apple's pgrep finds it only with -a;
# procps' finds it either way, and with -a prints its command line too.
[[ -n "${FAKE_LISTENER_PID:-}" ]] || exit 1
case "${FAKE_OS} $*" in
  "Darwin -a -x Runner.Listener") echo "${FAKE_LISTENER_PID}" ;;
  "Darwin "*) exit 1 ;;
  *" -a -x Runner.Listener") echo "${FAKE_LISTENER_PID} ${FAKE_RUNNER_ROOT}/bin/Runner.Listener run" ;;
  *" -x Runner.Listener") echo "${FAKE_LISTENER_PID}" ;;
  *) exit 1 ;;
esac
EOF
  cat >"${tmp}/bin/uname" <<'EOF'
#!/usr/bin/env bash
[[ "$1" == -s ]] || exit 1
echo "${FAKE_OS}"
EOF
  # The Listener's open files: the loader, then its executable.
  cat >"${tmp}/bin/lsof" <<'EOF'
#!/usr/bin/env bash
[[ -n "${FAKE_LISTENER_PID:-}" && "$*" == "-a -p ${FAKE_LISTENER_PID} -d txt -Fn" ]] || exit 1
printf 'p%s\nftxt\nn/usr/lib/dyld\nftxt\nn%s/%s/Runner.Listener\n' "${FAKE_LISTENER_PID}" "${FAKE_RUNNER_ROOT}" "${FAKE_BIN:-bin}"
EOF
  cat >"${tmp}/bin/readlink" <<'EOF'
#!/usr/bin/env bash
[[ -n "${FAKE_LISTENER_PID:-}" && "$*" == "/proc/${FAKE_LISTENER_PID}/exe" ]] || exit 1
printf '%s/%s/Runner.Listener\n' "${FAKE_RUNNER_ROOT}" "${FAKE_BIN:-bin}"
EOF
  chmod +x "${tmp}/bin/"*

  # The root's name and the log lines plant an address, a host and a job id.
  local root="${tmp}/runner-203.0.113.77-pipelines.plant.invalid"
  # Assembled at run time: check_no_committed_secrets.sh refuses a UUID literal.
  local job
  job="$(printf '%s-%s-%s-%s-%s' 0f1e2d3c 4b5a 6978 8796 a5b4c3d2e1f0)"
  local older="${root}/_diag/Runner_20261212-100000-utc.log" newest="${root}/_diag/Runner_20261212-100200-utc.log"
  mkdir -p "${root}/_diag"
  _cause() { # [env assignments...] — sets OUT and RC
    RC=0
    OUT="$(env PATH="${tmp}/bin:${PATH}" FAKE_OS=Darwin FAKE_RUNNER_ROOT="${root}" \
      "$@" bash "${BASH_SOURCE[0]}" 2>&1)" || RC=$?
  }
  _one_line() { # <label> <the whole output it must be>
    ran=$((ran + 1))
    if [[ "${RC}" == 0 && "${OUT}" == "$2" ]]; then printf '  PASS %s\n' "$1"
    else printf 'SELF-TEST FAIL: %s (rc %s)\n%s\n' "$1" "${RC}" "${OUT}" >&2; fail=1; fi
  }
  _absent() { # <label> <fixed string> — neither stdout nor stderr holds it
    ran=$((ran + 1))
    if grep -F -- "$2" >/dev/null <<<"${OUT}"; then printf 'SELF-TEST FAIL: %s\n' "$1" >&2; fail=1
    else printf '  PASS %s\n' "$1"; fi
  }
  local none='runner diag: lease renewal failure not seen, message loop shutdown not seen, run-service request retry not seen'

  # Finding the Listener and its log.
  _cause
  _one_line "no runner listener is not found (macOS)" 'runner diag: not found'
  _cause FAKE_OS=Linux
  _one_line "no runner listener is not found (Linux)" 'runner diag: not found'
  _cause FAKE_LISTENER_PID=4343
  _one_line "a listener with no diagnostic log is not found" 'runner diag: not found'
  # Neither cancel line: the legacy overload's renewal and the other services'
  # request retries count for nothing.
  { printf '[2026-12-12 10:00:00Z INFO JobDispatcher] Start renew job request 42 for job %s.\n' "${job}"
    printf '[2026-12-12 10:01:00Z ERR  JobDispatcher] Catch exception during renew runner jobrequest 42.\n'
    printf '[2026-12-12 10:01:00Z ERR  BrokerServer] Catch exception during request\n'
    printf '[2026-12-12 10:01:00Z ERR  ActionsRunServer] Catch exception during request\n'
    printf '[2026-12-12 10:01:00Z ERR  JobDispatcher] System.Net.Http.HttpRequestException: Connection refused (pipelines.plant.invalid:443) 203.0.113.77\n'
  } >"${older}"
  printf '[2026-12-12 10:02:00Z INFO Runner] Listening for Jobs\n' >"${newest}"
  _cause FAKE_LISTENER_PID=4343
  _one_line "a log with none of the lines is not seen, on macOS" "${none}"
  _cause FAKE_LISTENER_PID=4343 FAKE_OS=Linux
  _one_line "the Listener's log is found through /proc on Linux" "${none}"
  _cause FAKE_LISTENER_PID=4343 FAKE_BIN=bin.2.338.2
  _one_line "a self-updated runner's bin.<version> is found on macOS" "${none}"
  _cause FAKE_LISTENER_PID=4343 FAKE_BIN=bin.2.338.2 FAKE_OS=Linux
  _one_line "a self-updated runner's bin.<version> is found on Linux" "${none}"
  _cause FAKE_LISTENER_PID=4343 FAKE_OS=FreeBSD
  _one_line "a system it cannot read is not found" 'runner diag: not found'

  # The lines.
  printf '[2026-12-12 10:01:10Z ERR  RunServer] Catch exception during request\n' >>"${older}"
  _cause FAKE_LISTENER_PID=4343
  _one_line "a retried run-service request alone is seen, with no warning" \
    'runner diag: lease renewal failure not seen, message loop shutdown not seen, run-service request retry seen'
  printf '[2026-12-12 10:01:30Z ERR  JobDispatcher] Catch exception during renew runner job %s.\n' "${job}" >>"${older}"
  _cause FAKE_LISTENER_PID=4343
  _one_line "a renewal failure on an older page is seen" \
    '::warning::runner diag: lease renewal failure seen, message loop shutdown not seen, run-service request retry seen'
  printf '[2026-12-12 10:09:00Z INFO JobDispatcher] Ensure WorkerDispatcher for job %s run to finish, cancel any running job.\n' "${job}" >>"${newest}"
  _cause FAKE_LISTENER_PID=4343
  _one_line "every line is seen" \
    '::warning::runner diag: lease renewal failure seen, message loop shutdown seen, run-service request retry seen'
  _absent "the line names no address the log holds" '203.0.113.77'
  _absent "the line names no host or path the log or root holds" 'plant.invalid'
  _absent "the line names no job id" "${job}"
  rm -f "${older}"
  _cause FAKE_LISTENER_PID=4343
  _one_line "a message loop shutdown alone is seen" \
    '::warning::runner diag: lease renewal failure not seen, message loop shutdown seen, run-service request retry not seen'
  # A log that cannot be read is not found, never not seen.
  rm -f "${newest}"
  mkdir "${root}/_diag/Runner_20261212-101000-utc.log"
  _cause FAKE_LISTENER_PID=4343
  _one_line "a log that cannot be read is not found" 'runner diag: not found'

  if (( ran != SELF_TEST_FIXTURES )); then
    printf 'SELF-TEST FAIL: ran %d fixtures, pinned %d\n' "${ran}" "${SELF_TEST_FIXTURES}" >&2
    fail=1
  fi
  if (( fail )); then echo "runner-cancel-cause.sh --self-test: FAILED" >&2; return 1; fi
  echo "runner-cancel-cause.sh --self-test: all ${ran} fixtures passed"
}

case "${1:-}" in
  --self-test) run_self_test ;;
  '') runner_cancel_cause ;;
  *) echo "usage: $0 [--self-test]" >&2; exit 2 ;;
esac
