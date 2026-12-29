#!/usr/bin/env bash
# CI guard: while an iOS lane runs both in its old workflow and as a lane of a
# batch in tooling/e2e/lanes.json's `ios_batches` (the parity of phase 5,
# docs/CI_RESTRUCTURE_PLAN.md C.6), the old workflow file does not change. The
# Android rows (`.lanes`) have none left: tooling/e2e/lanes.pins.txt holds what
# each does (§8.11).
#
# The old file is deleted once parity is shown. A capture, sink, oracle or
# step added to it in the meantime and not to the row would be lost with it,
# silently; so each such file is pinned here by its sha256, and changing it
# takes changing the pin in the same diff, beside the row that must mirror it.
#
#   F1  every pinned file exists and hashes to its pin; a line whose pin is
#       `retired` names a file that no longer exists
#   F2  every pinned lane id is a lane of a batch in the manifest
#   F3  every lane of a batch is pinned: a lane moved without freezing
#       its old file is the drift this guard exists for. A lane that never had
#       an old workflow is the line `<id> - new`, refused while any workflow
#       names the row's runner or its scenario, as every lane still in a
#       workflow of its own does
#
# The diff that deletes an old file writes `retired` in place of its hash, so
# its row stays accounted for; once the last lane has moved and every line is
# `retired`, this guard is retired (guards.manifest `retired`). Until then F3
# still holds the next row to a pin.
#
# Modes:
#   check_migrating_lanes_frozen.sh               the repository
#   check_migrating_lanes_frozen.sh --self-test   hermetic fixtures
#
# Exit: 0 pass, 1 a violation, 2 usage or a missing tool.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

# <lane id> <old workflow, from the repository root> <sha256 | retired>, or
# <lane id> - new
readonly FROZEN="
ios-auth-tier .github/workflows/e2e-ios-auth-tier.yml d9bbfc8890216cabb29b931091b3b5cfdb6ecdc0b0ee73fcc47882247e1c2bd6
ios-bg-mirror .github/workflows/e2e-ios.yml b787a70d047cb3927f2ae25dcee8d2bc7d6dfac0572dc91ddc6bb1d46a2d5163
ios-bg-publish-always-live-sync .github/workflows/e2e-ios-background-publish.yml 1961f40cd332d56e86b192d9e571c1cefe2468ba8e5a276a5aee1a6be62a223a
ios-bg-publish-when-in-use-live-sync .github/workflows/e2e-ios-background-publish.yml 1961f40cd332d56e86b192d9e571c1cefe2468ba8e5a276a5aee1a6be62a223a
ios-bg-publish-when-in-use-poll .github/workflows/e2e-ios-background-publish.yml 1961f40cd332d56e86b192d9e571c1cefe2468ba8e5a276a5aee1a6be62a223a
ios-core-live .github/workflows/e2e-ios.yml b787a70d047cb3927f2ae25dcee8d2bc7d6dfac0572dc91ddc6bb1d46a2d5163
ios-core-poll .github/workflows/e2e-ios.yml b787a70d047cb3927f2ae25dcee8d2bc7d6dfac0572dc91ddc6bb1d46a2d5163
ios-profile-sharing .github/workflows/e2e-profile.yml 00263bd08dfada2719ded807760537d37339923e13c45e1d923446278194ef53
ios-real-gps .github/workflows/e2e-ios-real-gps.yml bf656095caf0c3accbf6f1d7426e18fa1e1edee2f5b28b002c3e037573e728e0
"

