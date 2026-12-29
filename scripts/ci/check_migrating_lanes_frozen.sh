#!/usr/bin/env bash
# CI guard: while a lane runs both in its old workflow and as a row of
# tooling/e2e/lanes.json (the parity of phases 4 and 5,
# docs/CI_RESTRUCTURE_PLAN.md C.6), the old workflow file does not change. A
# row is one of `.lanes` (Android) or of a batch in `.ios_batches`.
#
# The old file is deleted once parity is shown. A capture, sink, oracle or
# step added to it in the meantime and not to the row would be lost with it,
# silently; so each such file is pinned here by its sha256, and changing it
# takes changing the pin in the same diff, beside the row that must mirror it.
#
#   F1  every pinned file exists and hashes to its pin; a line whose pin is
#       `retired` names a file that no longer exists
#   F2  every pinned lane id is a row of the manifest
#   F3  every row of the manifest is pinned: a lane moved without freezing
#       its old file is the drift this guard exists for. A lane that never had
#       an old workflow is the line `<id> - new`, refused while any workflow
#       names the row's runner or one of its targets, as every lane still in a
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
background-catchup .github/workflows/e2e-background-catchup.yml 9442d294490460c4abab1c3ac706efe621a49f13ce83ef370f5cfdac4b88c21a
clock-skew .github/workflows/e2e-clock-skew.yml retired
core-live .github/workflows/e2e-android.yml 26e82923994b81f2e9391e91c0547287bfdbf05407dafce598f61452621178b0
core-poll .github/workflows/e2e-android.yml 26e82923994b81f2e9391e91c0547287bfdbf05407dafce598f61452621178b0
fgs-publish .github/workflows/e2e-fgs-publish.yml 16d69aaf1ba3806922dd24dcada4bb3be3262c7cc0d484c4f8ddf172fb934aee
ios-auth-tier .github/workflows/e2e-ios-auth-tier.yml 5eac00e7990ad430791f1e55f34fc165f01d5108741fbd86b2887392c1479a39
ios-bg-mirror .github/workflows/e2e-ios.yml 25072853b892124fba4a2f60794889d89f00f80d97540940f4c01fe154cab287
ios-bg-publish-always-live-sync .github/workflows/e2e-ios-background-publish.yml 1961f40cd332d56e86b192d9e571c1cefe2468ba8e5a276a5aee1a6be62a223a
ios-bg-publish-when-in-use-live-sync .github/workflows/e2e-ios-background-publish.yml 1961f40cd332d56e86b192d9e571c1cefe2468ba8e5a276a5aee1a6be62a223a
ios-bg-publish-when-in-use-poll .github/workflows/e2e-ios-background-publish.yml 1961f40cd332d56e86b192d9e571c1cefe2468ba8e5a276a5aee1a6be62a223a
ios-core-live .github/workflows/e2e-ios.yml 25072853b892124fba4a2f60794889d89f00f80d97540940f4c01fe154cab287
ios-core-poll .github/workflows/e2e-ios.yml 25072853b892124fba4a2f60794889d89f00f80d97540940f4c01fe154cab287
ios-profile-sharing .github/workflows/e2e-profile.yml c6155fa0fdb24da31fd08ef598f8682c40470a041a52f55edb4913f8017a10b6
ios-real-gps .github/workflows/e2e-ios-real-gps.yml 08a2fd55c4c39089504bdd320b05ac5ab95c5e79ed9946b30f6cc5e563de5167
integration .github/workflows/e2e-integration.yml e85aadc1739b537be1e4fdc090108100a88861042175750def370a4787a4a204
kp-rotation .github/workflows/e2e-kp-rotation.yml 1b6d371b4b0a391105ce21eff99da4cb6712a128b5555b6e0d98206b3534852b
location-provider-toggle .github/workflows/e2e-location-provider-toggle.yml d31f72593104d68d9d89d9a8e162787d99bebc8f3ca534f0681736cc2d117046
network-reconnect .github/workflows/e2e-network-reconnect.yml 8e2a8b8b2a94a6accb082a0ccc5faaaf46a602b778b2e961e89bf294d1211f3d
permission-revocation .github/workflows/e2e-permission-revocation.yml 774de6b02667a09dea95e286e978a6ec4c87182976458fd98d0186eaecb849a3
profile-android .github/workflows/e2e-profile.yml c6155fa0fdb24da31fd08ef598f8682c40470a041a52f55edb4913f8017a10b6
profile-android-ui .github/workflows/e2e-profile.yml c6155fa0fdb24da31fd08ef598f8682c40470a041a52f55edb4913f8017a10b6
real-gps .github/workflows/e2e-real-gps.yml e828ee8ca87911e92bfbc09f372a8b2f0c1bfc2212fb4d6550f1fc083e974c7b
relay-management .github/workflows/e2e-relay-management.yml 2289ce3defcb40f730fc33141bfcc628337c9cedba819f43eac11eeeb86cf19a
resume .github/workflows/e2e-android-resume.yml fdf8183b27a319a168d28af135782c121350e14ad6f9e285c5ab0ca2b9925977
resume-stop .github/workflows/e2e-android-resume.yml fdf8183b27a319a168d28af135782c121350e14ad6f9e285c5ab0ca2b9925977
"

