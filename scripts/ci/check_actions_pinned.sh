#!/usr/bin/env bash
# CI guard: every action and reusable workflow CI runs is named by a full
# commit SHA.
#
# A tag or branch is a name its owner can move: `actions/checkout@v7` runs
# whatever that tag points at when the job starts, with this repository's
# token and secrets, and nothing in a diff shows the change. It also made a
# run depend on GitHub resolving the name ("Unable to resolve action
# `subosito/flutter-action@v2`, unable to find version `v2`", CI run
# 49141507340). A commit SHA names bytes.
#
# Rule: in .github/workflows/*.yml, and in any action.yml / action.yaml under
# .github/actions/, a `uses:` value is either
#   * a path into this repository (`./...`), or
#   * `<owner>/<repo>[/<path>]@<40 lowercase hex>` followed, on the same line,
#     by a comment naming the release or branch the commit was taken from
#     (`# v7.0.1`), which is what Dependabot rewrites with the SHA and what a
#     reviewer reads.
# Anything else is refused, a `docker://` reference included, and so is a
# `uses` key spelled so that the line is not read as one (`uses :`, a quoted
# key, a flow mapping).
#
# Not checked: that the comment names the commit beside it. That needs the
# action's repository, and this guard reads only the checked-out tree.
#
# `dtolnay/rust-toolchain` is pinned to its `master` branch with an explicit
# `toolchain:` input, never to its `stable` branch: that branch is re-created
# at every Rust release, so a commit taken from it is soon on no branch at all.
#
# Usage:
#   check_actions_pinned.sh [<root>]
#   check_actions_pinned.sh --self-test
#
# Exit: 0 holds; 1 a reference is not pinned; 2 no `uses:` was found (the rule
# would be vacuous), or a failed self-test.

set -euo pipefail
export LC_ALL=C

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly REPO_ROOT

readonly PINNED_RE='^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+(/[A-Za-z0-9_./-]+)?@[0-9a-f]{40}$'
readonly LOOSE_KEY_RE='(^|[[:space:]{,-])["'"'"']?uses["'"'"']?[[:space:]]*:'

