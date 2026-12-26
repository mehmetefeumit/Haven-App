#!/usr/bin/env bash
#
# Every repository guard and self-test, discovered from the tree, run in one
# loop: each row runs whatever failed before it, and the run is red if any row
# is. docs/CI_RESTRUCTURE_PLAN.md, Appendix C.1.
#
# ## Rows, discovered in place
#
#   scripts/ci/check_*.sh              one ENFORCING row, `bash <path>`, group static
#   a .sh, .py or .dart directly in    one SELF-TEST row, `<path> --self-test` run by
#   scripts/ci/ or tooling/e2e/ci/     bash, `python3 -I` or `dart`; group static for
#   whose text contains `--self-test`  scripts/ci/, harness for tooling/e2e/ci/
#
# Adding a guard or a self-test is adding the file. Only what departs from
# that shape is written down, in scripts/ci/guards.manifest (its header lists
# the directives). The match on `--self-test` is on the text, so a script that
# only mentions the flag must say so (`not-a-self-test`) rather than be
# skipped silently, and a check without a self-test must say so too
# (`no-self-test`).
#
# ## The registry is complete, or nothing runs (rc 2)
#
#   - a manifest line that does not parse, names a path that does not exist,
#     or contradicts the tree (a `not-a-self-test` script that has no flag to
#     mention, a `no-self-test` script that has one);
#   - a check with no self-test and no `no-self-test` line;
#   - an enforcing row (`enforce-args`, `enforce-cmd`) that runs `--self-test`;
#   - an `enforce-elsewhere` / `self-test-elsewhere` line whose workflow does
#     not run the script that way in a step that can fail its job, or an
#     `advisory-elsewhere` line whose workflow does not run it at all (the
#     parser is the privacy guard's, scripts/ci/lib/workflow_invocations.awk);
#   - with --baseline: a row the baseline commit had and this tree does not,
#     with no `retired` line, or one it runs another way (its kind or its
#     command), with no `changed` line. Discovery means deleting a guard's file
#     would otherwise just drop its row, and one manifest line could turn an
#     enforcing row into one nothing runs, both green;
#   - an empty set of rows to run.
#
# ## Running
#
# The static group runs its rows side by side, one per core; the harness group
# and every `serial` row run one at a time, because the harness self-tests
# drive watchdogs and wait through fixtures, and timing-based tests run side
# by side would manufacture failures. Each row runs from the repository root
# under `timeout --kill-after=10` (its process group is killed with it), with
# no stdin, its output in <out>/<n>.log. A row passes on exit 0 and on nothing
# else.
#
# Usage:
#   run_guards.sh [--group static|harness|all] [--fast] [--baseline auto|<ref>]
#                 [--out <dir>] [--root <dir>]
#   run_guards.sh --list [--group …] [--fast] [--root <dir>]
#   run_guards.sh --self-test
#
#   --fast       enforcing rows that need no network: the pre-commit set
#   --baseline   compare the row set with a commit's; `auto` takes the run's
#                own baseline (scripts/ci/lib/ci_baseline.sh) and fails when a
#                pull_request or push run is not handed one
#   --out        where each row's log, exit code and duration go: a new or
#                empty directory (default: a fresh temporary one)
#   --list       print the rows, tab-separated:
#                id, group, kind, timeout (s), flags (`-` for none), command
#
# Exit: 0 every row passed; 1 a row failed; 2 the registry is not complete,
# or the runner could not run.
set -euo pipefail

SELF="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
HERE="$(dirname "${SELF}")"
INVOCATIONS_AWK="${HERE}/lib/workflow_invocations.awk"
readonly SELF HERE INVOCATIONS_AWK
readonly DEFAULT_TIMEOUT=600
readonly KILL_AFTER=10

die() { echo "run_guards: $*" >&2; exit 2; }

# ---------------------------------------------------------------------------
# Discovery
# ---------------------------------------------------------------------------

# Manifest state, keyed by path (or by row id for timeout/network/serial/retired).
declare -A M_ARGS=() M_CMD=() M_ELSEWHERE=() M_ADVISORY=() M_LOCAL=() M_NOSELF=() M_NOTSELF=() M_STELSE=()
declare -A M_TIMEOUT=() M_NETWORK=() M_SERIAL=() M_RETIRED=() M_CHANGED=()
ERRORS=()

err() { ERRORS+=("$*"); }

# parse_manifest <file> <strict 0|1>
parse_manifest() {
  local file="$1" strict="$2" n=0 line directive key rest
  [[ -f "${file}" ]] || return 0
  while IFS= read -r line || [[ -n "${line}" ]]; do
    n=$((n + 1))
    [[ "${line}" =~ ^[[:space:]]*(#|$) ]] && continue
    read -r directive key rest <<<"${line}"
    if [[ -z "${key:-}" ]]; then
      (( strict )) && err "guards.manifest:${n}: \`${directive}\` needs a path"
      continue
    fi
    case "${directive}" in
      enforce-args|enforce-cmd|enforce-elsewhere|advisory-elsewhere|local-only|self-test-elsewhere|timeout|no-self-test|not-a-self-test|retired|changed)
        if [[ -z "${rest:-}" ]]; then
          (( strict )) && err "guards.manifest:${n}: \`${directive} ${key}\` needs a value"
          continue
        fi ;;
      network|serial)
        if [[ -n "${rest:-}" ]]; then
          (( strict )) && err "guards.manifest:${n}: \`${directive} ${key}\` takes nothing after the row"
          continue
        fi ;;
      *) (( strict )) && err "guards.manifest:${n}: unknown directive \`${directive}\`"; continue ;;
    esac
    local map
    case "${directive}" in
      enforce-args) map=M_ARGS ;; enforce-cmd) map=M_CMD ;; enforce-elsewhere) map=M_ELSEWHERE ;;
      advisory-elsewhere) map=M_ADVISORY ;; local-only) map=M_LOCAL ;;
      self-test-elsewhere) map=M_STELSE ;; timeout) map=M_TIMEOUT ;; no-self-test) map=M_NOSELF ;;
      not-a-self-test) map=M_NOTSELF ;; retired) map=M_RETIRED ;; changed) map=M_CHANGED ;;
      network) map=M_NETWORK ;;
      serial) map=M_SERIAL ;;
    esac
    if ! store "${map}" "${key}" "${rest:-1}"; then
      (( strict )) && err "guards.manifest:${n}: a second \`${directive}\` for ${key}"
    fi
  done <"${file}"
}

