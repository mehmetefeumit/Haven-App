#!/usr/bin/env bash
#
# The one entry point of a manifest-driven Android lane
# (docs/CI_RESTRUCTURE_PLAN.md Appendix A.4). A lane is a row of
# tooling/e2e/lanes.json; this script reads the row and does what a lane
# workflow used to spell out in YAML, so the workflow holds no lane logic and
# a developer runs locally what CI runs.
#
# It WRAPS the lane's existing `run-*.sh` runner unchanged: no oracle, marker
# predicate or wait inside a runner moves here. What moves here is what
# surrounded it — the build hand-off, the inputs' verification, the deadline,
# the failure diagnostics, and the staging of what a lane may upload.
#
# Subcommands, in a lane job's order:
#   plan                          validate the manifest; print the lane and
#                                 build-shard matrices for $GITHUB_OUTPUT
#   build <out-dir> <id>...       (android-build) build each row's APKs and
#                                 write its build-info.json
#   flutter-version <in-dir> <id> print HAVEN_FLUTTER_VERSION=<v> from the
#                                 row's build-info.json, for $GITHUB_ENV
#   prepare <id> <in-dir>         verify the inputs (commit, env, APK and
#                                 scanner digests, Flutter), install them,
#                                 pub get, rotate the needle directory, start
#                                 the row's relays
#   drive <id>                    (inside the emulator action) run the row's
#                                 runner under its deadline; exit with the
#                                 runner's own exit code
#   render <out-file>             the lane workflow with each row's values and
#                                 drive command written in, for the workflow
#                                 guards (scripts/ci/lib/lane_render.sh)
#   finish <id>                   diagnostics when the drive did not pass; the
#                                 closed-world staging of the upload; exit
#                                 1 on a leak, a scan's own code when it could
#                                 not certify
#   judge <id>                    backstop: non-zero unless the drive passed
#                                 and finish passed; writes verdict.json
#   discard-needles               remove this run's needle files
#   teardown <id>                 stop the row's relays
#   --self-test                   hermetic: every subcommand against fixtures
#
# Exit codes: a subcommand's own failure is 1; misuse, a manifest that does
# not validate, or inputs that do not match what the row says are 2 (harness —
# never the runners' local-build fallback); `drive` exits with the runner's
# code.
#
# Step 1 of phase 4 moves one lane (clock-skew). A row may list only what has
# moved: `oracles` must be empty and `logscan_profile` must be `host` until the
# wire oracles' dispatch table lands with the first proxy lane, `drive` holds
# one invocation (the step cap allows one deadline) until a lane with two
# moves, and the `infra` and `diag` names are the ones this file implements.
set -Eeuo pipefail

LANE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="${HAVEN_LANE_REPO_ROOT:-$(cd "${LANE_DIR}/../../.." && pwd)}"
MANIFEST="${HAVEN_LANES_MANIFEST:-${REPO_ROOT}/tooling/e2e/lanes.json}"
STATE="${HAVEN_LANE_STATE:-${RUNNER_TEMP:-/tmp}/lane}"
PINNED_IDS_FILE="${HAVEN_LANE_PINNED_FILE:-${REPO_ROOT}/scripts/ci/check_all_jobs_passed.sh}"
LANE_WORKFLOW="${HAVEN_LANE_WORKFLOW:-${REPO_ROOT}/.github/workflows/e2e-android-lanes.yml}"
# Fixed, never arguments: the runners read the APKs from here and the log
# gate's default scanner path is this one (logscan-gate.sh LOGSCAN_DEFAULT_BIN),
# so `prepare` is its one writer and no lane chooses the scanner.
readonly NEEDLE_DIR=/tmp/haven-soak/needles
APK_DIR="${HAVEN_LANE_APK_DIR:-/tmp/integration-apks}"
SCANNER_PATH="${REPO_ROOT}/tooling/logscan/target/release/haven-logscan"

readonly KNOWN_INFRA="strfry"
readonly KNOWN_DIAG="base clock"
# The emulator options every lane shares; a row adds only `-memory`.
readonly EMULATOR_OPTIONS_BASE="-no-snapshot-save -no-window -gpu swiftshader_indirect -noaudio -no-boot-anim -camera-back none"
# step_cap = deadline + 1 (run-with-deadline's kill grace) + 7 (the emulator
# action's emulator-boot-timeout, 420 s) + 2 (the action's own setup and
# teardown, outside both) — the arithmetic every lane header did by hand.
readonly STEP_CAP_OVER_DEADLINE=10
# The sum of every capped step of the lane workflow but the drive; the
# self-test re-adds them from the workflow text, so the two cannot drift.
readonly TEMPLATE_FIXED_CAPS=65
readonly BUILD_INFO_SCHEMA=1

die() { echo "lane.sh: $*" >&2; exit 2; }
note() { echo "lane.sh: $*" >&2; }

sha256_of() { sha256sum "$1" | cut -d' ' -f1; }

# The row's `env`, canonical: what the build hashes and `prepare` compares.
env_sha256() { jq -cS '.env' <<<"$1" | sha256sum | cut -d' ' -f1; }

row_of() {
  local id="$1" rows
  [[ -f "${MANIFEST}" ]] || die "no manifest at ${MANIFEST}"
  rows="$(jq -c --arg id "${id}" '[.lanes[] | select(.id == $id)]' "${MANIFEST}")" \
    || die "the manifest does not parse as JSON"
  [[ "$(jq 'length' <<<"${rows}")" == 1 ]] || die "no single row has id '${id}'"
  jq -c '.[0]' <<<"${rows}"
}

apk_name() { local t="${1##*/}"; echo "${t%.dart}"; }

