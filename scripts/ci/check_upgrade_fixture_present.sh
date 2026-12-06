#!/usr/bin/env bash
# A release is tagged only once the release it upgrades from has its upgrade
# fixture in the tree (docs/LAUNCH_GATE.md, "Upgrade from the previous
# release's state").
#
# haven-core/tests/upgrade_from_release_e2e.rs opens every fixture present, and
# no device gate can see an encrypted store an update fails to open; the
# mixed-version exchange (scripts/ci/mixed_version_exchange.sh) runs the
# newest fixture's release peer, built from the recipe in its release_peer.env,
# against the new build. A fixture
# is added by hand once its release ships; forgotten, the next release's proof
# silently becomes "upgrade from some older release". release-build.yml runs
# this on the tag, before anything is built, with the tags
# `tooling/e2e/ci/launch-gate-previous-apk.sh predecessors` picks (the
# release each launch gate upgrades the candidate from). This script reads
# only the tree.
#
# Usage:
#   bash scripts/ci/check_upgrade_fixture_present.sh <tag>...
#   bash scripts/ci/check_upgrade_fixture_present.sh --self-test
#
# Exit codes: 0 every fixture is present; 1 one is missing or incomplete;
# 2 no tag, or one that is not vMAJOR.MINOR.PATCH.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly FIXTURES_REL='haven-core/tests/fixtures/upgrade'
# What the test reads: the world and transcript, and each side's two stores
# under the names the current code opens (`session_db_path`,
# `CIRCLES_DB_FILENAME`); and the release peer's recipe, whose patches the
# exchange's own parser checks.
readonly FIXTURE_FILES=(README.md world.json transcript.json release_peer.env
  member/session-v2.sqlite member/circles-v2.db peer/session-v2.sqlite peer/circles-v2.db)
readonly EXCHANGE="${REPO_ROOT}/scripts/ci/mixed_version_exchange.sh"
# Pinned, because a case that stops running is a deleted check.
readonly SELF_TEST_CASES=8

check() { # <repo root> <tag>...
  local root="$1" tag f missing errs=0
  shift
  (( $# )) || { echo "ERROR: no release tag given" >&2; return 2; }
  for tag in "$@"; do
    [[ "${tag}" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] \
      || { echo "ERROR: '${tag}' is not a vMAJOR.MINOR.PATCH release tag" >&2; return 2; }
  done
  for tag in "$@"; do
    missing=""
    for f in "${FIXTURE_FILES[@]}"; do
      [[ -s "${root}/${FIXTURES_REL}/${tag}/${f}" ]] || missing+=" ${f}"
    done
    [[ -n "${missing}" ]] || bash "${EXCHANGE}" recipe "${root}/${FIXTURES_REL}/${tag}" >/dev/null \
      || missing+=" a release_peer.env naming its commit, toolchain and patches"
    if [[ -n "${missing}" ]]; then
      echo "::error::release ${tag} has no upgrade fixture: follow docs/LAUNCH_GATE.md 'Upgrade from the previous release's state', commit ${FIXTURES_REL}/${tag}/, then tag (missing:${missing})" >&2
      errs=$((errs + 1))
    fi
  done
  (( errs == 0 )) || return 1
  echo "upgrade fixture present for: $*"
}

self_test() {
  local tmp ran=0 rc f
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
  for f in "${FIXTURE_FILES[@]}"; do
    mkdir -p "$(dirname "${tmp}/${FIXTURES_REL}/v1.2.3/${f}")"
    printf 'x' > "${tmp}/${FIXTURES_REL}/v1.2.3/${f}"
  done
  printf 'RELEASE_COMMIT=%s\nRELEASE_TOOLCHAIN=1.97.1\nRELEASE_PATCHES="a.patch"\n' \
    7975dc383be5bf853c55fd764bbae711ede01e72 >"${tmp}/${FIXTURES_REL}/v1.2.3/release_peer.env"
  printf 'x' >"${tmp}/${FIXTURES_REL}/v1.2.3/a.patch"
  cp -r "${tmp}/${FIXTURES_REL}/v1.2.3" "${tmp}/${FIXTURES_REL}/v1.2.2"
  rm "${tmp}/${FIXTURES_REL}/v1.2.2/peer/session-v2.sqlite"
  cp -r "${tmp}/${FIXTURES_REL}/v1.2.3" "${tmp}/${FIXTURES_REL}/v1.2.1"
  rm "${tmp}/${FIXTURES_REL}/v1.2.1/release_peer.env"
  cp -r "${tmp}/${FIXTURES_REL}/v1.2.3" "${tmp}/${FIXTURES_REL}/v1.2.0"
  rm "${tmp}/${FIXTURES_REL}/v1.2.0/a.patch"
  expect() { # <label> <want rc> <tag>...
    local label="$1" want="$2"
    shift 2
    rc=0; check "${tmp}" "$@" >/dev/null 2>&1 || rc=$?
    [[ "${rc}" == "${want}" ]] || { echo "self-test FAIL: ${label}: rc ${rc}, want ${want}" >&2; return 1; }
    ran=$((ran + 1))
  }
  expect "a complete fixture" 0 v1.2.3
  expect "no fixture directory" 1 v1.2.4
  expect "a fixture missing a store" 1 v1.2.2
  expect "a fixture without its release peer's recipe" 1 v1.2.1
  expect "a recipe naming a patch the fixture does not hold" 1 v1.2.0
  expect "one of two tags without a fixture" 1 v1.2.3 v1.2.4
  expect "a tag that is not a release tag" 2 v1.2
  expect "no tag" 2
  (( ran == SELF_TEST_CASES )) || { echo "self-test FAIL: ran ${ran} cases, pinned ${SELF_TEST_CASES}" >&2; return 1; }
  echo "self-test: ${ran} cases passed"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) check "${REPO_ROOT}" "$@" ;;
esac
