#!/usr/bin/env bash
#
# Counts, in the runner listener's own `_diag` logs, the lines that tell a lost
# job lock apart from every other way a launch gate can end `cancelled`.
#
# ## Why
#
# A host-wide egress block (the iOS gate's pf block, setup-network-guard.sh's
# REJECT on OUTPUT) starves the listener's job-lock renewal, and the job ends
# `cancelled` in the blocked step with no verdict (docs/LAUNCH_GATE.md). The
# mechanism named there — actions/runner v2.338.2's run-service
# RenewJobRequestAsync faulting on a `request` it never assigns, before it can
# log a retry — is read from the runner's source, never from a runner that hit
# it. The listener logs to `<runner root>/_diag/Runner_*.log`, which no API
# serves, so the launch gates run this once their block is released and only
# when the blocked step was cancelled. The signature the source predicts: at
# least one `Catch exception during renew runner job` and no `Retrying lock
# renewal`.
#
# Nothing decides on this output. scripts/ci/rerun_runner_losses.sh judges a
# cancelled job from the job list, annotations and job log alone; this is
# evidence for a human reading the log.
#
# It prints counts and nothing else — never a log line, a path, a host or a
# job id — because a runner log carries all of those and this output reaches
# the job log. It always exits 0: a runner with no readable `_diag` is a
# finding, not a failure.
#
# Usage:
#   runner-diag-counts.sh
#   runner-diag-counts.sh --self-test

set -euo pipefail

readonly SCRIPT_NAME="runner-diag-counts.sh"

readonly -a PHRASES=(
  'Successfully renew job'
  'Catch exception during renew runner job'
  'NullReferenceException'
  'Retrying lock renewal'
  'with result: Abandoned'
)