# The literal lane-id list in check_all_jobs_passed.sh: removing a lane takes
# that edit as well as the manifest's, as removing a ci.yml job takes two.
pinned_ids() {
  local line
  line="$(grep -E '^readonly PINNED_LANE_IDS="[^"]*"$' "${PINNED_IDS_FILE}" || true)"
  [[ -n "${line}" ]] || die "no 'readonly PINNED_LANE_IDS=\"…\"' line in ${PINNED_IDS_FILE}"
  line="${line#*\"}"
  tr ' ' '\n' <<<"${line%\"}" | grep -v '^$' | LC_ALL=C sort
}

# validate — every rule a row must meet. Prints one line per violation; the
# caller fails on any.
validate() {
  jq -r '
    def err(id; msg): "\(id): \(msg)";
    if .schema != 1 then "manifest: schema must be 1"
    elif (.lanes | type) != "array" or (.lanes | length) == 0 then "manifest: no lanes"
    else
      ([.lanes[].id] | group_by(.) | map(select(length > 1)) | .[] | "manifest: duplicate id \(.[0])"),
      (.lanes[] | . as $r | ($r.id // "?") as $id |
        (if ($id | type) != "string" or ($id | test("^[a-z0-9]+(-[a-z0-9]+)*$") | not) then err($id; "bad id") else empty end),
        (if $r.platform != "android" then err($id; "platform must be android") else empty end),
        (if ($r.why | type) != "string" or ($r.why | length) == 0 then err($id; "no why") else empty end),
        (if ($r.env | type) != "object" then err($id; "env must be an object")
         else
           ($r.env | to_entries[] |
             (if (.key | test("^HAVEN_[A-Z0-9_]+$") | not) then err($id; "env key \(.key) is not HAVEN_*")
              elif (.key | test("^HAVEN_(LOGSCAN|LANE)")) then err($id; "env key \(.key) is lane.sh'"'"'s own: the scan switch, its profile and binary, and the lane'"'"'s paths are never a row'"'"'s to set")
              else empty end),
             (if (.value | type) != "string" or (.value | test("^[^\n\r]*$") | not) then err($id; "env \(.key) must be a one-line string") else empty end)),
           (if ($r.env.HAVEN_LIVE_SYNC // "") | test("^(true|false)$") | not then err($id; "env must declare HAVEN_LIVE_SYNC as true or false") else empty end)
         end),
        (if ($r.apks | type) != "array" or ($r.apks | length) == 0 then err($id; "no apks")
         else
           ($r.apks[] | if (keys != ["target"]) or (.target | test("^integration_test/[A-Za-z0-9_/]+\\.dart$") | not) then err($id; "apk entry must be {target: integration_test/….dart}") else empty end),
           ([$r.apks[].target | split("/") | last] | group_by(.) | map(select(length > 1)) | .[] | err($id; "two targets named \(.[0])"))
         end),
        (if ($r.device | type) != "object" or ($r.device.api | type) != "number" or ($r.device.image | IN("google_apis", "default") | not)
            or (($r.device.memory_mb // 1) | type) != "number" or ($r.device | keys - ["api","image","memory_mb"] | length) > 0
         then err($id; "device must be {api, image: google_apis|default, memory_mb?}") else empty end),
        (if ($r.infra | type) != "array" then err($id; "infra must be an array") else empty end),
        (if ($r.drive | type) != "array" or ($r.drive | length) != 1 then err($id; "drive must hold exactly one invocation: the step cap allows one deadline")
         else ($r.drive[] |
           (if (.argv | type) != "array" or (.argv | length) == 0 or (.argv[0] | test("^tooling/e2e/ci/run-[a-z0-9-]+\\.sh$") | not)
            then err($id; "a drive argv must start with tooling/e2e/ci/run-*.sh") else empty end),
           (if keys != ["argv"] then err($id; "a drive entry holds only argv: the row'"'"'s env is the drive'"'"'s, and the rendered job carries it") else empty end),
           (if (.argv | type) == "array" and any(.argv[]; (type) != "string" or test("^[A-Za-z0-9_./{}:=+,-]+$") | not)
            then err($id; "a drive argv word may hold only [A-Za-z0-9_./{}:=+,-]: the rendered command is read as written") else empty end))
         end),
        (if ($r.deadline_min | type) != "number" or $r.deadline_min < 1 or ($r.deadline_min | floor) != $r.deadline_min then err($id; "deadline_min must be a positive integer") else empty end),
        (if ($r.uncapped_min | type) != "number" or $r.uncapped_min <= 0 then err($id; "uncapped_min must be positive") else empty end),
        (if ($r.uncapped_measured | type) != "string" or ($r.uncapped_measured | test("^[0-9]+ runs, worst [0-9]+") | not)
         then err($id; "uncapped_measured must say \"<n> runs, worst <run id>\": the C6 provenance of uncapped_min") else empty end),
        (if $r.logscan_profile != "host" then err($id; "logscan_profile must be host until the wire oracles move") else empty end),
        (if ($r.logs | type) != "array" or ($r.logs | length) == 0 or any($r.logs[]; test("^/tmp/[A-Za-z0-9._-]+$") | not)
         then err($id; "logs must be absolute /tmp/<dir> paths") else empty end),
        (if $r.oracles != [] then err($id; "oracles must be empty until their dispatch table lands") else empty end),
        (if ($r.diag | type) != "array" then err($id; "diag must be an array") else empty end),
        (if $r.caller != "e2e-android" then err($id; "caller must be e2e-android") else empty end),
        (if $r.release_gate != false then err($id; "release_gate rows need check_ci_verdict.sh to learn them first") else empty end),
        (if $r.nightly != false then err($id; "nightly rows need e2e-nightly.yml to call the lane workflow first") else empty end),
        (if ($r | keys - ["id","platform","why","env","apks","device","infra","drive","deadline_min","uncapped_min","uncapped_measured","logscan_profile","logs","oracles","diag","caller","release_gate","nightly"] | length) > 0
         then err($id; "unknown field(s) \($r | keys - ["id","platform","why","env","apks","device","infra","drive","deadline_min","uncapped_min","uncapped_measured","logscan_profile","logs","oracles","diag","caller","release_gate","nightly"] | join(","))") else empty end)
      )
    end
  ' "${MANIFEST}" || echo "manifest: does not parse as JSON"

  # What jq cannot see: names this file implements, files that exist, and
  # placeholders that name one of the row's own APKs.
  local id row name arg t
  while IFS= read -r id; do
    row="$(jq -c --arg id "${id}" '.lanes[] | select(.id == $id)' "${MANIFEST}")"
    while IFS= read -r name; do
      [[ " ${KNOWN_INFRA} " == *" ${name} "* ]] || echo "${id}: unknown infra '${name}'"
    done < <(jq -r '.infra[]?' <<<"${row}")
    while IFS= read -r name; do
      [[ " ${KNOWN_DIAG} " == *" ${name} "* ]] || echo "${id}: unknown diag slice '${name}'"
    done < <(jq -r '.diag[]?' <<<"${row}")
    while IFS= read -r t; do
      [[ -f "${REPO_ROOT}/haven/${t}" ]] || echo "${id}: target haven/${t} does not exist"
    done < <(jq -r '.apks[]?.target // empty' <<<"${row}")
    while IFS= read -r arg; do
      [[ -f "${REPO_ROOT}/${arg}" ]] || echo "${id}: runner ${arg} does not exist"
    done < <(jq -r '.drive[]?.argv[0]? // empty' <<<"${row}")
    while IFS= read -r arg; do
      name="${arg#\{apk:}"; name="${name%\}}"
      jq -e --arg n "${name}" '[.apks[].target | split("/") | last | rtrimstr(".dart")] | index($n)' <<<"${row}" >/dev/null \
        || echo "${id}: placeholder ${arg} names none of the row's APKs"
    done < <(jq -r '.drive[]?.argv[]? | select(type == "string" and startswith("{apk:"))' <<<"${row}")
  done < <(jq -r '.lanes[]?.id? // empty' "${MANIFEST}" 2>/dev/null)

  local got want
  got="$(jq -r '.lanes[]?.id? // empty' "${MANIFEST}" 2>/dev/null | LC_ALL=C sort | tr '\n' ' ')"
  want="$(pinned_ids | tr '\n' ' ')"
  [[ "${got}" == "${want}" ]] || echo "manifest: lane ids (${got% }) differ from PINNED_LANE_IDS in check_all_jobs_passed.sh (${want% })"
}

require_valid() {
  local problems
  problems="$(validate)"
  if [[ -n "${problems}" ]]; then
    printf 'lane.sh: %s\n' "${problems}" >&2
    die "the manifest does not validate"
  fi
}

step_cap_of() { echo $(( $(jq '.deadline_min' <<<"$1") + STEP_CAP_OVER_DEADLINE )); }

job_cap_of() {
  jq -r --argjson fixed "${TEMPLATE_FIXED_CAPS}" --argjson over "${STEP_CAP_OVER_DEADLINE}" \
    '($fixed + .deadline_min + $over + .uncapped_min) | ceil' <<<"$1"
}

emulator_options_of() {
  local mem
  mem="$(jq -r '.device.memory_mb // empty' <<<"$1")"
  echo "${EMULATOR_OPTIONS_BASE}${mem:+ -memory ${mem}}"
}

cmd_plan() {
  require_valid
  # Longest deadline first, dealt round-robin over at most two build shards,
  # so the long lanes' builds are spread rather than typed. Each lane carries
  # its shard: it downloads that shard's APKs and nothing else.
  local assign
  assign="$(jq -c '[.lanes | sort_by(-.deadline_min, .id) | to_entries[] | {id: .value.id, shard: (.key % 2 + 1 | tostring)}]' "${MANIFEST}")"
  local id row lanes='[]' entry
  while IFS= read -r id; do
    row="$(row_of "${id}")"
    entry="$(jq -cn --arg id "${id}" --argjson api "$(jq '.device.api' <<<"${row}")" \
      --arg image "$(jq -r '.device.image' <<<"${row}")" \
      --arg opts "$(emulator_options_of "${row}")" \
      --argjson step "$(step_cap_of "${row}")" --argjson job "$(job_cap_of "${row}")" \
      --arg shard "$(jq -r --arg id "${id}" '.[] | select(.id == $id) | .shard' <<<"${assign}")" \
      '{id: $id, api: $api, image: $image, emulator_options: $opts, step_cap: $step, job_cap: $job, shard: $shard}')"
    lanes="$(jq -c --argjson e "${entry}" '. + [$e]' <<<"${lanes}")"
  done < <(jq -r '.lanes[] | select(.caller == "e2e-android") | .id' "${MANIFEST}")
  # An empty matrix is undocumented in Actions; refuse it rather than learn.
  [[ "$(jq 'length' <<<"${lanes}")" -gt 0 ]] || die "no lane has caller e2e-android"
  echo "android=${lanes}"
  echo "build_shards=$(jq -c 'group_by(.shard) | map({shard: .[0].shard, lanes: (map(.id) | join(" "))})' <<<"${assign}")"
}

cmd_build() {
  (( $# >= 2 )) || die "usage: build <out-dir> <id>..."
  local out="$1" id row t name dest first_env="" commit flutter_version
  shift
  require_valid
  commit="$(git -C "${REPO_ROOT}" rev-parse HEAD)"
  flutter_version="$(flutter --version --machine | jq -r '.frameworkVersion')"
  [[ "${flutter_version}" =~ ^[0-9]+\.[0-9]+\.[0-9]+ ]] || die "could not read the Flutter version"
  for id in "$@"; do
    row="$(row_of "${id}")"
    # Two define sets in one build tree is a sequence nothing here has proved
    # leaves no define behind (Appendix A.9); refuse it until it is proved.
    if [[ -n "${first_env}" && "$(env_sha256 "${row}")" != "${first_env}" ]]; then
      die "rows with different env in one build job ('${id}'): define carry-over across builds is unproved"
    fi
    first_env="$(env_sha256 "${row}")"
    local -a targets=()
    mapfile -t targets < <(jq -r '.apks[].target' <<<"${row}")
    (
      while IFS=$'\t' read -r k v; do export "${k}=${v}"; done < <(jq -r '.env | to_entries[] | "\(.key)\t\(.value)"' <<<"${row}")
      cd "${REPO_ROOT}/haven"
      bash ../tooling/e2e/ci/build-integration-apks.sh "${targets[@]}"
    )
    dest="${out}/android-apks-${id}"
    mkdir -p "${dest}"
    local apks='[]'
    for t in "${targets[@]}"; do
      name="$(apk_name "${t}")"
      cp "${APK_DIR}/${name}.apk" "${dest}/${name}.apk"
      apks="$(jq -c --arg n "${name}" --arg t "${t}" --arg s "$(sha256_of "${dest}/${name}.apk")" \
        '. + [{name: $n, target: $t, sha256: $s}]' <<<"${apks}")"
    done
    jq -n --argjson schema "${BUILD_INFO_SCHEMA}" --arg lane "${id}" --arg commit "${commit}" \
      --argjson env "$(jq -c '.env' <<<"${row}")" --arg env_sha256 "$(env_sha256 "${row}")" \
      --arg flutter "${flutter_version}" --argjson apks "${apks}" \
      '{schema: $schema, lane: $lane, commit: $commit, env: $env, env_sha256: $env_sha256,
        flutter_version: $flutter, apks: $apks}' > "${dest}/build-info.json"
    note "built ${id}: $(jq -r '[.[].name] | join(", ")' <<<"${apks}")"
  done
}

build_info_of() {
  local in="$1" id="$2" info
  info="${in}/android-apks-${id}/build-info.json"
  [[ -f "${info}" ]] || die "no build-info.json for '${id}' under ${in}: the build did not hand this lane its APKs"
  jq -e . "${info}" >/dev/null 2>&1 || die "build-info.json for '${id}' does not parse"
  echo "${info}"
}

cmd_flutter_version() {
  (( $# == 2 )) || die "usage: flutter-version <in-dir> <id>"
  local info v
  info="$(build_info_of "$1" "$2")"
  v="$(jq -r '.flutter_version' "${info}")"
  [[ "${v}" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.+-][0-9A-Za-z.]+)?$ ]] || die "build-info.json carries no Flutter version"
  echo "HAVEN_FLUTTER_VERSION=${v}"
}

# verify_inputs <id> <in-dir> — everything prepare checks before it installs
# anything; separate so the self-test can drive it without a device.
verify_inputs() {
  local id="$1" in="$2" row info name want got sum
  row="$(row_of "${id}")"
  info="$(build_info_of "${in}" "${id}")"
  [[ "$(jq -r '.schema' "${info}")" == "${BUILD_INFO_SCHEMA}" ]] || die "build-info.json schema is not ${BUILD_INFO_SCHEMA}"
  [[ "$(jq -r '.lane' "${info}")" == "${id}" ]] || die "build-info.json names another lane"
  [[ "$(jq -r '.commit' "${info}")" == "$(git -C "${REPO_ROOT}" rev-parse HEAD)" ]] \
    || die "the APKs were built from another commit than this checkout"
  [[ "$(jq -r '.env_sha256' "${info}")" == "$(env_sha256 "${row}")" ]] \
    || die "the APKs were built with another env than the row's"
  want="$(jq -r '[.apks[].target | split("/") | last | rtrimstr(".dart")] | sort | join(" ")' <<<"${row}")"
  got="$(jq -r '[.apks[].name] | sort | join(" ")' "${info}")"
  [[ "${want}" == "${got}" ]] || die "build-info.json lists APKs (${got}) other than the row's (${want})"
  while IFS=$'\t' read -r name sum; do
    [[ -f "${in}/android-apks-${id}/${name}.apk" ]] || die "APK ${name} is missing from the lane's inputs"
    [[ "$(sha256_of "${in}/android-apks-${id}/${name}.apk")" == "${sum}" ]] || die "APK ${name} does not match its build-info digest"
  done < <(jq -r '.apks[] | "\(.name)\t\(.sha256)"' "${info}")
  local scanner="${in}/e2e-host-tools/haven-logscan" expect="${HAVEN_SCANNER_SHA256:-}"
  [[ "${expect}" =~ ^[0-9a-f]{64}$ ]] || die "HAVEN_SCANNER_SHA256 is not the digest the scanner's job published"
  [[ -f "${scanner}" ]] || die "the scanner is missing from the lane's inputs"
  [[ "$(sha256_of "${scanner}")" == "${expect}" ]] || die "the scanner does not match the digest its job published"
  local fv
  fv="$(flutter --version --machine | jq -r '.frameworkVersion')"
  [[ "${fv}" == "$(jq -r '.flutter_version' "${info}")" ]] || die "Flutter ${fv} drives, but the APKs were built with another"
}

start_infra() {
  local name
  for name in "$@"; do
    case "${name}" in
      strfry) bash "${LANE_DIR}/start-strfry.sh" ;;
      *) die "unknown infra '${name}'" ;;
    esac
  done
}

cmd_prepare() {
  (( $# == 2 )) || die "usage: prepare <id> <in-dir>"
  local id="$1" in="$2" row name
  require_valid
  row="$(row_of "${id}")"
  verify_inputs "${id}" "${in}"
  [[ ! -e "${SCANNER_PATH}" ]] || die "a scanner is already at ${SCANNER_PATH}: prepare is its one writer"
  mkdir -p "$(dirname "${SCANNER_PATH}")" "${APK_DIR}" "${STATE}"
  install -m 0755 "${in}/e2e-host-tools/haven-logscan" "${SCANNER_PATH}"
  while IFS= read -r name; do
    cp "${in}/android-apks-${id}/${name}.apk" "${APK_DIR}/${name}.apk"
  done < <(jq -r '.apks[].name' "$(build_info_of "${in}" "${id}")")
  (cd "${REPO_ROOT}/haven" && bash ../scripts/ci/retry_on_network_failure.sh -- flutter pub get)
  bash "${LANE_DIR}/rotate-needle-dir.sh"
  local -a infra=()
  mapfile -t infra < <(jq -r '.infra[]' <<<"${row}")
  start_infra ${infra[@]+"${infra[@]}"}
}

export_row_env() {
  local k v
  while IFS=$'\t' read -r k v; do export "${k}=${v}"; done < <(jq -r '.env | to_entries[] | "\(.key)\t\(.value)"' <<<"$1")
  export HAVEN_LOGSCAN=true
  HAVEN_LOGSCAN_PROFILE="$(jq -r '.logscan_profile' <<<"$1")"
  export HAVEN_LOGSCAN_PROFILE
}

# drive_words <row> — the drive step's command, one word per line: what
# `drive` runs and what `render` writes into the step's `script:`, so the
# command a guard reads is the command that runs. The APK placeholders
# resolve to the directory `prepare` installs them in.
drive_words() {
  local row="$1" arg
  printf '%s\n' bash tooling/e2e/ci/run-with-deadline.sh "$(jq '.deadline_min' <<<"${row}")m" \
    "$(jq -r '.id' <<<"${row}") drive" -- bash
  while IFS= read -r arg; do
    if [[ "${arg}" =~ ^\{apk:([A-Za-z0-9_]+)\}$ ]]; then
      arg="${APK_DIR}/${BASH_REMATCH[1]}.apk"
    fi
    printf '%s\n' "${arg}"
  done < <(jq -r '.drive[0].argv[]' <<<"${row}")
}

cmd_drive() {
  (( $# == 1 )) || die "usage: drive <id>"
  local id="$1" row rc=0
  require_valid
  row="$(row_of "${id}")"
  mkdir -p "${STATE}"
  rm -f "${STATE}/drive.rc"
  local -a words=()
  mapfile -t words < <(drive_words "${row}")
  cd "${REPO_ROOT}"
  (
    export_row_env "${row}"
    exec "${words[@]}"
  ) || rc=$?
  echo "${rc}" > "${STATE}/drive.rc"
  exit "${rc}"
}

# render <out-file> — the lane workflow as each row runs it: the one `lane`
# job becomes a job per planned row, `lane-<id>`, with that row's matrix
# values, its env and its drive command written in, and the matrix gone.
# The workflow guards (check_e2e_step_timeout_ordering.sh,
# check_android_sdk_provisioned.sh, …) read this, through
# scripts/ci/lib/lane_render.sh, in place of the template, so each row's
# derived caps and command meet the same rules a hand-written lane did.
readonly TEMPLATE_DRIVE='bash tooling/e2e/ci/lane.sh drive "${HAVEN_LANE}"'
cmd_render() {
  (( $# == 1 )) || die "usage: render <out-file>"
  local out="$1" plan lanes entry id row script w q env_lines uncapped
  plan="$(cmd_plan)"
  lanes="$(sed -n 's/^android=//p' <<<"${plan}")"
  # A line indented deeper than `script:` after the drive line continues its
  # plain scalar (YAML folds it into the command), which a line-oriented
  # guard would not read; the drive line ends its value.
  awk -v want="          script: ${TEMPLATE_DRIVE}" '
      $0 == want { after = 1; next }
      after && NF { match($0, /^ */); if (RLENGTH > 10) bad = 1; after = 0 }
      END { exit bad }' "${LANE_WORKFLOW}" \
    || die "the lane workflow's drive line is continued on the next line; render replaces only that line, so the drive step must be exactly 'script: ${TEMPLATE_DRIVE}'"
  {
    sed -n '1,/^jobs:$/p' "${LANE_WORKFLOW}"
    while IFS= read -r entry; do
      id="$(jq -r '.id' <<<"${entry}")"
      row="$(row_of "${id}")"
      script=""
      while IFS= read -r w; do
        q="${w}"
        [[ "${w}" != *" "* ]] || q="\"${w}\""
        script+="${script:+ }${q}"
      done < <(drive_words "${row}")
      env_lines="$(jq -r '(.env + {HAVEN_LOGSCAN: "true", HAVEN_LOGSCAN_PROFILE: .logscan_profile}) | to_entries[] | "      \(.key): \(.value | tojson)"' <<<"${row}")"
      uncapped="$(jq -r '"\(.uncapped_min) (\(.uncapped_measured))"' <<<"${row}")"
      awk '
          BEGIN { in_jobs = 0 }
          /^jobs:$/ { in_jobs = 1; next }
          !in_jobs { next }
          /^    strategy:$/ { skip = 1; next }
          skip && /^    [a-z-]+:/ { skip = 0 }
          skip { next }
          { print }
        ' "${LANE_WORKFLOW}" | DRIVE_LINE="${TEMPLATE_DRIVE}" jq -Rr --argjson e "${entry}" --arg script "${script}" '
          gsub("\\$\\{\\{ matrix\\.id \\}\\}"; $e.id)
          | gsub("\\$\\{\\{ matrix\\.api \\}\\}"; ($e.api | tostring))
          | gsub("\\$\\{\\{ matrix\\.image \\}\\}"; $e.image)
          | gsub("\\$\\{\\{ matrix\\.shard \\}\\}"; $e.shard)
          | gsub("\\$\\{\\{ matrix\\.emulator_options \\}\\}"; $e.emulator_options)
          | gsub("\\$\\{\\{ matrix\\.step_cap \\}\\}"; ($e.step_cap | tostring))
          | gsub("\\$\\{\\{ matrix\\.job_cap \\}\\}"; ($e.job_cap | tostring))
          | if test("^  lane:$") then "  lane-\($e.id):"
            elif . == "          script: \(env.DRIVE_LINE)" then "          script: \($script)"
            else . end' \
        | awk -v env_lines="${env_lines}" -v uncapped="${uncapped}" '
            /^    timeout-minutes: [0-9]+$/ && !capped { print "    # job-uncapped-minutes: " uncapped; capped = 1 }
            { print }
            /^    env:$/ && !envd { print env_lines; envd = 1 }
          '
    done < <(jq -c '.[]' <<<"${lanes}")
  } > "${out}"
  # Nothing of the matrix may survive: a placeholder left would be read by a
  # guard as text, and a guard that cannot parse it fails anyway — refuse here
  # with the reason.
  if grep -n 'matrix\.' "${out}" >&2; then die "render left a matrix reference in ${out}"; fi
  # The drive line is replaced only in its exact form, so anything added to
  # it (a second command, a block `script: |`) survives as `lane.sh drive`
  # and is refused here rather than hidden from the guards.
  if grep -nE '^[^#]*lane\.sh drive' "${out}" >&2; then
    die "the lane workflow's drive step is not exactly 'script: ${TEMPLATE_DRIVE}'; render replaces only that line"
  fi
  [[ "$(grep -c '^          script: bash tooling/e2e/ci/run-with-deadline\.sh ' "${out}")" == "$(jq 'length' <<<"${lanes}")" ]] \
    || die "render wrote a drive command for some rows only"
}

# The diagnostic slices, the old lane steps' text verbatim. `base` is the
# shared head every Android lane wrote; the rest are a lane's own subject.
diag_slice() {
  case "$1" in
    base)
      echo "adb: ${2}"
      echo "device: ${3}"
      echo
      echo "=== df -h ==="
      df -h || true
      echo
      echo "=== free -h ==="
      free -h || true
      echo
      echo "=== adb devices -l (after reconnect attempt) ==="
      adb devices -l || true
      ;;
    clock)
      echo
      echo "=== host vs device clock (the lane's own subject) ==="
      echo "host   $(date -u +%s)"
      echo "device $(adb shell date -u +%s 2>/dev/null | tr -dc '0-9')"
      echo
      echo "=== automatic-time settings (must both read 0) ==="
      echo "auto_time      $(adb shell settings get global auto_time 2>/dev/null | tr -d '\r')"
      echo "auto_time_zone $(adb shell settings get global auto_time_zone 2>/dev/null | tr -d '\r')"
      ;;
    *) die "unknown diag slice '$1'" ;;
  esac
}

# capture_diag <row> — the old `if: failure()` diagnostics step: written as
# `diag.log` into the row's first log directory (`.log`, so the staging scan
# below walks it too) and scanned at once, a leak withholding it.
capture_diag() {
  local row="$1" dir sdk adb_state=absent device_state=none devices="" slice rc=0
  dir="$(jq -r '.logs[0]' <<<"${row}")"
  mkdir -p "${dir}" "${STATE}"
  # `adb` reaches PATH only through the emulator action; when it never ran,
  # resolve it from the SDK and say in fixed words which case this is.
  sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
  if [[ -n "${sdk}" ]]; then PATH="${sdk}/platform-tools:${PATH}"; fi
  if command -v adb >/dev/null 2>&1; then adb_state=resolved; fi
  if [[ "${adb_state}" == resolved ]]; then
    adb reconnect offline >/dev/null 2>&1 || true
    devices="$(adb devices 2>/dev/null || true)"
  fi
  if grep -qE '^[^[:space:]]+[[:space:]]+[a-z]+$' <<<"${devices}"; then
    device_state=present
    timeout 60 adb wait-for-device || true
  fi
  {
    while IFS= read -r slice; do diag_slice "${slice}" "${adb_state}" "${device_state}"; done \
      < <(jq -r '.diag[]' <<<"${row}")
  } > "${dir}/diag.log" 2>&1 || true
  diag_scan "${dir}/diag.log" "${STATE}/diag.ndjson" || rc=$?
  if (( rc == 1 )); then
    echo "diag withheld: log-privacy gate tripped" > "${dir}/DIAG_LEAK.txt"
  elif (( rc != 0 )); then
    echo "diag uncertified (rc=${rc}): absent, unreadable, empty, or no manifest to scan against" \
      > "${dir}/DIAG_UNSCANNABLE.txt"
  fi
  return "${rc}"
}

# The two scans, as functions only so the self-test can stand a recording
# fake in for them: the needle directory is a constant, which a hermetic test
# must not write.
diag_scan() {
  bash "${LANE_DIR}/scan-logs.sh" --manifest-dir "${NEEDLE_DIR}" --sink "diag=$1" --report "$2"
}
stage_scan() {
  # shellcheck source=tooling/e2e/ci/logscan-gate.sh
  source "${LANE_DIR}/logscan-gate.sh"
  logscan_gate_dir "$@"
}

# The fixed-text markers a runner or the diagnostics leave in place of a
# withheld or uncertified log; nothing else that is not a scanned `.log` may
# be staged.
readonly STAGE_MARKERS="LEAK_DETECTED.txt DIAG_LEAK.txt DIAG_UNSCANNABLE.txt"

# stage <row> <out> — the ONE writer of what a lane uploads (Appendix A.4).
# Closed-world: a file is copied only if it is a `*.log` or a marker; the
# copies are then scanned as a directory by the runners' own gate (same sink
# classes, the run's sealed manifest), and a leak empties the directory.
# Afterwards nothing may be in it that the scan did not see. The copies are
# made and scanned beside <out> and renamed to it only after the verdict, so a
# cancel or a cap mid-scan leaves nothing for the always() upload.
stage() {
  local row="$1" dest="$2" out="$2.staging" dir f base rel rc=0
  rm -rf "${dest:?}" "${out:?}"
  mkdir -p "${out}"
  while IFS= read -r dir; do
    [[ -d "${dir}" ]] || continue
    while IFS= read -r -d '' f; do
      base="${f##*/}"
      rel="${f#"${dir}"/}"
      # A needle or canary file under a `.log` name is still the run's
      # declared identifiers verbatim; everything else not allowed below is
      # left out by the allowlist itself.
      case "${base}" in
        *.needles.*|*.canaries.*)
          note "not staged (a needle file): ${rel}"
          continue ;;
      esac
      if [[ "${base}" == *.log || " ${STAGE_MARKERS} " == *" ${base} "* ]]; then
        mkdir -p "${out}/${dir##*/}/$(dirname "${rel}")"
        cp -p "${f}" "${out}/${dir##*/}/${rel}"
      else
        note "not staged (not a scanned capture): ${rel}"
      fi
    done < <(find "${dir}" -type f -print0)
  done < <(jq -r '.logs[]' <<<"${row}")
  if [[ -n "$(find "${out}" -type f -name '*.log' -print -quit)" ]]; then
    stage_scan "$(jq -r '.logscan_profile' <<<"${row}")" "${NEEDLE_DIR}" "${out}" \
      "${STATE}/stage.ndjson" || rc=$?
  fi
  if (( rc == 1 )); then
    rm -rf "${out:?}"
    mkdir -p "${out}"
    echo "Logs withheld: the log-privacy gate tripped on the staged upload." > "${out}/LEAK_DETECTED.txt"
  fi
  # The closed-world assertion, after everything above: a file the scan did
  # not walk is a broken stager, and the directory goes.
  while IFS= read -r -d '' f; do
    base="${f##*/}"
    if [[ "${base}" != *.log && " ${STAGE_MARKERS} " != *" ${base} "* ]]; then
      rm -rf "${out:?}"
      note "the upload held ${base}, which no scan covered; nothing is uploaded"
      return 2
    fi
  done < <(find "${out}" -type f -print0)
  mv "${out}" "${dest}"
  return "${rc}"
}

cmd_finish() {
  (( $# == 1 )) || die "usage: finish <id>"
  local id="$1" row drive_rc=none diag_rc=0 stage_rc=0 rc=0
  require_valid
  row="$(row_of "${id}")"
  mkdir -p "${STATE}"
  rm -f "${STATE}/finish.rc"
  [[ -f "${STATE}/drive.rc" ]] && drive_rc="$(cat "${STATE}/drive.rc")"
  cd "${REPO_ROOT}"
  export_row_env "${row}"
  if [[ "${drive_rc}" != 0 ]]; then
    capture_diag "${row}" || diag_rc=$?
  fi
  stage "${row}" "${STATE}/out" || stage_rc=$?
  # 1 means a leak and nothing else (check_diag_scan_exit_codes.sh's rule,
  # kept here): a scan that could not certify keeps its own code.
  if (( diag_rc == 1 || stage_rc == 1 )); then rc=1
  elif (( diag_rc != 0 )); then rc="${diag_rc}"
  else rc="${stage_rc}"; fi
  printf '%s %s\n' "${diag_rc}" "${stage_rc}" > "${STATE}/finish.scan"
  echo "${rc}" > "${STATE}/finish.rc"
  (( rc == 0 )) || note "finish: diagnostics scan rc ${diag_rc}, staging scan rc ${stage_rc}"
  exit "${rc}"
}

# class_of <drive_rc> <diag_rc> <stage_rc> — a label for the annotation and
# the metrics, never a decision: every non-pass is red whatever it says.
class_of() {
  local d="$1" g="$2" s="$3"
  if [[ "${g}" == 1 || "${s}" == 1 ]]; then echo product; return; fi
  case "${d}" in
    0) if [[ "${g}" == 0 && "${s}" == 0 ]]; then echo pass; else echo unproven; fi ;;
    1|124|137) echo product ;;
    2) echo harness ;;
    75) echo infra ;;
    *) echo unproven ;;
  esac
}

cmd_judge() {
  (( $# == 1 )) || die "usage: judge <id>"
  local id="$1" drive_rc=none finish_rc=none diag_rc=none stage_rc=none class
  mkdir -p "${STATE}"
  [[ -f "${STATE}/drive.rc" ]] && drive_rc="$(cat "${STATE}/drive.rc")"
  [[ -f "${STATE}/finish.rc" ]] && finish_rc="$(cat "${STATE}/finish.rc")"
  [[ -f "${STATE}/finish.scan" ]] && read -r diag_rc stage_rc < "${STATE}/finish.scan"
  class="$(class_of "${drive_rc}" "${diag_rc}" "${stage_rc}")"
  [[ "${drive_rc}" =~ ^[0-9]+$ ]] || drive_rc=-1
  jq -n --arg lane "${id}" --arg class "${class}" --argjson rc "${drive_rc}" \
    '{lane: $lane, class: $class, rc: $rc}' > "${STATE}/verdict.json"
  if [[ "${drive_rc}" == 0 && "${finish_rc}" == 0 && "${class}" == pass ]]; then
    echo "lane ${id}: pass"
    return 0
  fi
  echo "::error::lane ${id}: ${class} (drive rc ${drive_rc}, finish rc ${finish_rc})"
  return 1
}

cmd_discard_needles() {
  rm -f /tmp/haven-soak/needles/*.needles.decl /tmp/haven-soak/needles/*.needles.json /tmp/haven-soak/needles/*.canaries.json
}

cmd_teardown() {
  (( $# == 1 )) || die "usage: teardown <id>"
  local row name rc=0
  row="$(row_of "$1")"
  while IFS= read -r name; do
    case "${name}" in
      strfry) bash "${LANE_DIR}/stop-strfry.sh" || rc=$? ;;
      *) die "unknown infra '${name}'" ;;
    esac
  done < <(jq -r '.infra[]' <<<"${row}")
  return "${rc}"
}

# --self-test — every subcommand but the device's, against fixtures: the
# manifest rules (one mutation each), the input checks, the drive's exit code
# and argv, the closed-world staging and the verdict. The real manifest is
# planned too, and its clock-skew row held to the caps, emulator options and
# drive command of the old workflow that row replaced (deleted once parity was
# shown, docs/CI_RESTRUCTURE_PLAN.md §8.4), pinned here as literals.
self_test() {
  local fails=0 n=0
  local -r SELF_TEST_CASES=110
  # Globals, not locals: the EXIT trap that removes them runs after this
  # function has returned. The staging rule wants the fixture's log directory
  # directly under /tmp.
  tmp="$(mktemp -d)"
  fxlogs="/tmp/lane-selftest-$$"
  trap 'rm -rf "${tmp:?}" "${fxlogs:?}"' EXIT
  ok() { n=$((n + 1)); echo "  ok   $*"; }
  bad() { n=$((n + 1)); fails=$((fails + 1)); echo "  FAIL $*"; }
  expect_rc() { # expect_rc <want> <label> -- <cmd...>
    local want="$1" label="$2" got=0
    shift 3
    "$@" >"${tmp}/out" 2>&1 || got=$?
    if [[ "${got}" == "${want}" ]]; then ok "${label}"; else bad "${label} (want rc ${want}, got ${got})"; sed 's/^/       | /' "${tmp}/out" | tail -5; fi
  }

  echo "lane.sh --self-test"
  local self="${LANE_DIR}/lane.sh"

  # 1. The real manifest plans, and its derived values are today's.
  local plan
  if plan="$(bash "${self}" plan 2>"${tmp}/err")"; then
    ok "the real manifest plans"
    local lanes
    lanes="$(sed -n 's/^android=//p' <<<"${plan}")"
    [[ "$(jq -r '.[] | select(.id == "clock-skew") | .step_cap' <<<"${lanes}")" == 41 ]] \
      && ok "clock-skew's drive step cap is 41, the old step's" || bad "clock-skew's drive step cap is not 41"
    local old='-no-snapshot-save -no-window -gpu swiftshader_indirect -noaudio -no-boot-anim -camera-back none -memory 6144'
    [[ "$(jq -r '.[] | select(.id == "clock-skew") | .emulator_options' <<<"${lanes}")" == "${old}" ]] \
      && ok "clock-skew's emulator options equal the old workflow's" || bad "clock-skew's emulator options differ from the old workflow's (${old})"
    jq -e 'length > 0 and all(.[]; (.lanes | length) > 0)' <<<"$(sed -n 's/^build_shards=//p' <<<"${plan}")" >/dev/null \
      && ok "every build shard has a lane" || bad "a build shard is empty"
  else
    bad "the real manifest does not plan: $(tail -3 "${tmp}/err")"
  fi
  # The rendering the workflow guards read: one job per row, no matrix
  # reference left, and clock-skew's drive command the old step's argv but
  # for the deadline's label (phase 4's argv diff).
  if bash "${self}" render "${tmp}/rendered.yml" 2>"${tmp}/err"; then
    ok "the real manifest renders"
    [[ "$(grep -c '^  lane-[a-z0-9-]*:$' "${tmp}/rendered.yml")" == "$(jq '[.lanes[] | select(.caller == "e2e-android")] | length' "${MANIFEST}")" ]] \
      && ok "the rendering has one job per row" || bad "the rendering's jobs are not the rows"
    local new_cmd old_cmd
    new_cmd="$(sed -n 's/^          script: //p' "${tmp}/rendered.yml")"
    old_cmd='bash tooling/e2e/ci/run-with-deadline.sh 31m "e2e-clock-skew drive" -- bash tooling/e2e/ci/run-b8-clock-skew.sh /tmp/integration-apks/b8_clock_skew_test.apk integration_test/b8_clock_skew_test.dart'
    [[ "${new_cmd}" == "${old_cmd/\"e2e-clock-skew drive\"/\"clock-skew drive\"}" ]] \
      && ok "clock-skew's drive command is the old step's" || bad "clock-skew's drive command differs: '${new_cmd}' vs '${old_cmd}'"
  else
    bad "the real manifest does not render: $(tail -3 "${tmp}/err")"
  fi
  # A drive line render does not replace exactly is refused, not hidden.
  local wf
  for wf in '; sleep 7200' 'BLOCK' 'CONTINUED'; do
    if [[ "${wf}" == CONTINUED ]]; then
      sed 's|^          script: bash tooling/e2e/ci/lane\.sh drive "${HAVEN_LANE}"$|&\n\n            ; sleep 7200|' "${LANE_WORKFLOW}" > "${tmp}/wf.yml"
    elif [[ "${wf}" == BLOCK ]]; then
      sed 's|^          script: bash tooling/e2e/ci/lane\.sh drive "${HAVEN_LANE}"$|          script: \|\n            bash tooling/e2e/ci/lane.sh drive "${HAVEN_LANE}"|' "${LANE_WORKFLOW}" > "${tmp}/wf.yml"
    else
      sed "s|^\(          script: bash tooling/e2e/ci/lane\.sh drive \"\${HAVEN_LANE}\"\)\$|\1${wf}|" "${LANE_WORKFLOW}" > "${tmp}/wf.yml"
    fi
    if cmp -s "${tmp}/wf.yml" "${LANE_WORKFLOW}"; then bad "the drive-line mutation (${wf}) did not apply"; continue; fi
    expect_rc 2 "render refuses a drive line it would not replace (${wf})" -- env HAVEN_LANE_WORKFLOW="${tmp}/wf.yml" bash "${self}" render "${tmp}/wf-rendered.yml"
  done
  local sum
  sum="$(awk '/^    steps:/{seen=1} seen && /^ *timeout-minutes: [0-9]+ *(#.*)?$/ {s += $2} END{print s + 0}' "${LANE_WORKFLOW}")"
  [[ "${sum}" == "${TEMPLATE_FIXED_CAPS}" ]] \
    && ok "TEMPLATE_FIXED_CAPS (${TEMPLATE_FIXED_CAPS}) is the lane workflow's fixed step caps" \
    || bad "TEMPLATE_FIXED_CAPS is ${TEMPLATE_FIXED_CAPS} but the lane workflow's fixed step caps sum to ${sum}"

  # A fixture tree: a git repo holding two targets and one runner.
  local root="${tmp}/root"
  mkdir -p "${root}/haven/integration_test" "${root}/tooling/e2e/ci" "${root}/scripts/ci"
  touch "${root}/haven/integration_test/a_test.dart" "${root}/haven/integration_test/b_test.dart"
  cat > "${root}/tooling/e2e/ci/run-fixture.sh" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$@" > "${FIXTURE_OUT}/argv.$$"
printf 'HAVEN_LIVE_SYNC=%s HAVEN_LOGSCAN=%s PROFILE=%s\n' "${HAVEN_LIVE_SYNC:-}" "${HAVEN_LOGSCAN:-}" "${HAVEN_LOGSCAN_PROFILE:-}" > "${FIXTURE_OUT}/env.$$"
echo ran >> "${FIXTURE_OUT}/ran"
exit "${FIXTURE_RC:-0}"
EOF
  cp "${LANE_DIR}/run-with-deadline.sh" "${root}/tooling/e2e/ci/"
  echo 'readonly PINNED_LANE_IDS="fx"' > "${root}/scripts/ci/pins.sh"
  git -C "${root}" init -q && git -C "${root}" -c user.email=t@t -c user.name=t commit -q --allow-empty -m fixture
  local good='{"schema":1,"why":"fixture","lanes":[{"id":"fx","platform":"android","why":"fixture",
    "env":{"HAVEN_E2E_RELAY":"ws://10.0.2.2:7777","HAVEN_LIVE_SYNC":"false"},
    "apks":[{"target":"integration_test/a_test.dart"}],
    "device":{"api":34,"image":"google_apis","memory_mb":6144},"infra":["strfry"],
    "drive":[{"argv":["tooling/e2e/ci/run-fixture.sh","{apk:a_test}","plain"]}],
    "deadline_min":2,"uncapped_min":1,"uncapped_measured":"1 runs, worst 1","logscan_profile":"host","logs":["FXLOGS"],
    "oracles":[],"diag":["base"],"caller":"e2e-android","release_gate":false,"nightly":false}]}'
  fx() { # fx <jq mutation> — a fixture manifest of its own; prints its path
    local f
    f="$(mktemp "${tmp}/m.XXXXXX")"
    jq --arg logs "${fxlogs}" '.lanes[0].logs = [$logs]' <<<"${good}" | jq "$1" > "${f}"
    echo "${f}"
  }
  run_fx() { # run_fx <manifest> <args...>
    local m="$1"; shift
    HAVEN_LANE_REPO_ROOT="${root}" HAVEN_LANES_MANIFEST="${m}" HAVEN_LANE_PINNED_FILE="${root}/scripts/ci/pins.sh" \
      HAVEN_LANE_STATE="${tmp}/state" HAVEN_LANE_APK_DIR="${tmp}/apks" HAVEN_LANE_WORKFLOW="${LANE_WORKFLOW}" \
      bash "${self}" "$@"
  }

  # 2. Each manifest rule refuses its one mutation (rc 2); the clean fixture plans.
  expect_rc 0 "the fixture manifest plans" -- run_fx "$(fx .)" plan
  local m label mutation
  while IFS='|' read -r label mutation; do
    m="$(fx "${mutation}")"
    expect_rc 2 "refused: ${label}" -- run_fx "${m}" plan
  done <<'EOF'
a duplicate id|.lanes += [.lanes[0]]
an id the pinned list lacks|.lanes[0].id = "fy"
an unknown infra|.lanes[0].infra = ["strfry","fault-relays"]
an unknown diag slice|.lanes[0].diag = ["base","power"]
an oracle before its table|.lanes[0].oracles = ["wire-journal"]
a target that does not exist|.lanes[0].apks = [{"target":"integration_test/missing_test.dart"}]
a runner that does not exist|.lanes[0].drive[0].argv[0] = "tooling/e2e/ci/run-missing.sh"
a drive that is not a run-*.sh|.lanes[0].drive[0].argv[0] = "tooling/e2e/ci/other.sh"
a placeholder naming no APK|.lanes[0].drive[0].argv[1] = "{apk:b_test}"
no HAVEN_LIVE_SYNC|del(.lanes[0].env.HAVEN_LIVE_SYNC)
a non-HAVEN env key|.lanes[0].env.PATH = "/x"
a proxy profile|.lanes[0].logscan_profile = "proxy"
a release-gate row|.lanes[0].release_gate = true
a nightly row|.lanes[0].nightly = true
an unknown field|.lanes[0].retries = 1
a log directory outside /tmp|.lanes[0].logs = ["/home/x"]
a fractional deadline|.lanes[0].deadline_min = 2.5
an unknown image|.lanes[0].device.image = "aosp_atd"
two drive invocations under one deadline|.lanes[0].drive += [.lanes[0].drive[0]]
a row choosing the scanner binary|.lanes[0].env.HAVEN_LOGSCAN_BIN = "/bin/true"
a row turning the scan off|.lanes[0].env.HAVEN_LOGSCAN = "false"
a row moving lane.sh's state|.lanes[0].env.HAVEN_LANE_STATE = "/tmp/x"
a drive env beside the row's|.lanes[0].drive[0].drive_env = {"SCAN_LOGS":"false"}
a drive word the rendering would expand|.lanes[0].drive[0].argv += ["$(id)"]
EOF

  # 3. prepare's input checks: the good inputs pass, each break is harness (2).
  local in="${tmp}/in" bin="${tmp}/bin" m0
  m0="$(fx .)"
  mkdir -p "${in}/android-apks-fx" "${in}/e2e-host-tools" "${bin}"
  printf 'apk' > "${in}/android-apks-fx/a_test.apk"
  printf 'scanner' > "${in}/e2e-host-tools/haven-logscan"
  printf '#!/usr/bin/env bash\necho "{\\"frameworkVersion\\":\\"${FAKE_FLUTTER:-3.50.3}\\"}"\n' > "${bin}/flutter"
  chmod +x "${bin}/flutter"
  local env_sum apk_sum scanner_sum
  env_sum="$(jq -cS '.lanes[0].env' "${m0}" | sha256sum | cut -d' ' -f1)"
  apk_sum="$(sha256sum "${in}/android-apks-fx/a_test.apk" | cut -d' ' -f1)"
  scanner_sum="$(sha256sum "${in}/e2e-host-tools/haven-logscan" | cut -d' ' -f1)"
  write_info() { # write_info <jq mutation>
    jq -n --arg c "$(git -C "${root}" rev-parse HEAD)" --arg e "${env_sum}" --arg s "${apk_sum}" \
      '{schema:1, lane:"fx", commit:$c, env:{}, env_sha256:$e, flutter_version:"3.50.3",
        apks:[{name:"a_test", target:"integration_test/a_test.dart", sha256:$s}]}' \
      | jq "$1" > "${in}/android-apks-fx/build-info.json"
  }
  verify() { # verify [VAR=value...] — prepare's checks, with the stub flutter
    env PATH="${bin}:${PATH}" HAVEN_SCANNER_SHA256="${scanner_sum}" "$@" \
      HAVEN_LANE_REPO_ROOT="${root}" HAVEN_LANES_MANIFEST="${m0}" HAVEN_LANE_PINNED_FILE="${root}/scripts/ci/pins.sh" \
      HAVEN_LANE_STATE="${tmp}/state" HAVEN_LANE_APK_DIR="${tmp}/apks" \
      bash "${self}" __verify fx "${in}"
  }
  write_info .
  expect_rc 0 "inputs that match the row pass" -- verify
  [[ "$(run_fx "${m0}" flutter-version "${in}" fx 2>/dev/null)" == "HAVEN_FLUTTER_VERSION=3.50.3" ]] \
    && ok "flutter-version prints the build's version as a GITHUB_ENV line" || bad "flutter-version printed something else"
  while IFS='|' read -r label mutation; do
    write_info "${mutation}"
    expect_rc 2 "refused: ${label}" -- verify
  done <<'EOF'
APKs from another commit|.commit = "0000000000000000000000000000000000000000"
APKs built with another env|.env_sha256 = "00"
an APK digest that does not match|.apks[0].sha256 = "00"
an APK list other than the row's|.apks += [{name:"b_test", target:"integration_test/b_test.dart", sha256:"00"}]
another lane's build-info|.lane = "fy"
another schema|.schema = 2
EOF
  write_info .
  expect_rc 2 "refused: a scanner that does not match its job's digest" -- verify HAVEN_SCANNER_SHA256="$(printf '0%.0s' {1..64})"
  expect_rc 2 "refused: no scanner digest" -- verify HAVEN_SCANNER_SHA256=
  expect_rc 2 "refused: Flutter other than the build's" -- verify FAKE_FLUTTER=3.49.0
  mv "${in}/android-apks-fx/a_test.apk" "${tmp}/held.apk"
  expect_rc 2 "refused: a missing APK" -- verify
  mv "${tmp}/held.apk" "${in}/android-apks-fx/a_test.apk"
  mv "${in}/android-apks-fx/build-info.json" "${tmp}/held.json"
  expect_rc 2 "refused: no build-info.json" -- verify

  # 4. drive: the runner's exit code, its argv and env, under the row's
  # deadline.
  local out="${tmp}/runner" rc
  mkdir -p "${out}"
  for rc in 0 1 75; do
    rm -f "${out:?}"/*
    expect_rc "${rc}" "drive exits with the runner's code ${rc}" -- env FIXTURE_OUT="${out}" FIXTURE_RC="${rc}" \
      HAVEN_LANE_REPO_ROOT="${root}" HAVEN_LANES_MANIFEST="${m0}" HAVEN_LANE_PINNED_FILE="${root}/scripts/ci/pins.sh" \
      HAVEN_LANE_STATE="${tmp}/state" HAVEN_LANE_APK_DIR="${tmp}/apks" bash "${self}" drive fx
    [[ "$(cat "${tmp}/state/drive.rc" 2>/dev/null)" == "${rc}" ]] && ok "drive recorded rc ${rc}" || bad "drive did not record rc ${rc}"
  done
  [[ "$(cat "${out}"/argv.* 2>/dev/null)" == "${tmp}/apks/a_test.apk"$'\n'"plain" ]] \
    && ok "the {apk:…} placeholder resolves to the installed APK" || bad "the drive argv was $(cat "${out}"/argv.* 2>/dev/null | tr '\n' ' ')"
  [[ "$(cat "${out}"/env.* 2>/dev/null)" == "HAVEN_LIVE_SYNC=false HAVEN_LOGSCAN=true PROFILE=host" ]] \
    && ok "the row's env and the scan switch reach the runner" || bad "the runner saw $(cat "${out}"/env.* 2>/dev/null)"
  # 5. stage: closed-world, through a recording fake of the directory scan.
  stage_fixture() {
    rm -rf "${fxlogs:?}"
    mkdir -p "${fxlogs}/sub"
    printf 'line\n' > "${fxlogs}/drive.log"
    printf 'line\n' > "${fxlogs}/sub/logcat.log"
    printf 'marker\n' > "${fxlogs}/LEAK_DETECTED.txt"
    printf '{}\n' > "${fxlogs}/scan.ndjson"
    printf '{}\n' > "${fxlogs}/run.needles.json"
    printf '{}\n' > "${fxlogs}/run.needles.log"
    printf '{}\n' > "${fxlogs}/sub/wire.canaries.log"
    printf 'x' > "${fxlogs}/blob.bin"
  }
  staged() { (cd "${tmp}/state/out" 2>/dev/null && find . -type f | LC_ALL=C sort | tr '\n' ' '); }
  local row0
  row0="$(jq -c '.lanes[0]' "${m0}")"
  STATE="${tmp}/state"
  stage_scan() {
    echo "$@" > "${tmp}/stage-argv"
    [[ ! -e "${tmp}/state/out" ]] || echo present > "${tmp}/out-during-scan"
    [[ "${FAKE_STAGE:-}" != extra ]] || touch "$3/extra.bin"
    return "${FAKE_STAGE_RC:-0}"
  }
  # cmd_finish in a subshell, with the fakes above and the fixture manifest.
  finish_in_process() { ( REPO_ROOT="${root}" MANIFEST="${m0}" PINNED_IDS_FILE="${root}/scripts/ci/pins.sh"; cmd_finish fx ); }
  stage_fixture
  expect_rc 0 "stage: a clean scan stages" -- stage "${row0}" "${tmp}/state/out"
  local d0="./${fxlogs##*/}"
  [[ "$(staged)" == "${d0}/LEAK_DETECTED.txt ${d0}/drive.log ${d0}/sub/logcat.log " ]] \
    && ok "stage copies scanned captures and markers only, never a needle file" || bad "stage staged: $(staged)"
  # Compared through NEEDLE_DIR: check_wire_proxy_test_only.sh check 6 bars a
  # line that reads a file from naming the needle directory.
  [[ "$(cat "${tmp}/stage-argv")" == "host ${NEEDLE_DIR} ${tmp}/state/out.staging ${tmp}/state/stage.ndjson" ]] \
    && ok "stage scans the staged directory against the run's needles" || bad "stage scanned with: $(cat "${tmp}/stage-argv")"
  [[ ! -e "${tmp}/out-during-scan" && ! -e "${tmp}/state/out.staging" ]] \
    && ok "the upload directory does not exist until its scan has answered" || bad "the upload directory existed during the scan, or the staging copy outlived it"
  stage_fixture
  FAKE_STAGE_RC=1 expect_rc 1 "stage: a leak is red" -- stage "${row0}" "${tmp}/state/out"
  [[ "$(staged)" == "./LEAK_DETECTED.txt " ]] && ok "and empties the upload but for its marker" || bad "a leak left: $(staged)"
  stage_fixture
  FAKE_STAGE_RC=3 expect_rc 3 "stage: an unusable scan is red with its own code" -- stage "${row0}" "${tmp}/state/out"
  [[ "$(staged)" == *drive.log* ]] && ok "and keeps the captures for triage" || bad "an unusable scan dropped the captures"
  stage_fixture
  FAKE_STAGE=extra expect_rc 2 "stage: a file no scan covered empties the upload" -- stage "${row0}" "${tmp}/state/out"
  [[ ! -e "${tmp}/state/out" ]] && ok "and nothing is left to upload" || bad "the unscanned file's upload survived"

  # 5a. The same staging through the REAL gate and wrapper — the runners' own
  # logscan_gate_dir and scan-logs.sh — with only the binary the shared fake
  # (logscan-gate.sh LOGSCAN_FAKE_BIN, tied to the real binary's argv by
  # tooling/logscan/tests/cli_contract.rs). Each sink class reaches the scan
  # under its own name; a leak verdict empties the upload whichever file it
  # names, and an unusable one keeps its code. Its needle directory is the
  # fixture's, never the run's.
  stage_real() { # stage_real <scan rc>
    (
      # shellcheck source=tooling/e2e/ci/logscan-gate.sh
      source "${LANE_DIR}/logscan-gate.sh"
      stage_scan() { local p="$1"; shift 2; logscan_gate_dir "${p}" "${tmp}/needles" "$@"; }
      export HAVEN_LOGSCAN=true HAVEN_LOGSCAN_BIN="${LOGSCAN_FAKE_BIN}" FAKE_SCAN_ARGV="${tmp}/scan-argv" \
        FAKE_SCAN_RC="$1" GITHUB_RUN_ID= GITHUB_RUN_ATTEMPT=
      stage "${row0}" "${tmp}/state/out"
    )
  }
  real_fixture() {
    rm -rf "${fxlogs:?}" "${tmp:?}/needles" "${tmp:?}/scan-argv"
    mkdir -p "${fxlogs}" "${tmp}/needles"
    printf 'line\n' > "${fxlogs}/logcat.log"
    printf 'line\n' > "${fxlogs}/drive.log"
    printf 'line\n' > "${fxlogs}/strfry.log"
    printf 'line\n' > "${fxlogs}/diag.log"
  }
  local o="${tmp}/state/out.staging/${fxlogs##*/}" sealed
  sealed="${tmp}/needles/local-local.needles.json"
  real_fixture
  expect_rc 0 "stage through the real gate: a clean scan stages" -- stage_real 0
  [[ "$(cat "${tmp}/scan-argv" 2>/dev/null)" == "$(printf '%s\n' scan --manifest "${sealed}" \
       --sink "logcat=${o}/logcat.log" --sink "drive=${o}/drive.log" --sink "relay=${o}/strfry.log" \
       --sink "diag=${o}/diag.log" --report "${tmp}/state/stage.ndjson")" ]] \
    && ok "every sink class reaches the scan under its own name" || bad "the scan was asked: $(tr '\n' ' ' < "${tmp}/scan-argv" 2>/dev/null)"
  real_fixture
  expect_rc 1 "stage through the real gate: a leak is red" -- stage_real 1
  [[ "$(staged)" == "./LEAK_DETECTED.txt " ]] && ok "and the upload holds only the marker" || bad "a real-gate leak left: $(staged)"
  real_fixture
  expect_rc 3 "stage through the real gate: an unusable scan keeps its code" -- stage_real 3
  [[ "$(staged)" == *drive.log* ]] && ok "and keeps the captures for triage" || bad "an unusable real-gate scan dropped the captures"

  # 5b. capture_diag and finish: 1 is a leak and only a leak; a scan that
  # could not certify keeps its own code and leaves its own marker.
  diag_scan() { echo "$@" > "${tmp}/diag-argv"; return "${FAKE_DIAG_RC:-0}"; }
  local dr sr want marker
  while IFS='|' read -r dr sr want marker; do
    stage_fixture
    rm -f "${fxlogs:?}/LEAK_DETECTED.txt"
    echo 1 > "${tmp}/state/drive.rc"
    FAKE_DIAG_RC="${dr}" FAKE_STAGE_RC="${sr}" expect_rc "${want}" "finish: diagnostics scan ${dr}, staging scan ${sr} -> ${want}" \
      -- finish_in_process
    if [[ "${marker}" == - ]]; then
      [[ ! -e "${fxlogs}/DIAG_LEAK.txt" && ! -e "${fxlogs}/DIAG_UNSCANNABLE.txt" ]] && ok "and leaves no diagnostics marker" \
        || bad "a clean diagnostics scan left a marker"
    else
      [[ -s "${fxlogs}/${marker}" ]] && ok "and leaves ${marker}" || bad "diagnostics scan ${dr} left no ${marker}"
    fi
  done <<'EOF'
0|0|0|-
1|0|1|DIAG_LEAK.txt
3|0|3|DIAG_UNSCANNABLE.txt
2|0|2|DIAG_UNSCANNABLE.txt
4|0|4|DIAG_UNSCANNABLE.txt
0|3|3|-
3|1|1|DIAG_UNSCANNABLE.txt
EOF
  [[ "$(cat "${tmp}/diag-argv")" == "${fxlogs}/diag.log ${tmp}/state/diag.ndjson" ]] \
    && ok "the diagnostics are written as diag.log in the row's first log directory and scanned there" \
    || bad "the diagnostics scan was called with: $(cat "${tmp}/diag-argv")"
  stage_fixture
  echo 0 > "${tmp}/state/drive.rc"
  rm -f "${tmp:?}/diag-argv"
  expect_rc 0 "finish after a passed drive" -- finish_in_process
  [[ ! -e "${tmp}/diag-argv" ]] && ok "captures no diagnostics" || bad "a passed drive captured diagnostics"

  # 6. judge: pass only on a passed drive and a clean finish; the label is
  # closed and the record carries nothing else.
  local d f scan want class r
  while IFS='|' read -r d f scan want class; do
    rm -f "${tmp:?}/state/drive.rc" "${tmp:?}/state/finish.rc" "${tmp:?}/state/finish.scan"
    [[ "${d}" == - ]] || echo "${d}" > "${tmp}/state/drive.rc"
    [[ "${f}" == - ]] || echo "${f}" > "${tmp}/state/finish.rc"
    [[ "${scan}" == - ]] || echo "${scan}" > "${tmp}/state/finish.scan"
    expect_rc "${want}" "judge: drive ${d}, finish ${f}, scans '${scan}' -> ${class}" -- run_fx "${m0}" judge fx
    r="${d}"; [[ "${r}" != - ]] || r=-1
    [[ "$(jq -cS . "${tmp}/state/verdict.json")" == "$(jq -cnS --arg c "${class}" --argjson r "${r}" '{lane:"fx", class:$c, rc:$r}')" ]] \
      && ok "verdict.json says ${class} and nothing more" || bad "verdict.json: $(cat "${tmp}/state/verdict.json")"
  done <<'EOF'
0|0|0 0|0|pass
1|0|0 0|1|product
124|0|0 0|1|product
2|0|0 0|1|harness
75|0|0 0|1|infra
9|0|0 0|1|unproven
-|-|-|1|unproven
0|1|0 3|1|unproven
0|1|0 1|1|product
0|-|-|1|unproven
EOF

  if (( n != SELF_TEST_CASES )); then
    echo "  FAIL ran ${n} case(s), expected exactly ${SELF_TEST_CASES}; a case was added or removed without moving the pin"
    fails=$((fails + 1))
  fi
  echo "lane.sh --self-test: $((n - fails))/${n} passed"
  (( fails == 0 ))
}

if [[ "${1:-}" == "--self-test" ]]; then
  self_test
  exit $?
fi

case "${1:-}" in
  plan) shift; cmd_plan "$@" ;;
  build) shift; cmd_build "$@" ;;
  flutter-version) shift; cmd_flutter_version "$@" ;;
  prepare) shift; cmd_prepare "$@" ;;
  __verify) shift; require_valid; verify_inputs "$@" ;;
  drive) shift; cmd_drive "$@" ;;
  render) shift; require_valid; cmd_render "$@" ;;
  finish) shift; cmd_finish "$@" ;;
  judge) shift; cmd_judge "$@" ;;
  discard-needles) shift; cmd_discard_needles ;;
  teardown) shift; cmd_teardown "$@" ;;
  *) die "usage: lane.sh plan|build|flutter-version|prepare|drive|render|finish|judge|discard-needles|teardown|--self-test" ;;
esac