# check <root> <frozen table>
check() {
  local root="$1" table="$2" fail=0 ids id path pin got names name used
  if ! ids="$(jq -r 'if (.ios_batches | type) == "array" then .ios_batches[].lanes[].id else error("no batches") end' "${root}/tooling/e2e/lanes.json" 2>/dev/null)"; then
    echo "FAIL the lane manifest is missing or unreadable: ${root}/tooling/e2e/lanes.json" >&2
    return 1
  fi
  while read -r id path pin; do
    [[ -n "${id}" ]] || continue
    if [[ "${pin}" == new ]]; then
      names="$(jq -r --arg id "${id}" '.ios_batches[].lanes[] | select(.id == $id) | (.runner, .scenario) | values | split("/") | last' "${root}/tooling/e2e/lanes.json")"
      used="$([[ -n "${names}" ]] || echo "(the row names no runner and no scenario)")"
      while read -r name; do
        [[ -z "${name}" ]] || used+="$(grep -lE "^[[:space:]]*[^#[:space:]].*${name//./[.]}" "${root}"/.github/workflows/*.yml || true)"
      done <<<"${names}"
      if [[ -n "${used}" ]]; then
        echo "FAIL F3 lane ${id} is marked new, but its runner or scenario is already in ${used//"${root}/"/ }: pin that workflow instead" >&2
        fail=1
      fi
    elif [[ "${pin}" == retired ]]; then
      if [[ -e "${root}/${path}" ]]; then
        echo "FAIL F1 ${path} (lane ${id}) is marked retired but still exists" >&2
        fail=1
      fi
    elif [[ ! -f "${root}/${path}" ]]; then
      echo "FAIL F1 ${path} (lane ${id}) is pinned but missing: write 'retired' for its hash in the diff that deletes it" >&2
      fail=1
    else
      got="$(sha256sum "${root}/${path}" | cut -d' ' -f1)"
      if [[ "${got}" != "${pin}" ]]; then
        echo "FAIL F1 ${path} changed while lane ${id} migrates: mirror the change in its lanes.json row and ios-batch.sh, then pin ${got}" >&2
        fail=1
      fi
    fi
    if ! grep -qxF -- "${id}" <<<"${ids}"; then
      echo "FAIL F2 lane ${id} is pinned but is no lane of a batch in lanes.json" >&2
      fail=1
    fi
  done <<<"${table}"
  while read -r id; do
    if ! awk -v id="${id}" '$1 == id { found = 1 } END { exit !found }' <<<"${table}"; then
      echo "FAIL F3 lane ${id} is a lane of a batch in lanes.json with no frozen old workflow here" >&2
      fail=1
    fi
  done <<<"${ids}"
  return "${fail}"
}

self_test() {
  local tmp failures=0 cases=0 pin table
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp:?}"' RETURN

  # fixture <name> <row ids...>: a root with an old workflow and a manifest.
  fixture() {
    local d="${tmp}/$1"
    shift
    mkdir -p "${d}/.github/workflows" "${d}/tooling/e2e"
    printf 'name: old lane\n' > "${d}/.github/workflows/e2e-old.yml"
    jq -n '{schema: 1, ios_batches: [{id: "b", lanes: [$ARGS.positional[] | {id: ., scenario: "integration_test/\(.)_test.dart", runner: "run-\(.).sh"}]}]}' --args "$@" > "${d}/tooling/e2e/lanes.json"
  }
  _case() { # <name> <want rc> <want text or -> <root> <table>
    local name="$1" want="$2" text="$3" out got=0
    cases=$((cases + 1))
    out="$(check "$4" "$5" 2>&1)" || got=$?
    if [[ "${got}" != "${want}" ]] || { [[ "${text}" != "-" ]] && [[ "${out}" != *"${text}"* ]]; }; then
      echo "self-test FAILED [${name}]: expected exit ${want} saying '${text}', got ${got}: ${out}" >&2
      failures=$((failures + 1))
    fi
  }

  pin="$(printf 'name: old lane\n' | sha256sum | cut -d' ' -f1)"
  table="old .github/workflows/e2e-old.yml ${pin}"

  fixture pass old
  _case "a pinned, unchanged file and its row pass" 0 - "${tmp}/pass" "${table}"

  fixture edited old
  printf '      - run: upload more\n' >> "${tmp}/edited/.github/workflows/e2e-old.yml"
  _case "an edited old workflow fails" 1 "F1" "${tmp}/edited" "${table}"

  fixture deleted old
  rm "${tmp}/deleted/.github/workflows/e2e-old.yml"
  _case "a pinned file deleted without its line fails" 1 "F1" "${tmp}/deleted" "${table}"

  fixture norow
  _case "a pinned lane with no row fails" 1 "F2" "${tmp}/norow" "${table}"

  fixture unpinned old new
  _case "a row with no frozen old workflow fails" 1 "F3" "${tmp}/unpinned" "${table}"

  fixture unpinnedios old
  jq '.ios_batches += [{id: "c", lanes: [{id: "ios-new"}]}]' "${tmp}/pass/tooling/e2e/lanes.json" > "${tmp}/unpinnedios/tooling/e2e/lanes.json"
  _case "a lane of a second batch with no frozen old workflow fails" 1 "F3 lane ios-new" "${tmp}/unpinnedios" "${table}"

  fixture new old new
  printf '      # run-new.sh is described here only\n' > "${tmp}/new/.github/workflows/e2e-other.yml"
  _case "a lane that never had an old workflow passes" 0 - "${tmp}/new" "${table}"$'\nnew - new'

  local text
  for text in 'run: bash tooling/e2e/ci/run-new.sh a.apk' 'run: build.sh integration_test/new_test.dart'; do
    printf '        %s\n' "${text}" > "${tmp}/new/.github/workflows/e2e-other.yml"
    _case "a lane marked new that a workflow still runs fails (${text})" 1 "marked new" "${tmp}/new" "${table}"$'\nnew - new'
  done

  fixture retired old
  rm "${tmp}/retired/.github/workflows/e2e-old.yml"
  _case "a deleted old workflow marked retired passes, its row still accounted for" 0 - "${tmp}/retired" "old .github/workflows/e2e-old.yml retired"

  fixture notgone old
  _case "an old workflow marked retired that still exists fails" 1 "F1" "${tmp}/notgone" "old .github/workflows/e2e-old.yml retired"

  fixture nomanifest old
  rm "${tmp}/nomanifest/tooling/e2e/lanes.json"
  _case "no readable manifest fails" 1 "unreadable" "${tmp}/nomanifest" "${table}"

  if ((failures > 0 || cases != 12)); then
    echo "check_migrating_lanes_frozen.sh: self-test FAILED (${failures} failed, ${cases} of 12 cases ran)" >&2
    return 1
  fi
  echo "check_migrating_lanes_frozen.sh: self-test passed (${cases}/${cases}: an unchanged pinned file, a deleted one marked retired and a lane marked new that no workflow names pass; an edited one, one deleted unmarked or marked but present, a pinned lane with no row, a lane of either batch with no pin, a lane marked new that a workflow still runs and an unreadable manifest each fail)."
}

command -v jq >/dev/null || { echo "check_migrating_lanes_frozen.sh: jq is required" >&2; exit 2; }
case "${1:-}" in
  --self-test) self_test ;;
  "")
    check "${REPO_ROOT}" "${FROZEN}" || exit 1
    echo "check_migrating_lanes_frozen.sh: OK — every migrating lane's old workflow is unchanged and every lane of an iOS batch has one pinned or never had one."
    ;;
  *) echo "usage: $0 [--self-test]" >&2; exit 2 ;;
esac
