#!/usr/bin/env bash
# The mixed-version exchange: a member still on a previous release follows what
# this build sends, and the other way round (docs/LAUNCH_GATE.md, "Upgrade from
# the previous release's state").
#
# It runs against ONE release: the newest upgrade fixture
# (haven-core/tests/fixtures/upgrade/<tag>/) by version, the previous release.
# Older fixtures stay for upgrade_from_release_e2e and are never built as
# peers, so a peer two or more releases behind is not exercised, and a CI run
# never builds more than one peer.
#
# The fixture names, in release_peer.env, the release's commit, the patches
# that add the peer's test-side files to it, in order, and the toolchain that
# tag pinned in its scripts/ci/coverage_toolchain.env. That commit must be the
# one refs/tags/<tag> peels to on `origin` (`tied`), checked by `peers` and
# `run` alike, so a cached peer cannot pass it by. `peers` builds haven-core's
# `examples/release_peer.rs` from exactly that — the tag's tree, its own
# Cargo.lock under --locked, that toolchain, a cargo target directory of its own
# (a shared one links whichever haven-core was built there last) — or keeps a
# peer already built from the same recipe (`stamp`), so CI caches the peer
# (`key`) and a miss rebuilds it, never skips. `run` runs
# `examples/mixed_version_exchange.rs`, built from this tree, against that
# fixture with its peer, then against a world this build makes with this
# build's peer; no fixture, or a fixture without its peer, is a failure.
#
# Usage:
#   bash scripts/ci/mixed_version_exchange.sh peers <dir>   # build or keep the peer in <dir>/<tag>/
#   bash scripts/ci/mixed_version_exchange.sh run <dir>     # the exchange; rc is the verdict
#   bash scripts/ci/mixed_version_exchange.sh key           # the peer's cache key
#   bash scripts/ci/mixed_version_exchange.sh recipe <fixture dir>  # check a release_peer.env
#   bash scripts/ci/mixed_version_exchange.sh --self-test
#
# What it prints is cargo's status lines, step names and verdicts: every key,
# id and fix stays in files and pipes (Security Rule 15).
#
# Exit codes: 0 passed; 1 an exchange failed, a peer did not build, or origin
# could not be read; 2 usage, no fixture, a fixture misnamed, or a recipe
# missing, malformed or not its tag's commit.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly FIXTURES_REL='haven-core/tests/fixtures/upgrade'
readonly RECIPE_FILE='release_peer.env'
# Part of every stamp: a change to how a peer is built makes every kept peer
# stale.
readonly BUILD_LINE='cargo +<toolchain> build --locked --example release_peer (dev profile, debug=0)'
# Pinned, because a case that stops running is a deleted check.
readonly SELF_TEST_CASES=23