# check <root> <frozen table>
check() {
  local root="$1" table="$2" fail=0 ids id path pin got names name used
  if ! ids="$(jq -r 'if (.lanes | type) == "array" then .lanes[].id, .ios_batches[]?.lanes[].id else error("no lanes") end' "${root}/tooling/e2e/lanes.json" 2>/dev/null)"; then
    echo "FAIL the lane manifest is missing or unreadable: ${root}/tooling/e2e/lanes.json" >&2
    return 1
  fi
  while read -r id path pin; do
    [[ -n "${id}" ]] || continue
    if [[ "${pin}" == new ]]; then
      names="$(jq -r --arg id "${id}" '.lanes[] | select(.id == $id) | (.drive[]?.argv[0], .apks[]?.target) | split("/") | last' "${root}/tooling/e2e/lanes.json")"
      used="$([[ -n "${names}" ]] || echo "(the row names no runner and no target)")"
      while read -r name; do
        [[ -z "${name}" ]] || used+="$(grep -lE "^[[:space:]]*[^#[:space:]].*${name//./[.]}" "${root}"/.github/workflows/*.yml || true)"
      done <<<"${names}"
      if [[ -n "${used}" ]]; then
        echo "FAIL F3 lane ${id} is marked new, but its runner or target is already in ${used//"${root}/"/ }: pin that workflow instead" >&2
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
        echo "FAIL F1 ${path} changed while lane ${id} migrates: mirror the change in its lanes.json row and lane.sh (an iOS lane: ios-batch.sh), then pin ${got}" >&2
        fail=1
      fi
    fi
    if ! grep -qxF -- "${id}" <<<"${ids}"; then
      echo "FAIL F2 lane ${id} is pinned but is no row of lanes.json" >&2
      fail=1
    fi
  done <<<"${table}"
  while read -r id; do
    if ! awk -v id="${id}" '$1 == id { found = 1 } END { exit !found }' <<<"${table}"; then
      echo "FAIL F3 lane ${id} is a row of lanes.json with no frozen old workflow here" >&2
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
    jq -n '{schema: 1, lanes: [$ARGS.positional[] | {id: ., apks: [{target: "integration_test/\(.)_test.dart"}], drive: [{argv: ["tooling/e2e/ci/run-\(.).sh"]}]}]}' --args "$@" > "${d}/tooling/e2e/lanes.json"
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
  jq '.ios_batches = [{id: "b", lanes: [{id: "ios-new"}]}]' "${tmp}/unpinned/tooling/e2e/lanes.json" > "${tmp}/unpinnedios/tooling/e2e/lanes.json"
  _case "an iOS batch's lane with no frozen old workflow fails" 1 "F3 lane ios-new" "${tmp}/unpinnedios" "${table}"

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
  echo "check_migrating_lanes_frozen.sh: self-test passed (${cases}/${cases}: an unchanged pinned file, a deleted one marked retired and a lane marked new that no workflow names pass; an edited one, one deleted unmarked or marked but present, a pinned lane with no row, a row of either kind with no pin, a lane marked new that a workflow still runs and an unreadable manifest each fail)."
}

command -v jq >/dev/null || { echo "check_migrating_lanes_frozen.sh: jq is required" >&2; exit 2; }
case "${1:-}" in
  --self-test) self_test ;;
  "")
    check "${REPO_ROOT}" "${FROZEN}" || exit 1
    echo "check_migrating_lanes_frozen.sh: OK — every migrating lane's old workflow is unchanged and every lanes.json row has one pinned or never had one."
    ;;
  *) echo "usage: $0 [--self-test]" >&2; exit 2 ;;
esac