check() {
  local root="$1" f line n value comment seen=0 rc=0
  local files=()
  shopt -s nullglob
  files=("${root}"/.github/workflows/*.yml "${root}"/.github/workflows/*.yaml)
  shopt -u nullglob
  if [[ -d "${root}/.github/actions" ]]; then
    while IFS= read -r f; do files+=("${f}"); done \
      < <(find "${root}/.github/actions" -type f \( -name action.yml -o -name action.yaml \) | sort)
  fi
  for f in "${files[@]}"; do
    n=0
    while IFS= read -r line || [[ -n "${line}" ]]; do
      n=$(( n + 1 ))
      if [[ ! "${line}" =~ ^[[:space:]]*(-[[:space:]]+)?uses:[[:space:]]*(.*)$ ]]; then
        if [[ ! "${line}" =~ ^[[:space:]]*# && "${line}" =~ ${LOOSE_KEY_RE} ]]; then
          echo "FAIL ${f#"${root}/"}:${n}: a \`uses\` key spelled so this guard cannot read it; write it as \`uses: <reference>\` on a line of its own"
          seen=$(( seen + 1 )); rc=1
        fi
        continue
      fi
      seen=$(( seen + 1 ))
      value="${BASH_REMATCH[2]}"
      comment=''
      if [[ "${value}" =~ ^([^[:space:]]*)[[:space:]]+#[[:space:]]*(.*)$ ]]; then
        value="${BASH_REMATCH[1]}"; comment="${BASH_REMATCH[2]}"
      fi
      value="${value%"${value##*[![:space:]]}"}"
      value="${value#[\"\']}"; value="${value%[\"\']}"
      [[ "${value}" == ./* ]] && continue
      if [[ ! "${value}" =~ ${PINNED_RE} ]]; then
        echo "FAIL ${f#"${root}/"}:${n}: \`uses: ${value}\` is not pinned to a full commit SHA"
        rc=1
      elif [[ -z "${comment}" ]]; then
        echo "FAIL ${f#"${root}/"}:${n}: \`uses: ${value}\` has no comment naming the release or branch of that commit"
        rc=1
      fi
    done < "${f}"
  done
  if (( seen == 0 )); then
    echo "check_actions_pinned: no \`uses:\` under ${root}/.github" >&2
    return 2
  fi
  (( rc == 0 )) && echo "check_actions_pinned: OK — ${seen} \`uses:\` reference(s), each a local path or a commit SHA"
  return "${rc}"
}

self_test() {
  local tmp ran=0 failed=0 rc
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp}"' RETURN
  mkdir -p "${tmp}/.github/workflows"
  local wf="${tmp}/.github/workflows/x.yml"
  local sha='3d3c42e5aac5ba805825da76410c181273ba90b1'
  local ok="      - uses: actions/checkout@${sha} # v7.0.1"

  _case() {  # <name> <want-rc> <lines>...
    local name="$1" want="$2"; shift 2
    printf '%s\n' "$@" > "${wf}"
    rc=0; check "${tmp}" >/dev/null 2>&1 || rc=$?
    ran=$(( ran + 1 ))
    if (( rc == want )); then echo "  ok   ${name}"
    else echo "  FAIL ${name}: want rc ${want}, got ${rc}" >&2; failed=$(( failed + 1 )); fi
  }

  _case 'a SHA with its release passes' 0 "${ok}"
  _case 'a `uses:` under a step name passes' 0 '      - name: Checkout' "        uses: actions/checkout@${sha} # v7.0.1"
  _case 'an action in a subdirectory passes' 0 "      - uses: actions/cache/save@${sha} # v6.1.0"
  _case 'a quoted SHA passes' 0 "      - uses: \"actions/checkout@${sha}\" # v7.0.1"
  _case 'a local reusable workflow passes' 0 "${ok}" '    uses: ./.github/workflows/rust-check.yml'
  _case 'a major tag fails' 1 "${ok}" '      - uses: actions/checkout@v7'
  _case 'an exact tag fails' 1 '      - uses: actions/checkout@v7.0.1'
  _case 'a branch fails' 1 '      - uses: dtolnay/rust-toolchain@stable'
  _case 'a short SHA fails' 1 "      - uses: actions/checkout@${sha:0:12} # v7.0.1"
  _case 'an upper-case SHA fails' 1 "      - uses: actions/checkout@${sha^^} # v7.0.1"
  _case 'a SHA with no comment fails' 1 "      - uses: actions/checkout@${sha}"
  _case 'a SHA with an empty comment fails' 1 "      - uses: actions/checkout@${sha} #"
  _case 'no revision at all fails' 1 '      - uses: actions/checkout'
  _case 'another repository'"'"'s workflow by tag fails' 1 '    uses: octo/workflows/.github/workflows/build.yml@main'
  _case 'a docker reference fails' 1 '      - uses: docker://alpine:3.20'
  _case 'a tag named only in a comment passes' 0 "${ok}" '      # was: uses: actions/checkout@v7'
  _case 'text after the SHA fails' 1 "      - uses: actions/checkout@${sha}x # v7.0.1"
  _case 'a path out of this repository fails' 1 "${ok}" '      - uses: ../other/action'
  _case 'a space before the colon is not a way out' 1 "${ok}" '      - uses : actions/checkout@v7'
  _case 'a quoted key is not a way out' 1 "${ok}" '      - "uses": actions/checkout@v7'
  _case 'a flow mapping is not a way out' 1 "${ok}" '      - {uses: actions/checkout@v7}'
  printf '%s\n' '      - uses: actions/checkout@v7' > "${tmp}/.github/workflows/y.yaml"
  _case 'a tag in a .yaml workflow fails' 1 "${ok}"
  rm "${tmp}/.github/workflows/y.yaml"
  mkdir -p "${tmp}/.github/actions/a"
  printf '%s\n' '    - uses: actions/checkout@v7' > "${tmp}/.github/actions/a/action.yml"
  _case 'a tag inside a local composite action fails' 1 "${ok}"
  rm -r "${tmp}/.github/actions"
  _case 'a tree with no `uses:` is vacuous' 2 'jobs: {}'

  if (( failed > 0 || ran != 24 )); then
    echo "check_actions_pinned --self-test: FAILED (${failed} failed, ${ran} of 24 cases ran)" >&2
    return 2
  fi
  echo "check_actions_pinned --self-test: all ${ran} cases passed"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) check "${1:-${REPO_ROOT}}" ;;
esac