# Prints "<commit>\t<toolchain>\t<patches>" for a fixture, or fails rc 2.
recipe() { # <fixture dir>
  local f="$1/${RECIPE_FILE}" commit toolchain patches p
  [[ -s "${f}" ]] || { echo "ERROR: ${1##*/} has no ${RECIPE_FILE}: its release peer cannot be built (docs/LAUNCH_GATE.md)" >&2; return 2; }
  commit="$(sed -n 's/^RELEASE_COMMIT=\([0-9a-f]\{40\}\)$/\1/p' "${f}")"
  toolchain="$(sed -n 's/^RELEASE_TOOLCHAIN=\([0-9][0-9.]*\)$/\1/p' "${f}")"
  patches="$(sed -n 's/^RELEASE_PATCHES="\([^"]*\)"$/\1/p' "${f}")"
  [[ "$(grep -c '^RELEASE_PATCHES="' "${f}")" == 1 && -n "${commit}" && -n "${toolchain}" ]] \
    || { echo "ERROR: ${1##*/}/${RECIPE_FILE} must set RELEASE_COMMIT (40 hex), RELEASE_TOOLCHAIN and RELEASE_PATCHES=\"...\" once each" >&2; return 2; }
  for p in ${patches}; do
    [[ "${p}" =~ ^[A-Za-z0-9_.-]+\.patch$ && -s "$1/${p}" ]] \
      || { echo "ERROR: ${1##*/}/${RECIPE_FILE} names a patch that is not in the fixture: ${p}" >&2; return 2; }
  done
  printf '%s\t%s\t%s\n' "${commit}" "${toolchain}" "${patches}"
}

# What a peer was built from: the recipe, each patch, and the build line.
stamp() { # <fixture dir>
  local r commit toolchain patches p
  r="$(recipe "$1")" || return 2
  IFS=$'\t' read -r commit toolchain patches <<<"${r}"
  {
    cat "$1/${RECIPE_FILE}"
    for p in ${patches}; do cat "$1/${p}"; done
    echo "${BUILD_LINE}"
  } | sha256sum | cut -d' ' -f1
}

# The newest fixture by version, compared field by field as numbers
# (v0.1.9 < v0.1.19 < v0.2.0), never by name, glob order or mtime.
newest() { # <repo root>
  local d name list=()
  for d in "$1/${FIXTURES_REL}"/*/; do
    [[ -f "${d}world.json" ]] || continue
    name="$(basename "${d}")"
    [[ "${name}" =~ ^v([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] \
      || { echo "ERROR: upgrade fixture ${name} is not named vMAJOR.MINOR.PATCH" >&2; return 2; }
    list+=("${BASH_REMATCH[1]} ${BASH_REMATCH[2]} ${BASH_REMATCH[3]} ${d%/}")
  done
  (( ${#list[@]} > 0 )) \
    || { echo "ERROR: no upgrade fixture under ${FIXTURES_REL}: nothing to run the exchange against" >&2; return 2; }
  printf '%s\n' "${list[@]}" | LC_ALL=C sort -k1,1n -k2,2n -k3,3n | tail -n1 | cut -d' ' -f4-
}

# Whether the fixture's RELEASE_COMMIT is the commit refs/tags/<its name>
# peels to, read with `git ls-remote --tags origin`: a shallow CI checkout may
# hold no tags. An annotated tag is read by its peeled `^{}` line, a
# lightweight one by its own. No network, or no such tag, fails.
tied() { # <fixture dir> <repo>
  local tag="${1##*/}" r commit toolchain patches refs got
  r="$(recipe "$1")" || return 2
  IFS=$'\t' read -r commit toolchain patches <<<"${r}"
  refs="$(git -C "$2" ls-remote --tags origin "refs/tags/${tag}" "refs/tags/${tag}^{}" 2>/dev/null)" \
    || { echo "ERROR: origin could not be read, so ${tag}/${RECIPE_FILE} cannot be tied to its tag" >&2; return 1; }
  got="$(awk -v r="refs/tags/${tag}^{}" '$2 == r { print $1 }' <<<"${refs}")"
  [[ -n "${got}" ]] || got="$(awk -v r="refs/tags/${tag}" '$2 == r { print $1 }' <<<"${refs}")"
  [[ -n "${got}" ]] || { echo "ERROR: origin has no tag ${tag}, which its fixture names" >&2; return 2; }
  [[ "${got}" == "${commit}" ]] \
    || { echo "ERROR: ${tag}/${RECIPE_FILE} names a commit that is not the one tag ${tag} names: never build a release peer from anything but its tag" >&2; return 2; }
}

# Leaves <commit> in <repo>, fetched from origin when a shallow CI checkout
# lacks it. Silent: git would name the commit and origin's URL, and what this
# script prints goes into a transcript scanned for identifiers (Rule 15).
fetched() { # <repo> <commit>
  git -C "$1" cat-file -e "$2^{commit}" 2>/dev/null \
    || git -C "$1" fetch --quiet --no-tags --depth=1 origin "$2" 2>/dev/null \
    || { echo "ERROR: origin did not serve the release's commit, so its peer cannot be built" >&2; return 1; }
}

# The peer's cache key: the newest fixture, its stamp and this script.
cache_key() { # <repo root>
  local fixture s
  fixture="$(newest "$1")" || return $?
  s="$(stamp "${fixture}")" || return 2
  printf '%s-%s\n' "${fixture##*/}" "$(cat - "${BASH_SOURCE[0]}" <<<"${s}" | sha256sum | cut -d' ' -f1)"
}

build_peer() { # <fixture dir> <out dir>
  local fixture="$1" out="$2" r commit toolchain patches p src target pinned
  r="$(recipe "${fixture}")" || return 2
  IFS=$'\t' read -r commit toolchain patches <<<"${r}"
  src="$(mktemp -d)"
  target="${RELEASE_PEER_TARGET_DIR:-$(mktemp -d)}"
  fetched "${REPO_ROOT}" "${commit}" || return 1
  git -C "${REPO_ROOT}" archive --format=tar "${commit}" | tar -x -C "${src}"
  pinned="$(sed -n 's/^HAVEN_COVERAGE_RUST_TOOLCHAIN=//p' "${src}/scripts/ci/coverage_toolchain.env")"
  [[ "${pinned}" == "${toolchain}" ]] \
    || { echo "ERROR: ${fixture##*/}/${RECIPE_FILE} names toolchain ${toolchain}, the tag pinned ${pinned:-none}" >&2; return 2; }
  for p in ${patches}; do
    patch -p1 --forward --batch -d "${src}" <"${fixture}/${p}" >/dev/null \
      || { echo "ERROR: ${fixture##*/}/${p} does not apply to its tag's commit" >&2; return 1; }
  done
  grep -q "^${toolchain}-" <<<"$(rustup toolchain list)" \
    || rustup toolchain install "${toolchain}" --profile minimal --no-self-update
  (cd "${src}/haven-core" \
    && CARGO_TARGET_DIR="${target}" CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 \
      cargo "+${toolchain}" build --locked --example release_peer)
  mkdir -p "${out}"
  cp "${target}/debug/examples/release_peer" "${out}/release_peer"
  stamp "${fixture}" >"${out}/stamp"
  rm -rf "${src}"
  [[ -n "${RELEASE_PEER_TARGET_DIR:-}" ]] || rm -rf "${target}"
}

# Whether <dir>/<tag>/ holds a peer built from the fixture's current recipe.
have_peer() { # <fixture dir> <peers dir>
  local out="$2/${1##*/}" want
  want="$(stamp "$1")" || return 2
  [[ -x "${out}/release_peer" && -f "${out}/stamp" && "$(cat "${out}/stamp")" == "${want}" ]]
}

peers() { # <peers dir>
  local fixture rc
  fixture="$(newest "${REPO_ROOT}")" || return $?
  tied "${fixture}" "${REPO_ROOT}" || return $?
  rc=0; have_peer "${fixture}" "$1" || rc=$?
  (( rc != 2 )) || return 2
  if (( rc == 0 )); then
    echo "release peer ${fixture##*/}: kept (built from the same recipe)"
  else
    echo "release peer ${fixture##*/}: building from its tag"
    build_peer "${fixture}" "$1/${fixture##*/}"
  fi
}

run() { # <repo root> <peers dir>
  local root="$1" fixture target bin rc errs=0
  shift
  fixture="$(newest "${root}")" || return $?
  rc=0; have_peer "${fixture}" "$1" || rc=$?
  (( rc == 0 )) || { echo "ERROR: no release peer for ${fixture##*/} built from its recipe in $1: run 'peers' first" >&2; return 2; }
  tied "${fixture}" "${root}" || return $?
  # The test profile, so the dependencies `cargo test` already built are reused.
  (cd "${root}/haven-core" && cargo build --profile test --example release_peer --example mixed_version_exchange)
  target="$(cd "${root}/haven-core" && cargo metadata --format-version 1 --no-deps \
    | python3 -I -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')"
  bin="${target}/debug/examples"
  "${bin}/mixed_version_exchange" "${fixture}" "$1/${fixture##*/}/release_peer" || errs=$((errs + 1))
  "${bin}/mixed_version_exchange" --this-build "${bin}/release_peer" || errs=$((errs + 1))
  (( errs == 0 )) || { echo "::error::the mixed-version exchange failed (${errs} of its runs): read the MIXED-VERSION EXCHANGE FAILED lines above" >&2; return 1; }
}

self_test() {
  local tmp ran=0 rc fx key
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
  fx="${tmp}/${FIXTURES_REL}/v1.2.3"
  mkdir -p "${fx}" "${tmp}/peers/v1.2.3"
  echo '{}' >"${fx}/world.json"
  echo 'patch body' >"${fx}/a.patch"
  good() {
    printf 'RELEASE_COMMIT=%s\nRELEASE_TOOLCHAIN=1.97.1\nRELEASE_PATCHES="a.patch"\n' \
      7975dc383be5bf853c55fd764bbae711ede01e72 >"${fx}/${RECIPE_FILE}"
  }
  expect() { # <label> <want rc> <command...>
    local label="$1" want="$2"
    shift 2
    rc=0; "$@" >/dev/null 2>&1 || rc=$?
    [[ "${rc}" == "${want}" ]] || { echo "self-test FAIL: ${label}: rc ${rc}, want ${want}" >&2; return 1; }
    ran=$((ran + 1))
  }
  expect_newest() { # <label> <want tag> <root>
    local got
    got="$(newest "$3" 2>/dev/null)" || true
    [[ "${got##*/}" == "$2" ]] || { echo "self-test FAIL: $1: picked ${got##*/}, want $2" >&2; return 1; }
    ran=$((ran + 1))
  }
  good
  expect "a complete recipe" 0 recipe "${fx}"
  sed -i 's/^RELEASE_COMMIT=.*/RELEASE_COMMIT=7975dc38/' "${fx}/${RECIPE_FILE}"
  expect "an abbreviated commit" 2 recipe "${fx}"
  good; sed -i '/^RELEASE_TOOLCHAIN=/d' "${fx}/${RECIPE_FILE}"
  expect "no toolchain" 2 recipe "${fx}"
  good; sed -i 's/a\.patch/b.patch/' "${fx}/${RECIPE_FILE}"
  expect "a patch the fixture does not hold" 2 recipe "${fx}"
  rm "${fx}/${RECIPE_FILE}"
  expect "no recipe" 2 recipe "${fx}"
  good
  printf '#!/bin/sh\n' >"${tmp}/peers/v1.2.3/release_peer"
  chmod +x "${tmp}/peers/v1.2.3/release_peer"
  stamp "${fx}" >"${tmp}/peers/v1.2.3/stamp"
  expect "a peer built from the recipe is kept" 0 have_peer "${fx}" "${tmp}/peers"
  key="$(cache_key "${tmp}")"
  echo 'patch body, changed' >"${fx}/a.patch"
  expect "a peer built from another patch is stale" 1 have_peer "${fx}" "${tmp}/peers"
  [[ "${key}" == v1.2.3-* && "$(cache_key "${tmp}")" != "${key}" ]] \
    || { echo "self-test FAIL: the cache key does not name the fixture or follow its patch" >&2; return 1; }
  ran=$((ran + 1))
  expect "a fixture without its peer fails the run" 2 run "${tmp}" "${tmp}/peers"

  # Which release: by version, field by field, whatever the directory order.
  local ord="${tmp}/ord" v
  for v in v0.1.19 v0.1.9; do mkdir -p "${ord}/${FIXTURES_REL}/${v}"; echo '{}' >"${ord}/${FIXTURES_REL}/${v}/world.json"; done
  mkdir -p "${ord}/${FIXTURES_REL}/v0.3.0"
  expect_newest "v0.1.19 is newer than v0.1.9" v0.1.19 "${ord}"
  for v in v0.2.0 v0.1.20; do mkdir -p "${ord}/${FIXTURES_REL}/${v}"; echo '{}' >"${ord}/${FIXTURES_REL}/${v}/world.json"; done
  expect_newest "v0.2.0 is newer than v0.1.20" v0.2.0 "${ord}"
  mkdir -p "${ord}/${FIXTURES_REL}/v0.10.0"; echo '{}' >"${ord}/${FIXTURES_REL}/v0.10.0/world.json"
  expect_newest "v0.10.0 is newer than v0.2.0" v0.10.0 "${ord}"
  mkdir -p "${ord}/${FIXTURES_REL}/v0.11.0-rc1"; echo '{}' >"${ord}/${FIXTURES_REL}/v0.11.0-rc1/world.json"
  expect "a fixture not named vMAJOR.MINOR.PATCH" 2 newest "${ord}"
  mkdir -p "${tmp}/none/${FIXTURES_REL}"
  expect "no fixture fails the run, never only this build's" 2 run "${tmp}/none" "${tmp}/peers"
  expect "no fixture has no cache key" 2 cache_key "${tmp}/none"

  # The commit is its tag's, read from origin (a local repository: no network).
  local g=(git -c init.defaultBranch=main -c user.name=self-test -c user.email=self-test@invalid -c commit.gpgsign=false -c tag.gpgsign=false)
  local tagged other
  "${g[@]}" init -q "${tmp}/origin"
  "${g[@]}" -C "${tmp}/origin" commit -q --allow-empty -m one
  tagged="$(git -C "${tmp}/origin" rev-parse HEAD)"
  "${g[@]}" -C "${tmp}/origin" commit -q --allow-empty -m two
  other="$(git -C "${tmp}/origin" rev-parse HEAD)"
  "${g[@]}" -C "${tmp}/origin" tag -a -m annotated v1.2.3 "${tagged}"
  "${g[@]}" -C "${tmp}/origin" tag v1.2.4 "${tagged}"
  "${g[@]}" init -q "${tmp}/clone"
  git -C "${tmp}/clone" remote add origin "${tmp}/origin"
  "${g[@]}" init -q "${tmp}/offline"
  git -C "${tmp}/offline" remote add origin "${tmp}/nowhere"
  for v in v1.2.3 v1.2.4 v1.2.5; do
    mkdir -p "${tmp}/tags/${v}"; echo 'patch body' >"${tmp}/tags/${v}/a.patch"
    printf 'RELEASE_COMMIT=%s\nRELEASE_TOOLCHAIN=1.97.1\nRELEASE_PATCHES="a.patch"\n' "${tagged}" >"${tmp}/tags/${v}/${RECIPE_FILE}"
  done
  expect "an annotated tag's commit" 0 tied "${tmp}/tags/v1.2.3" "${tmp}/clone"
  expect "a lightweight tag's commit" 0 tied "${tmp}/tags/v1.2.4" "${tmp}/clone"
  expect "a tag origin does not have" 2 tied "${tmp}/tags/v1.2.5" "${tmp}/clone"
  expect "origin cannot be read" 1 tied "${tmp}/tags/v1.2.3" "${tmp}/offline"
  sed -i "s/^RELEASE_COMMIT=.*/RELEASE_COMMIT=${other}/" "${tmp}/tags/v1.2.3/${RECIPE_FILE}"
  expect "a commit after the tag" 2 tied "${tmp}/tags/v1.2.3" "${tmp}/clone"
  # Fetching the tag's commit prints nothing a scanned transcript could not
  # hold, whether origin serves it or cannot be read.
  local said
  for v in clone offline; do
    said="$(tied "${tmp}/tags/v1.2.4" "${tmp}/${v}" 2>&1; fetched "${tmp}/${v}" "${tagged}" 2>&1)" || true
    ! grep -Eq "[0-9a-f]{32}|://|${tmp}" <<<"${said}" \
      || { echo "self-test FAIL: reading ${v} printed a commit or where origin is" >&2; return 1; }
    ran=$((ran + 1))
  done
  git -C "${tmp}/clone" cat-file -e "${tagged}^{commit}" 2>/dev/null \
    || { echo "self-test FAIL: the tag's commit was not fetched into a checkout that lacked it" >&2; return 1; }
  ran=$((ran + 1))
  (( ran == SELF_TEST_CASES )) || { echo "self-test FAIL: ran ${ran} cases, pinned ${SELF_TEST_CASES}" >&2; return 1; }
  echo "self-test: ${ran} cases passed"
}

case "${1:-}" in
  peers) [[ $# == 2 ]] || { echo "usage: $0 peers <dir>" >&2; exit 2; }; peers "$2" ;;
  run) [[ $# == 2 ]] || { echo "usage: $0 run <dir>" >&2; exit 2; }; run "${REPO_ROOT}" "$2" ;;
  key) [[ $# == 1 ]] || { echo "usage: $0 key" >&2; exit 2; }; cache_key "${REPO_ROOT}" ;;
  recipe) [[ $# == 2 ]] || { echo "usage: $0 recipe <fixture dir>" >&2; exit 2; }; recipe "$2" ;;
  --self-test) self_test ;;
  *) echo "usage: $0 (peers <dir> | run <dir> | key | recipe <fixture dir> | --self-test)" >&2; exit 2 ;;
esac