store() { # store <map> <key> <value> — 1 when the key is already there
  local -n _map="$1"
  [[ -z "${_map[$2]+set}" ]] || return 1
  _map["$2"]="$3"
}

launcher() { # launcher <path> -> the command that runs it
  case "$1" in
    *.py) printf 'python3 -I' ;;
    *.dart) printf 'dart' ;;
    *) printf 'bash' ;;
  esac
}

# runs_in_workflow <root> <workflow> <path> <enforcing|selftest> <strength> -> 0
# when a step of the workflow runs the script that way. Strength `gates`: the
# step can fail its job whenever it runs (any `if:`, no continue-on-error);
# `advisory`: any step.
runs_in_workflow() {
  local wf="$1/.github/workflows/$2" esc launch want
  [[ -f "${wf}" ]] || return 1
  esc="$(sed 's/[][\.*^$+?(){}|/]/\\&/g' <<<"$3")"
  launch="$(launcher "$3")"
  launch="${launch// /[[:space:]]+}"
  want="^$4"$'\t'
  [[ "$5" == advisory ]] || want+='(ok|the step is conditional on )'
  awk -v esc="${esc//\\/\\\\}" -v launch="${launch}" -f "${INVOCATIONS_AWK}" "${wf}" \
    | grep -qE "${want}"
}

# Each row: id, group, kind, timeout, flags, command — in the order they run.
ROWS=()