# listener_diag_dir — the `_diag` beside the running listener's `bin/`. The
# listener is found by its absolute executable path; a relative one says
# nothing about where its root is, so it is not guessed at.
listener_diag_dir() {
  local cmd exe
  while IFS= read -r cmd; do
    exe="${cmd%% *}"
    [[ "${exe}" == /*/bin/Runner.Listener ]] || continue
    printf '%s\n' "${exe%/bin/Runner.Listener}/_diag"
    return 0
  done < <(ps -A -o command= 2>/dev/null || true)
  return 1
}

report() {
  local dir='' f phrase n total present
  local -a logs=()
  if ! dir="$(listener_diag_dir)"; then
    printf 'runner _diag: no running listener found\n'
    return 0
  fi
  for f in "${dir}"/Runner_*.log; do
    [[ -f "${f}" && -r "${f}" ]] && logs+=("${f}")
  done
  if ((${#logs[@]} == 0)); then
    printf 'runner _diag: no listener log readable\n'
    return 0
  fi
  printf 'runner _diag: %d listener log(s) read\n' "${#logs[@]}"
  local -A count=()
  for phrase in "${PHRASES[@]}"; do
    total=0
    for f in "${logs[@]}"; do
      n="$(LC_ALL=C grep -acF -- "${phrase}" "${f}" || true)"
      total=$((total + ${n:-0}))
    done
    count["${phrase}"]="${total}"
    printf '  %s: %d\n' "${phrase}" "${total}"
  done
  present=no
  if ((count['Catch exception during renew runner job'] > 0 \
       && count['Retrying lock renewal'] == 0)); then
    present=yes
  fi
  printf '  renewal threw with no retry logged: %s\n' "${present}"
}

# ---------------------------------------------------------------------------
# --self-test — a stub `ps` on PATH and planted runner roots. No runner.
# ---------------------------------------------------------------------------

readonly SELF_TEST_FIXTURES=9

self_test() {
  local tmp n=0 fails=0 out nonzero=''
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064  # expand now
  trap "rm -rf '${tmp}'" EXIT
  local self="${BASH_SOURCE[0]}" root="${tmp}/runners/2.338.2"
  mkdir -p "${tmp}/bin" "${root}/bin" "${root}/_diag/pages"
  cat >"${tmp}/bin/ps" <<'EOF'
#!/usr/bin/env bash
cat "${STUB_PS_TABLE}"
EOF
  chmod +x "${tmp}/bin/ps"

  _ok() { # <0|1> <label>
    n=$((n + 1))
    if [[ "$1" == 0 ]]; then
      printf '  PASS %s\n' "$2"
    else
      printf '  FAIL %s\n' "$2"
      sed 's/^/       | /' "${out}"
      fails=1
    fi
  }
  _run() { # <ps-table-text>
    printf '%s\n' "$1" >"${tmp}/ps.table"
    out="${tmp}/out.$n"
    PATH="${tmp}/bin:${PATH}" STUB_PS_TABLE="${tmp}/ps.table" bash "${self}" >"${out}" 2>&1 \
      || nonzero="${nonzero} $n"
  }
  # Every line this may print, as a closed set: a leak needs a line outside it.
  _shape() {
    ! grep -vE '^(runner _diag: (no running listener found|no listener log readable|[0-9]+ listener log\(s\) read)|  (Successfully renew job|Catch exception during renew runner job|NullReferenceException|Retrying lock renewal|with result: Abandoned): [0-9]+|  renewal threw with no retry logged: (yes|no))$' "${out}"
  }

  local table="/usr/sbin/sshd -D
${root}/bin/Runner.Listener run --startuptype service
${root}/bin/Runner.Worker spawnclient 102 105"
  local needle='pipelines-needle.example.invalid job 146268482034'

  # (1) The source's prediction, planted line for line beside identifiers a
  # real listener log carries; only counts come out.
  {
    printf '[2026-12-07 09:24:10Z INFO JobDispatcher] Successfully renew job %s\n' "${needle}"
    printf '[2026-12-07 09:25:10Z ERR  JobDispatcher] Catch exception during renew runner job %s\n' "${needle}"
    printf '[2026-12-07 09:25:10Z ERR  JobDispatcher] System.NullReferenceException: Object reference not set\n'
    printf '[2026-12-07 09:29:58Z INFO JobDispatcher] Job request %s processed with result: Abandoned\n' "${needle}"
  } >"${root}/_diag/Runner_20261207-091300-utc.log"
  printf 'Successfully renew job\n' >"${root}/_diag/Runner_20261207-091200-utc.log"
  _run "${table}"
  _ok "$(grep -qx 'runner _diag: 2 listener log(s) read' "${out}" \
          && grep -qx '  Successfully renew job: 2' "${out}" \
          && grep -qx '  Catch exception during renew runner job: 1' "${out}" \
          && grep -qx '  NullReferenceException: 1' "${out}" \
          && grep -qx '  Retrying lock renewal: 0' "${out}" \
          && grep -qx '  with result: Abandoned: 1' "${out}" \
          && grep -qx '  renewal threw with no retry logged: yes' "${out}" && echo 0 || echo 1)" \
      '(1) the predicted lines are counted across the listener logs'
  _ok "$(! grep -qF -e "${needle}" -e "${tmp}" -e '2026-12-07' "${out}" && _shape && echo 0 || echo 1)" \
      '(2) …and nothing but counts is printed: no line, path, host, id or instant'

  # (3) A retry logged is not the signature.
  printf 'Retrying lock renewal\n' >>"${root}/_diag/Runner_20261207-091300-utc.log"
  _run "${table}"
  _ok "$(grep -qx '  renewal threw with no retry logged: no' "${out}" && _shape && echo 0 || echo 1)" \
      '(3) a renewal retry logged reads no'

  # (4) Only top-level listener logs count: a worker log, a nested file, a
  # directory and a dangling link named like one are not read.
  rm -f "${root}"/_diag/Runner_*.log
  printf 'Catch exception during renew runner job\n' >"${root}/_diag/Worker_20261207-091300-utc.log"
  printf 'Catch exception during renew runner job\n' >"${root}/_diag/pages/Runner_nested.log"
  mkdir "${root}/_diag/Runner_dir.log"
  ln -s "${tmp}/absent" "${root}/_diag/Runner_dangling.log"
  _run "${table}"
  _ok "$(grep -qx 'runner _diag: no listener log readable' "${out}" && _shape && echo 0 || echo 1)" \
      '(4) worker logs, nested files, directories and dangling links are not read'

  # (5) A listener log with none of the phrases: all zeros, signature no.
  printf 'nothing of note\n' >"${root}/_diag/Runner_20261207-091400-utc.log"
  _run "${table}"
  _ok "$(grep -qx 'runner _diag: 1 listener log(s) read' "${out}" \
          && [[ "$(grep -c ': 0$' "${out}")" == 5 ]] \
          && grep -qx '  renewal threw with no retry logged: no' "${out}" && _shape && echo 0 || echo 1)" \
      '(5) a log with none of the phrases counts zero'

  # (6) No listener in the process table.
  _run "/usr/sbin/sshd -D"
  _ok "$(grep -qx 'runner _diag: no running listener found' "${out}" && _shape && echo 0 || echo 1)" \
      '(6) no running listener is said so'

  # (7) A listener started by a relative path names no root.
  _run "./bin/Runner.Listener run"
  _ok "$(grep -qx 'runner _diag: no running listener found' "${out}" && _shape && echo 0 || echo 1)" \
      '(7) a relative listener path is not guessed at'

  # (8) A listener whose root has no `_diag`.
  _run "${tmp}/elsewhere/bin/Runner.Listener run"
  _ok "$(grep -qx 'runner _diag: no listener log readable' "${out}" && _shape && echo 0 || echo 1)" \
      '(8) a root without _diag is said so'

  # (9) Every outcome above exited 0: the step is evidence, never a verdict.
  out="${tmp}/out.rc"
  printf 'non-zero after fixture(s):%s\n' "${nonzero}" >"${out}"
  _ok "$([[ -z "${nonzero}" ]] && echo 0 || echo 1)" '(9) every outcome above exits 0'

  if ((n != SELF_TEST_FIXTURES)); then
    printf '%s --self-test: ran %d fixture(s), expected exactly %d.\n' \
      "${SCRIPT_NAME}" "${n}" "${SELF_TEST_FIXTURES}" >&2
    return 1
  fi
  if ((fails != 0)); then
    printf '%s --self-test: FAILED\n' "${SCRIPT_NAME}" >&2
    return 1
  fi
  printf 'OK: %s --self-test passed (%d/%d fixtures).\n' "${SCRIPT_NAME}" "${n}" "${SELF_TEST_FIXTURES}"
}

case "${1:-}" in
  --self-test) self_test ;;
  '') report ;;
  *) printf 'usage: %s [--self-test]\n' "${SCRIPT_NAME}" >&2; exit 2 ;;
esac