# discover <root> <strict 0|1>: fills ROWS (and ERRORS when strict).
discover() {
  local root="$1" strict="$2" path rel id group kind t flags cmd
  declare -A seen_enforce=()
  ROWS=()
  shopt -s nullglob

  local -a enforce=()
  for path in "${root}"/scripts/ci/check_*.sh; do enforce+=("${path#"${root}/"}"); done
  for rel in "${!M_ARGS[@]}" "${!M_CMD[@]}" "${!M_ELSEWHERE[@]}" "${!M_ADVISORY[@]}" "${!M_LOCAL[@]}"; do
    enforce+=("${rel}")
  done

  local -a selftests=()
  for path in "${root}"/scripts/ci/*.{sh,py,dart} "${root}"/tooling/e2e/ci/*.{sh,py,dart}; do
    grep -qF -- '--self-test' "${path}" && selftests+=("${path#"${root}/"}")
  done

  if (( strict )); then
    for rel in "${!M_ARGS[@]}" "${!M_CMD[@]}" "${!M_ELSEWHERE[@]}" "${!M_ADVISORY[@]}" \
               "${!M_LOCAL[@]}" "${!M_STELSE[@]}" "${!M_NOSELF[@]}" "${!M_NOTSELF[@]}"; do
      [[ -f "${root}/${rel}" ]] || err "guards.manifest names ${rel}, which does not exist"
    done
    for rel in "${!M_CMD[@]}"; do
      [[ -f "${root}/${M_CMD[${rel}]}" ]] || err "enforce-cmd ${rel}: ${M_CMD[${rel}]} does not exist"
    done
  fi

  local sorted
  sorted="$(printf '%s\n' "${enforce[@]}" | sort -u)"
  while IFS= read -r rel; do
    [[ -n "${rel}" && -z "${seen_enforce[${rel}]+x}" ]] || continue
    seen_enforce["${rel}"]=1
    local forms=0
    [[ -n "${M_ARGS[${rel}]+x}" ]] && forms=$((forms + 1))
    [[ -n "${M_CMD[${rel}]+x}" ]] && forms=$((forms + 1))
    [[ -n "${M_ELSEWHERE[${rel}]+x}" ]] && forms=$((forms + 1))
    [[ -n "${M_ADVISORY[${rel}]+x}" ]] && forms=$((forms + 1))
    [[ -n "${M_LOCAL[${rel}]+x}" ]] && forms=$((forms + 1))
    (( strict && forms > 1 )) && err "${rel}: more than one of enforce-args, enforce-cmd, enforce-elsewhere, advisory-elsewhere, local-only"
    id="${rel}" group=static t="${M_TIMEOUT[${rel}]:-${DEFAULT_TIMEOUT}}" flags=""
    [[ -n "${M_NETWORK[${rel}]+x}" ]] && flags+="network,"
    [[ -n "${M_SERIAL[${rel}]+x}" ]] && flags+="serial,"
    if [[ -n "${M_ELSEWHERE[${rel}]+x}" ]]; then
      kind=elsewhere cmd="${M_ELSEWHERE[${rel}]}"
      if (( strict )) && ! runs_in_workflow "${root}" "${cmd}" "${rel}" enforcing gates; then
        err "enforce-elsewhere ${rel}: .github/workflows/${cmd} has no step that runs it and can fail its job"
      fi
    elif [[ -n "${M_ADVISORY[${rel}]+x}" ]]; then
      kind=advisory cmd="${M_ADVISORY[${rel}]}"
      if (( strict )) && ! runs_in_workflow "${root}" "${cmd}" "${rel}" enforcing advisory; then
        err "advisory-elsewhere ${rel}: .github/workflows/${cmd} has no step that runs it"
      fi
    elif [[ -n "${M_LOCAL[${rel}]+x}" ]]; then
      kind=local-only cmd="${M_LOCAL[${rel}]}"
    elif [[ -n "${M_CMD[${rel}]+x}" ]]; then
      kind=enforce cmd="bash ${M_CMD[${rel}]}"
    else
      kind=enforce cmd="$(launcher "${rel}") ${rel}${M_ARGS[${rel}]:+ ${M_ARGS[${rel}]}}"
    fi
    # A self-test proves a guard's fixtures, not the tree, and privacy rule 6
    # reads every enforcing row as the cited guard's enforcement.
    if (( strict )) && [[ "${kind}" == enforce && "${cmd}" == *--self-test* ]]; then
      err "${rel}: an enforcing row may not run \`--self-test\` (\`${cmd}\`)"
    fi
    flags="${flags%,}"
    ROWS+=("${id}"$'\t'"${group}"$'\t'"${kind}"$'\t'"${t}"$'\t'"${flags:--}"$'\t'"${cmd}")
  done <<<"${sorted}"

  if (( strict )); then
    for path in "${root}"/scripts/ci/check_*.sh; do
      rel="${path#"${root}/"}"
      if grep -qF -- '--self-test' "${path}"; then
        [[ -z "${M_NOSELF[${rel}]+x}" ]] || err "no-self-test ${rel}: it mentions --self-test"
      elif [[ -z "${M_NOSELF[${rel}]+x}" ]]; then
        err "${rel} has no self-test and no \`no-self-test\` line saying why"
      fi
    done
    for rel in "${!M_NOTSELF[@]}"; do
      grep -qF -- '--self-test' "${root}/${rel}" 2>/dev/null \
        || err "not-a-self-test ${rel}: it does not mention --self-test"
    done
  fi

  sorted="$(printf '%s\n' "${selftests[@]}" | sort -u)"
  while IFS= read -r rel; do
    [[ -n "${rel}" && -z "${M_NOTSELF[${rel}]+x}" ]] || continue
    id="${rel}:self-test" t="${M_TIMEOUT[${id}]:-${DEFAULT_TIMEOUT}}" flags=""
    case "${rel}" in tooling/*) group=harness ;; *) group=static ;; esac
    [[ -n "${M_NETWORK[${id}]+x}" ]] && flags+="network,"
    [[ -n "${M_SERIAL[${id}]+x}" ]] && flags+="serial,"
    if [[ -n "${M_STELSE[${rel}]+x}" ]]; then
      kind=self-test-elsewhere cmd="${M_STELSE[${rel}]}"
      if (( strict )) && ! runs_in_workflow "${root}" "${cmd}" "${rel}" selftest gates; then
        err "self-test-elsewhere ${rel}: .github/workflows/${cmd} has no step that runs its --self-test and can fail its job"
      fi
    else
      kind=self-test cmd="$(launcher "${rel}") ${rel} --self-test"
    fi
    flags="${flags%,}"
    ROWS+=("${id}"$'\t'"${group}"$'\t'"${kind}"$'\t'"${t}"$'\t'"${flags:--}"$'\t'"${cmd}")
  done <<<"${sorted}"

  if (( strict )); then
    local key
    declare -A ids=()
    for rel in "${ROWS[@]}"; do ids["${rel%%$'\t'*}"]=1; done
    for key in "${!M_TIMEOUT[@]}"; do
      [[ -n "${ids[${key}]+x}" ]] || err "timeout ${key}: no such row"
      [[ "${M_TIMEOUT[${key}]}" =~ ^[1-9][0-9]*$ ]] || err "timeout ${key}: not a whole number of seconds"
    done
    for key in "${!M_NETWORK[@]}" "${!M_SERIAL[@]}"; do
      [[ -n "${ids[${key}]+x}" ]] || err "network/serial ${key}: no such row"
    done
    for key in "${!M_RETIRED[@]}"; do
      [[ -z "${ids[${key}]+x}" ]] || err "retired ${key}: the row is still there"
    done
    for key in "${!M_CHANGED[@]}"; do
      [[ -n "${ids[${key}]+x}" ]] || err "changed ${key}: no such row"
    done
  fi
  shopt -u nullglob
}

load() { # load <root> <strict>
  M_ARGS=() M_CMD=() M_ELSEWHERE=() M_ADVISORY=() M_LOCAL=() M_NOSELF=() M_NOTSELF=() M_STELSE=()
  M_TIMEOUT=() M_NETWORK=() M_SERIAL=() M_RETIRED=() M_CHANGED=()
  parse_manifest "$1/scripts/ci/guards.manifest" "$2"
  discover "$1" "$2"
}

# run_form <row> -> its kind and command: what a `changed` line must explain.
run_form() {
  local id g kind t flags cmd
  IFS=$'\t' read -r id g kind t flags cmd <<<"$1"
  printf '%s %s' "${kind}" "${cmd}"
}

# compare_baseline <root> <ref>: every row the baseline had is here, run the
# same way, or has a line saying why not.
compare_baseline() {
  local root="$1" ref="$2" tmp row id
  local -a head_rows=("${ROWS[@]}")
  declare -A head_form=() retired=() changed=()
  for row in "${ROWS[@]}"; do head_form["${row%%$'\t'*}"]="$(run_form "${row}")"; done
  for row in "${!M_RETIRED[@]}"; do retired["${row}"]=1; done
  for row in "${!M_CHANGED[@]}"; do changed["${row}"]=1; done

  if ! git -C "${root}" cat-file -e "${ref}:scripts/ci/guards.manifest" 2>/dev/null; then
    echo "run_guards: ${ref} has no guards.manifest — the commit that introduces the registry compares with nothing"
    return 0
  fi
  tmp="$(mktemp -d)"
  git -C "${root}" archive "${ref}" scripts/ci tooling/e2e/ci | tar -x -C "${tmp}"
  load "${tmp}" 0
  rm -rf "${tmp}"
  for row in "${ROWS[@]}"; do
    id="${row%%$'\t'*}"
    if [[ -z "${head_form[${id}]+x}" ]]; then
      [[ -n "${retired[${id}]+x}" ]] \
        || err "${id} ran at ${ref} and is gone here, with no \`retired\` line saying why"
    elif [[ "${head_form[${id}]}" != "$(run_form "${row}")" && -z "${changed[${id}]+x}" ]]; then
      err "${id} ran at ${ref} as \`$(run_form "${row}")\` and here as \`${head_form[${id}]}\`, with no \`changed\` line saying why"
    fi
  done
  ROWS=("${head_rows[@]}")
}

# ---------------------------------------------------------------------------
# Running
# ---------------------------------------------------------------------------

# run_row <root> <out> <n> — row <out>/<n>.row, recorded in <out>/<n>.{log,rc,secs}
run_row() {
  local root="$1" out="$2" n="$3" rc=0 start id g kind t flags cmd
  local -a argv
  IFS=$'\t' read -r id g kind t flags cmd <"${out}/${n}.row"
  read -r -a argv <<<"${cmd}"
  start="$(date +%s)"
  ( cd "${root}" && exec timeout --kill-after="${KILL_AFTER}" "${t}" "${argv[@]}" ) \
    </dev/null >"${out}/${n}.log" 2>&1 || rc=$?
  echo "$(( $(date +%s) - start ))" >"${out}/${n}.secs"
  echo "${rc}" >"${out}/${n}.rc"
}

usage() { awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "${SELF}"; }

main() {
  local group=all fast=0 list=0 baseline="" out="" root
  root="$(cd "${HERE}/../.." && pwd)"
  while (( $# )); do
    case "$1" in
      --group) group="${2:?--group needs static, harness or all}"; shift 2 ;;
      --fast) fast=1; shift ;;
      --list) list=1; shift ;;
      --baseline) baseline="${2:?--baseline needs auto or a commit}"; shift 2 ;;
      --out) out="${2:?--out needs a directory}"; shift 2 ;;
      --root) root="${2:?--root needs a directory}"; shift 2 ;;
      --self-test) self_test; return ;;
      -h|--help) usage; return 0 ;;
      __row) shift; run_row "$@"; return 0 ;;
      *) die "unknown argument: $1 (see --help)" ;;
    esac
  done
  [[ "${group}" =~ ^(static|harness|all)$ ]] || die "--group must be static, harness or all"
  [[ -d "${root}" ]] || die "no such root: ${root}"

  load "${root}" 1
  if [[ -n "${baseline}" ]]; then
    if [[ "${baseline}" == auto ]]; then
      # shellcheck source=lib/ci_baseline.sh
      source "${HERE}/lib/ci_baseline.sh"
      baseline="$(ci_baseline)" || exit 2
      [[ -z "${baseline}" ]] || (cd "${root}" && ci_baseline_fetch "${baseline}") \
        || die "could not fetch the baseline commit"
      # The privacy ratchet's row needs the same commit; it is fetched now.
    fi
    [[ -z "${baseline}" ]] || git -C "${root}" cat-file -e "${baseline}^{commit}" 2>/dev/null \
      || die "no such baseline commit: ${baseline}"
    [[ -z "${baseline}" ]] || compare_baseline "${root}" "${baseline}"
  fi
  if (( ${#ERRORS[@]} )); then
    printf 'run_guards: the registry is not complete:\n' >&2
    printf '  %s\n' "${ERRORS[@]}" >&2
    exit 2
  fi

  local -a pick=()
  local row id g kind t flags cmd
  for row in "${ROWS[@]}"; do
    IFS=$'\t' read -r id g kind t flags cmd <<<"${row}"
    [[ "${group}" == all || "${group}" == "${g}" ]] || continue
    if (( fast )); then
      [[ "${kind}" == enforce && ",${flags}," != *,network,* ]] || continue
    fi
    if (( list )); then printf '%s\n' "${row}"; continue; fi
    [[ "${kind}" == enforce || "${kind}" == self-test ]] && pick+=("${row}")
  done
  (( list )) && return 0
  (( ${#pick[@]} )) || die "no rows to run in group ${group}"

  if [[ -z "${out}" ]]; then
    out="$(mktemp -d)"
  fi
  # An earlier run's record of a row would read as this run's.
  [[ ! -d "${out}" || -z "$(ls -A "${out}" 2>/dev/null)" ]] || die "${out} is not empty"
  mkdir -p "${out}" 2>/dev/null && : >"${out}/.writable" 2>/dev/null \
    || die "cannot write to ${out}"

  # Parallel rows first, then the ones that must run alone.
  local i=0 jobs
  jobs="$(nproc 2>/dev/null || echo 4)"
  local -a parallel=() alone=()
  for row in "${pick[@]}"; do
    IFS=$'\t' read -r id g kind t flags cmd <<<"${row}"
    printf '%s\n' "${row}" >"${out}/${i}.row"
    if [[ "${g}" == harness || ",${flags}," == *,serial,* ]]; then alone+=("${i}"); else parallel+=("${i}"); fi
    i=$((i + 1))
  done
  echo "run_guards: ${#pick[@]} row(s) in group ${group} — ${#parallel[@]} side by side on ${jobs} core(s), ${#alone[@]} one at a time"
  if (( ${#parallel[@]} )); then
    # A row that did not finish is reported as such below; xargs' own status adds nothing.
    printf '%s\n' "${parallel[@]}" | xargs -P "${jobs}" -I{} bash "${SELF}" __row "${root}" "${out}" {} || true
  fi
  for i in "${alone[@]}"; do run_row "${root}" "${out}" "${i}"; done

  report "${out}" "${#pick[@]}"
}

# report <out> <count> — the table, the failed rows' logs, the verdict.
report() {
  local out="$1" count="$2" n id g kind t flags cmd rc secs status failed=0
  local summary="${GITHUB_STEP_SUMMARY:-/dev/null}"
  {
    echo "| result | seconds | group | row |"
    echo "|---|---:|---|---|"
  } >>"${summary}"
  for (( n = 0; n < count; n++ )); do
    IFS=$'\t' read -r id g kind t flags cmd <"${out}/${n}.row"
    rc="$(cat "${out}/${n}.rc" 2>/dev/null || echo missing)"
    secs="$(cat "${out}/${n}.secs" 2>/dev/null || echo '?')"
    case "${rc}" in
      0) status=PASS ;;
      124) status="FAIL (timed out after ${t}s)" ;;
      missing) status="FAIL (never finished)" ;;
      *) if (( rc > 128 )); then status="FAIL (killed by signal $((rc - 128)))"; else status="FAIL (rc ${rc})"; fi ;;
    esac
    printf '%-40s %5ss  %-7s %s\n' "${status}" "${secs}" "${g}" "${id}"
    printf '| %s | %s | %s | `%s` |\n' "${status}" "${secs}" "${g}" "${id}" >>"${summary}"
    [[ "${status}" == PASS ]] || failed=$((failed + 1))
  done
  for (( n = 0; n < count; n++ )); do
    [[ "$(cat "${out}/${n}.rc" 2>/dev/null)" == 0 ]] && continue
    IFS=$'\t' read -r id g kind t flags cmd <"${out}/${n}.row"
    if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
      echo "::group::FAILED ${id} — ${cmd}"
      cat "${out}/${n}.log" 2>/dev/null || true
      echo "::endgroup::"
      echo "::error title=${id}::${id} failed: ${cmd}"
    else
      echo "FAILED ${id} — ${cmd}"
      sed 's/^/    /' "${out}/${n}.log" 2>/dev/null || true
    fi
  done
  if (( failed )); then
    echo "run_guards: ${failed} of ${count} row(s) FAILED"
    exit 1
  fi
  echo "run_guards: all ${count} row(s) passed"
}

# ---------------------------------------------------------------------------
# Self-test: fixture registries in a temporary tree, run through this script.
# ---------------------------------------------------------------------------

# _fx_script <root> <rel> <enforcing body> <self-test body>
# A guard that handles --self-test; either body may be `-` for "no such mode".
# _alive <pid>: running, not a zombie an orphan-reaping init has yet to collect.
_alive() { [[ "$(ps -o stat= -p "$1" 2>/dev/null)" =~ ^[^Z] ]]; }

_fx_script() {
  local file="$1/$2"
  mkdir -p "$(dirname "${file}")"
  {
    echo '#!/usr/bin/env bash'
    if [[ "$4" != - ]]; then
      echo 'if [[ "${1:-}" == "--self-test" ]]; then'
      printf '  %s\n' "$4"
      echo '  exit 0'
      echo 'fi'
    fi
    printf '%s\n' "$3"
  } >"${file}"
}

# _fx_base <root> — a complete registry: two checks, a harness self-test.
_fx_base() {
  [[ ! -d "$1" ]] || find "$1" -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf {} +
  mkdir -p "$1/scripts/ci" "$1/tooling/e2e/ci" "$1/.github/workflows"
  : >"$1/scripts/ci/guards.manifest"
  _fx_script "$1" scripts/ci/check_a.sh 'echo ran:check_a' 'echo ran:check_a:self-test'
  _fx_script "$1" scripts/ci/check_b.sh 'echo ran:check_b' 'echo ran:check_b:self-test'
  _fx_script "$1" tooling/e2e/ci/h.sh 'exit 1' 'echo ran:h:self-test'
}

self_test() {
  local tmp fx out fails=0 total=0
  tmp="$(mktemp -d)"
  SELF_TEST_TMP="${tmp}"
  trap 'rm -rf "${SELF_TEST_TMP}"' EXIT
  fx="${tmp}/fx" out="${tmp}/out"

  _clean_env() { unset GITHUB_ACTIONS GITHUB_STEP_SUMMARY GITHUB_EVENT_NAME PR_BASE_SHA PUSH_BEFORE; }
  _verdict() { # _verdict <label> <ok 0|1> [detail]
    total=$((total + 1))
    if (( $2 == 0 )); then
      printf '  PASS %s\n' "$1"
    else
      printf '  FAIL %s%s\n' "$1" "${3:+ — $3}" >&2
      fails=$((fails + 1))
    fi
  }
  # _run <want-rc> [runner args...] — runs the runner on the fixture into
  # ${tmp}/stdout, a fresh ${out}; 0 when the exit code is the one wanted.
  _run() {
    local want="$1" got=0
    shift
    rm -rf "${out}"
    ( _clean_env
      bash "${SELF}" --root "${fx}" "$@" ) >"${tmp}/stdout" 2>&1 </dev/null || got=$?
    RAN_RC="${got}"
    [[ "${got}" == "${want}" ]]
  }
  _says() { grep -qE -- "$1" "${tmp}/stdout"; }
  _case() { # _case <label> <want-rc> <stdout ERE or -> [runner args...]
    local label="$1" want="$2" pat="$3"
    shift 3
    if _run "${want}" "$@" && { [[ "${pat}" == - ]] || _says "${pat}"; }; then
      _verdict "${label}" 0
    else
      _verdict "${label}" 1 "rc ${RAN_RC}, want ${want}; output: $(tr '\n' '|' <"${tmp}/stdout" | cut -c1-300)"
    fi
  }

  echo "run_guards --self-test"

  # --- every row runs, and runs as declared ---------------------------------
  _fx_base "${fx}"
  _case 'a complete registry passes, every row run' 0 'all 5 row\(s\) passed' --out "${out}"
  _verdict 'each row writes its own log, from the repository root' \
    "$(grep -l 'ran:check_a$' "${out}"/*.log >/dev/null && grep -l 'ran:check_a:self-test' "${out}"/*.log >/dev/null \
       && grep -l 'ran:h:self-test' "${out}"/*.log >/dev/null && echo 0 || echo 1)"
  _case 'the static group leaves the harness rows out' 0 'all 4 row\(s\) passed' --group static --out "${out}"
  _case 'the harness group runs only the harness rows' 0 'all 1 row\(s\) passed' --group harness --out "${out}"

  _fx_script "${fx}" scripts/ci/check_b.sh 'echo ran:check_b; exit 1' 'echo ok'
  _fx_script "${fx}" scripts/ci/check_c.sh 'echo ran:check_c' 'echo ok'
  printf 'serial scripts/ci/check_a.sh\nserial scripts/ci/check_b.sh\nserial scripts/ci/check_c.sh\n' \
    >"${fx}/scripts/ci/guards.manifest"
  _case 'a failing row fails the run' 1 'FAIL \(rc 1\) .* scripts/ci/check_b\.sh$' --group static --out "${out}"
  _verdict '…and the row after it still ran, and passed' \
    "$(grep -qE '^PASS .* scripts/ci/check_c\.sh$' "${tmp}/stdout" && grep -ql 'ran:check_c' "${out}"/*.log && echo 0 || echo 1)"
  : >"${fx}/scripts/ci/guards.manifest"
  _case '…and side by side, every other row still passes' 1 '^PASS .* scripts/ci/check_c\.sh$' --group static
  _run 1 --group static
  _verdict '…and the failed row is counted' "$(_says '1 of 6 row\(s\) FAILED' && echo 0 || echo 1)"
  _run 1 --group static
  _verdict "…and its log is shown under the row's name" \
    "$(_says '^FAILED scripts/ci/check_b\.sh' && _says '^    ran:check_b$' && echo 0 || echo 1)"
  ( _clean_env; export GITHUB_ACTIONS=true; bash "${SELF}" --root "${fx}" --group static ) >"${tmp}/stdout" 2>&1 || true
  _verdict 'on GitHub the failure is an annotation and a log group' \
    "$(_says '^::error title=scripts/ci/check_b\.sh::' && _says '^::group::FAILED scripts/ci/check_b\.sh' && echo 0 || echo 1)"
  ( _clean_env; export GITHUB_STEP_SUMMARY="${tmp}/summary"; bash "${SELF}" --root "${fx}" --group static ) >/dev/null 2>&1 || true
  _verdict 'the table also goes to the step summary' \
    "$(grep -qE '^\| FAIL \(rc 1\) \| [0-9]+ \| static \| `scripts/ci/check_b\.sh` \|$' "${tmp}/summary" 2>/dev/null && echo 0 || echo 1)"

  _fx_base "${fx}"
  _fx_script "${fx}" scripts/ci/check_slow.sh "sleep 3017 & echo \$! >'${tmp}/slow.pid'; wait" 'echo ok'
  printf 'timeout scripts/ci/check_slow.sh 1\n' >"${fx}/scripts/ci/guards.manifest"
  local t0=${SECONDS}
  _case 'a row past its timeout fails the run' 1 'FAIL \(timed out after 1s\) .* scripts/ci/check_slow\.sh$' --group static
  _verdict '…is stopped, with what it started, long before it would end' \
    "$( (( SECONDS - t0 < 20 )) && [[ -s "${tmp}/slow.pid" ]] && ! _alive "$(<"${tmp}/slow.pid")" && echo 0 || echo 1)"
  _verdict '…and the other rows complete' "$(_says '^PASS .* scripts/ci/check_a\.sh$' && echo 0 || echo 1)"

  _fx_base "${fx}"
  _fx_script "${fx}" scripts/ci/check_kill.sh 'kill -9 $$' 'echo ok'
  _case 'a row killed by a signal fails the run' 1 'FAIL \(killed by signal 9\) .* scripts/ci/check_kill\.sh$' --group static

  _fx_base "${fx}"
  _fx_script "${fx}" scripts/ci/check_stdin.sh 'if read -r _; then exit 1; fi' 'echo ok'
  _case 'a row reads no input' 0 - --group static

  _fx_base "${fx}"
  printf 'enforce-args tooling/e2e/ci/h.sh --check\nnetwork scripts/ci/check_b.sh\n' >"${fx}/scripts/ci/guards.manifest"
  _fx_script "${fx}" tooling/e2e/ci/h.sh '[[ "${1:-}" == --check ]] || exit 1' 'echo ok'
  _case 'an enforce-args row runs with its arguments' 0 'all 6 row\(s\) passed'
  bash "${SELF}" --root "${fx}" --list --fast | cut -f1 | sort >"${tmp}/fast" 2>/dev/null || true
  _verdict '--fast keeps every enforcing row that needs no network, and nothing else' \
    "$(printf 'scripts/ci/check_a.sh\ntooling/e2e/ci/h.sh\n' | cmp -s - "${tmp}/fast" && echo 0 || echo 1)"

  _fx_base "${fx}"
  _fx_script "${fx}" scripts/ci/wrap.sh 'echo wrapped' -
  printf 'enforce-cmd scripts/ci/check_a.sh scripts/ci/wrap.sh\n' >"${fx}/scripts/ci/guards.manifest"
  _run 0 --list
  _verdict 'an enforce-cmd row runs its wrapper instead' \
    "$(grep -qxF "scripts/ci/check_a.sh	static	enforce	600	-	bash scripts/ci/wrap.sh" "${tmp}/stdout" && echo 0 || echo 1)"
  printf 'enforce-args scripts/ci/check_a.sh --self-test\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'an enforcing row that runs only --self-test is an error' 2 'check_a\.sh: an enforcing row may not run `--self-test`'

  _fx_base "${fx}"
  _fx_script "${fx}" tooling/e2e/ci/p.py 'pass' -
  printf '# --self-test\n' >>"${fx}/tooling/e2e/ci/p.py"
  printf '// --self-test\n' >"${fx}/scripts/ci/d.dart"
  _run 0 --list
  _verdict 'Python runs under python3 -I and Dart under dart, each in its group' \
    "$(grep -qP '^tooling/e2e/ci/p\.py:self-test\tharness\tself-test\t600\t-\tpython3 -I tooling/e2e/ci/p\.py --self-test$' "${tmp}/stdout" \
       && grep -qP '^scripts/ci/d\.dart:self-test\tstatic\tself-test\t600\t-\tdart scripts/ci/d\.dart --self-test$' "${tmp}/stdout" \
       && echo 0 || echo 1)"

  _fx_base "${fx}"
  _fx_script "${fx}" tooling/e2e/ci/l1.sh 'exit 1' 'mkdir "$LOCKDIR" || exit 1; sleep 1; rmdir "$LOCKDIR"'
  _fx_script "${fx}" tooling/e2e/ci/l2.sh 'exit 1' 'mkdir "$LOCKDIR" || exit 1; sleep 1; rmdir "$LOCKDIR"'
  ( _clean_env; export LOCKDIR="${tmp}/lock"; bash "${SELF}" --root "${fx}" --group harness ) >"${tmp}/stdout" 2>&1 \
    && _verdict 'harness rows run one at a time' 0 || _verdict 'harness rows run one at a time' 1

  # --- the registry is complete, or nothing runs ---------------------------------
  rm -rf "${fx}"; mkdir -p "${fx}/scripts/ci"
  _case 'an empty registry is an error' 2 'no rows to run'

  _fx_base "${fx}"
  _fx_script "${fx}" scripts/ci/check_bare.sh 'exit 0' -
  _case 'a check with no self-test and no no-self-test line is an error' 2 'check_bare\.sh has no self-test'
  printf 'no-self-test scripts/ci/check_bare.sh one grep, nothing to fixture\n' >"${fx}/scripts/ci/guards.manifest"
  _case '…and with one, it runs' 0 'all 6 row\(s\) passed'
  printf 'no-self-test scripts/ci/check_a.sh it has none\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'no-self-test on a check that has one is an error' 2 'no-self-test scripts/ci/check_a\.sh: it mentions'

  _fx_base "${fx}"
  printf '# says --self-test, runs nothing\n' >"${fx}/tooling/e2e/ci/lib.sh"
  _case 'a script that only mentions --self-test runs as one until it is declared' 0 '^PASS .* tooling/e2e/ci/lib\.sh:self-test$'
  printf 'not-a-self-test tooling/e2e/ci/lib.sh only mentions the flag\n' >"${fx}/scripts/ci/guards.manifest"
  _case '…and once declared, it is not a row' 0 'all 5 row\(s\) passed'
  printf 'not-a-self-test scripts/ci/check_a.sh\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'a manifest line with no value is an error' 2 'needs a value'
  printf 'not-a-self-test scripts/ci/nope.sh gone\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'a manifest line naming a missing path is an error' 2 'names scripts/ci/nope\.sh, which does not exist'
  printf 'enforce-sideways scripts/ci/check_a.sh x\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'an unknown directive is an error' 2 'unknown directive'
  printf 'timeout scripts/ci/check_z.sh 5\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'a timeout for no row is an error' 2 'timeout scripts/ci/check_z\.sh: no such row'
  printf 'serial scripts/ci/check_a.sh\nserial scripts/ci/check_a.sh\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'a directive given twice for one row is an error' 2 'a second `serial`'

  _fx_base "${fx}"
  _fx_script "${fx}" scripts/ci/check_far.sh 'exit 1' 'echo ok'
  _fx_wf() { printf 'jobs:\n  j:\n    steps:\n      - name: s\n%s\n' "$1" >"${fx}/.github/workflows/far.yml"; }
  printf 'enforce-elsewhere scripts/ci/check_far.sh far.yml\n' >"${fx}/scripts/ci/guards.manifest"
  _fx_wf '        run: bash scripts/ci/check_far.sh'
  _case 'an enforce-elsewhere row whose workflow runs it is not run here' 0 'all 6 row\(s\) passed'
  _fx_wf $'        if: always()\n        run: bash scripts/ci/check_far.sh'
  _case '…whatever its condition' 0 'all 6 row\(s\) passed'
  _fx_wf '        run: bash scripts/ci/check_far.sh --self-test'
  _case '…but one whose workflow only runs its self-test is an error' 2 'enforce-elsewhere scripts/ci/check_far\.sh'
  _fx_wf $'        continue-on-error: true\n        run: bash scripts/ci/check_far.sh'
  _case '…and so is one whose step cannot fail its job' 2 'enforce-elsewhere scripts/ci/check_far\.sh'
  _fx_wf "        run: echo 'bash scripts/ci/check_far.sh'"
  _case '…and so is one that only names it in a string' 2 'enforce-elsewhere scripts/ci/check_far\.sh'
  printf 'enforce-elsewhere scripts/ci/check_far.sh none.yml\n' >"${fx}/scripts/ci/guards.manifest"
  _case '…and so is one naming a workflow that does not exist' 2 'enforce-elsewhere scripts/ci/check_far\.sh'
  printf 'advisory-elsewhere scripts/ci/check_far.sh far.yml\n' >"${fx}/scripts/ci/guards.manifest"
  _fx_wf $'        continue-on-error: true\n        run: bash scripts/ci/check_far.sh'
  _case 'an advisory-elsewhere row is not run here, whatever its step' 0 'all 6 row\(s\) passed'
  _fx_wf '        run: echo nothing'
  _case '…but its workflow must still run it' 2 'advisory-elsewhere scripts/ci/check_far\.sh: .* has no step that runs it'
  printf 'local-only scripts/ci/check_far.sh a mirror of far.yml, run by hand\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'a local-only row is not run here' 0 'all 6 row\(s\) passed'
  printf 'local-only scripts/ci/check_far.sh x\nenforce-args scripts/ci/check_far.sh --y\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'a row given two ways to run is an error' 2 'more than one of'

  _fx_base "${fx}"
  printf 'self-test-elsewhere scripts/ci/check_b.sh far.yml\n' >"${fx}/scripts/ci/guards.manifest"
  _fx_wf '        run: bash scripts/ci/check_b.sh --self-test'
  _case 'a self-test-elsewhere row whose workflow runs it is not run here' 0 'all 4 row\(s\) passed'
  _fx_wf '        run: bash scripts/ci/check_b.sh'
  _case '…but one whose workflow does not run its self-test is an error' 2 'self-test-elsewhere scripts/ci/check_b\.sh'

  _fx_base "${fx}"
  _case 'an output directory that cannot be written is an error' 2 'cannot write' --out "${fx}/scripts/ci/check_a.sh/x"
  mkdir -p "${tmp}/used" && : >"${tmp}/used/1.rc"
  _case 'an output directory an earlier run used is an error' 2 'is not empty' --out "${tmp}/used"

  # --- a row cannot disappear silently ---------------------------------------
  _fx_base "${fx}"
  git -C "${fx}" init -q
  git -C "${fx}" -c user.name=t -c user.email=t@t add -A
  git -C "${fx}" -c user.name=t -c user.email=t@t commit -qm base
  local base
  base="$(git -C "${fx}" rev-parse HEAD)"
  _case 'the same rows as the baseline pass' 0 'all 5 row\(s\) passed' --baseline "${base}"
  rm "${fx}/scripts/ci/check_b.sh"
  _case 'a guard deleted since the baseline is an error' 2 'scripts/ci/check_b\.sh ran at .* and is gone here' --baseline "${base}"
  printf 'retired scripts/ci/check_b.sh folded into check_a\nretired scripts/ci/check_b.sh:self-test folded into check_a\n' \
    >"${fx}/scripts/ci/guards.manifest"
  _case '…and retiring it, with a reason, passes' 0 'all 3 row\(s\) passed' --baseline "${base}"
  printf 'retired scripts/ci/check_a.sh not really\n' >>"${fx}/scripts/ci/guards.manifest"
  _case 'retiring a row that is still there is an error' 2 'retired scripts/ci/check_a\.sh: the row is still there' --baseline "${base}"
  _fx_base "${fx}"
  _fx_script "${fx}" scripts/ci/check_a.sh 'echo ran:check_a' -
  printf 'no-self-test scripts/ci/check_a.sh dropped\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'a self-test dropped since the baseline is an error' 2 'check_a\.sh:self-test ran at' --baseline "${base}"
  _fx_base "${fx}"
  printf 'local-only scripts/ci/check_a.sh moved\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'an enforcing row made local-only since the baseline is an error' 2 \
    'check_a\.sh ran at .* as `enforce bash scripts/ci/check_a\.sh` and here as `local-only moved`' --baseline "${base}"
  printf 'changed scripts/ci/check_a.sh run by hand from now on\n' >>"${fx}/scripts/ci/guards.manifest"
  _case '…and saying why, in a changed line, passes' 0 'all 4 row\(s\) passed' --baseline "${base}"
  printf 'changed scripts/ci/check_zz.sh x\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'a changed line naming no row is an error' 2 'changed scripts/ci/check_zz\.sh: no such row'
  : >"${fx}/scripts/ci/guards.manifest"
  _case 'a baseline commit that does not exist is an error' 2 'no such baseline commit' \
    --baseline 0123456789abcdef0123456789abcdef01234567
  _fx_base "${fx}"
  printf 'enforce-args tooling/e2e/ci/h.sh --check\n' >"${fx}/scripts/ci/guards.manifest"
  _fx_script "${fx}" tooling/e2e/ci/h.sh 'exit 0' 'echo ok'
  git -C "${fx}" -c user.name=t -c user.email=t@t add -A
  git -C "${fx}" -c user.name=t -c user.email=t@t commit -qm with-args
  base="$(git -C "${fx}" rev-parse HEAD)"
  printf 'enforce-args tooling/e2e/ci/h.sh --other\n' >"${fx}/scripts/ci/guards.manifest"
  _case 'a row whose arguments changed since the baseline is an error' 2 \
    'h\.sh ran at .* as `enforce bash tooling/e2e/ci/h\.sh --check`' --baseline "${base}"
  : >"${fx}/scripts/ci/guards.manifest"
  _case 'a row only the manifest made, dropped from it, is an error' 2 'tooling/e2e/ci/h\.sh ran at' --baseline "${base}"
  git -C "${fx}" rm -q --cached scripts/ci/guards.manifest
  git -C "${fx}" -c user.name=t -c user.email=t@t commit -qm no-manifest
  _case 'a baseline with no registry compares with nothing' 0 'compares with nothing' --baseline "$(git -C "${fx}" rev-parse HEAD)"
  ( _clean_env; export GITHUB_EVENT_NAME=pull_request; bash "${SELF}" --root "${fx}" --baseline auto ) \
    >"${tmp}/stdout" 2>&1 && RAN_RC=0 || RAN_RC=$?
  _verdict 'a pull request handed no baseline is an error' \
    "$( [[ "${RAN_RC}" == 2 ]] && _says 'no PR_BASE_SHA' && echo 0 || echo 1)"

  if (( fails )); then
    echo "run_guards --self-test: ${fails} of ${total} case(s) FAILED" >&2
    exit 1
  fi
  echo "OK: run_guards --self-test passed (${total}/${total})"
}

main "$@"
