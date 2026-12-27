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
#   plan [nightly | <id>]         validate the manifest; print the lane and
#                                 build-shard matrices for $GITHUB_OUTPUT: of
#                                 every row, of the rows marked `nightly`, or of
#                                 one row. A selection no row answers to is an
#                                 error, never an empty matrix
#   build <out-dir> <id>...       (android-build) build each row's APKs and
#                                 write its build-info.json
#   flutter-version <in-dir> <id> print HAVEN_FLUTTER_VERSION=<v> from the
#                                 row's build-info.json, for $GITHUB_ENV
#   prepare <id> <in-dir>         verify the inputs (commit, env, APK and
#                                 tool digests, Flutter), install them,
#                                 pub get, rotate the needle directory, start
#                                 the row's relays
#   drive <id>                    (inside the emulator action) run the row's
#                                 runner under its deadline; exit with the
#                                 runner's own exit code
#   render <out-file>             the lane workflow with each row's values and
#                                 drive command written in, for the workflow
#                                 guards (scripts/ci/lib/lane_render.sh)
#   restore <id>                  undo what a runner killed at its cap may have
#                                 left behind (the row's `restore` names); for
#                                 a row behind the egress guard, its report,
#                                 whose code is this one's, then its removal;
#                                 for a row with the recorder, its stop
#   finish <id>                   the row's oracles over what the drive
#                                 recorded; diagnostics when the drive or an
#                                 oracle did not pass; the closed-world staging
#                                 of the upload; exit 1 on a leak or a
#                                 violation, a scan's or an oracle's own code
#                                 when it could not certify
#   judge <id>                    backstop: non-zero unless the drive, every
#                                 oracle the row lists and finish passed;
#                                 writes verdict.json
#   discard-needles               remove this run's needle files
#   teardown <id>                 stop the row's relays
#   --self-test                   hermetic: every subcommand against fixtures
#
# Exit codes: a subcommand's own failure is 1; misuse, a manifest that does
# not validate, or inputs that do not match what the row says are 2 (harness —
# never the runners' local-build fallback); `drive` exits with the runner's
# code.
#
# A row may list only what this file implements: its `infra`, `oracles`, `diag`,
# `restore` and `drive_env` names are closed lists below, and an instrument is
# listed together with the oracles that judge it (`validate`).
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

readonly KNOWN_INFRA="strfry strfry-r2 strfry-r2-nip77 strfry-gated profile-relays local-blossom blossom-fallback fault-relays wire-proxy egress-guard app-egress-gate"
# The oracles over the recorder's journal, which only a passed drive filled, and
# the recorder's own account of itself, which every outcome owes.
readonly WIRE_ORACLES="proxy-sidecar wire-journal wire-planes wire-correlation wire-canaries"
readonly KNOWN_ORACLES="egress-report ${WIRE_ORACLES} app-egress-verdict"
# The recording proxy: its routes (the app's ports, and the two relays behind
# them), and where it leaves what `finish` reads. Not readonly where the
# self-test points them at fixtures.
readonly WIRE_START="HAVEN_WIRE_PROXY_ROUTES='7788=ws://127.0.0.1:7777,7789=ws://127.0.0.1:7777,7790=ws://127.0.0.1:7778;gate-read=1059,7791=ws://127.0.0.1:7778,7792=ws://127.0.0.1:7777' bash tooling/e2e/ci/start-wire-proxy.sh"
readonly WIRE_STOP="bash tooling/e2e/ci/stop-wire-proxy.sh"
WIRE_RUN_DIR=/tmp
DRIVE_LOG=/tmp/flutter-drive.log
# start-local-blossom.sh's log for the port the profile lanes' primary serves.
BLOSSOM_LOG=/tmp/haven-local-blossom-3000.log
readonly KNOWN_DIAG="base clock device-clock services foreground-services appops location-provider location-permissions network relay-containers jobscheduler meminfo top"
readonly KNOWN_RESTORE="network"
# What a drive may be given beside its row's env: a runner's own switches, which
# no APK compiles in. A closed list, so that no row reaches the scan's, the
# relays' or the shell's variables.
readonly KNOWN_DRIVE_ENV="M7_REQUIRE_DECRYPT M7_EMULATOR_OPTIONS RESUME_EMULATOR_OPTIONS HAVEN_DRIVE_TIMEOUT HAVEN_RELAY_MGMT_LOG_DIR"
# What setup-network-guard.sh leaves in its EGRESS_DIR for the upload.
EGRESS_DIR=/tmp/haven-egress
readonly EGRESS_FILES="egress-raw.log egress-summary.txt"
# The host iptables chain a runner that cuts the network installs.
readonly OUTAGE_CHAIN=HAVEN_B9_OUTAGE
# The emulator options every lane shares; a row adds only `-memory`.
readonly EMULATOR_OPTIONS_BASE="-no-snapshot-save -no-window -gpu swiftshader_indirect -noaudio -no-boot-anim -camera-back none"
# step_cap = deadline + 1 (run-with-deadline's kill grace) + 7 (the emulator
# action's emulator-boot-timeout, 420 s) + 2 (the action's own setup and
# teardown, outside both) — the arithmetic every lane header did by hand.
readonly STEP_CAP_OVER_DEADLINE=10
# The sum of every capped step of the lane workflow but the drive; the
# self-test re-adds them from the workflow text, so the two cannot drift.
readonly TEMPLATE_FIXED_CAPS=69
readonly BUILD_INFO_SCHEMA=1
# What android-build.yml's Build step is capped at (the self-test ties the two)
# and what a shard can take of it: one cold build (the longest of 15 in runs
# 51817294543, 51691257989 and 51524942587), the first build of each further
# row, which keeps the Rust output only (75 s in run 51921336231, the only one
# yet, so twice that), a warm build for every further APK of a row (33-64 s) and
# build_apk_with_retry.sh's retry budget.
readonly BUILD_STEP_CAP_SECS=1800
readonly BUILD_COLD_SECS=684 BUILD_ROW_SECS=150 BUILD_WARM_SECS=64 BUILD_RETRY_SECS=180
# The bounds on the failure diagnostics' adb calls: each one, and all together.
# A wedged guest answers none, and `finish` must still reach its staging, or a
# red lane loses every capture. Not readonly: the self-test shortens them.
DIAG_CALL_SECS=30
DIAG_BUDGET_SECS=240
# Each oracle's bound, for the same reason: the four over the journal took 3 s
# together in run 51921336231.
ORACLE_SECS=20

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
  jq -r --arg wire "${WIRE_ORACLES}" '
    def err(id; msg): "\(id): \(msg)";
    def lists(list; name): (list // []) | index(name) != null;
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
        (if ($r.env | type) == "object" then
           ([$r.env | to_entries[] | select(.key | test("^HAVEN_E2E_RELAY(_[0-9]+)?$")) | .value]) as $relays
           | (if any($relays[]; tostring | test("^ws://(localhost|127\\.0\\.0\\.1|10\\.0\\.2\\.2):[0-9]{2,5}$") | not) then err($id; "a HAVEN_E2E_RELAY is not a loopback ws:// URL: no lane may reach a public relay") else empty end),
             (if ($relays | unique | length) != ($relays | length) then err($id; "two HAVEN_E2E_RELAYs are the same relay") else empty end),
             (if any($r.env[] | tostring | split(",")[] | select(contains("://")); test("^(ws|http)://(localhost|127\\.0\\.0\\.1|10\\.0\\.2\\.2):[0-9]{2,5}$") | not)
              then err($id; "an env URL is not a loopback one: no lane may reach a public host") else empty end)
         else empty end),
        (if ($r.apks | type) != "array" or ($r.apks | length) == 0 then err($id; "no apks")
         else
           ($r.apks[] | if (keys != ["target"]) or (.target | test("^integration_test/[A-Za-z0-9_/]+\\.dart$") | not) then err($id; "apk entry must be {target: integration_test/….dart}") else empty end),
           ([$r.apks[].target | split("/") | last] | group_by(.) | map(select(length > 1)) | .[] | err($id; "two targets named \(.[0])"))
         end),
        (if ($r.device | type) != "object" or ($r.device.api | type) != "number" or ($r.device.image | IN("google_apis", "default") | not)
            or (($r.device.memory_mb // 1) | type) != "number" or ($r.device | keys - ["api","image","memory_mb"] | length) > 0
         then err($id; "device must be {api, image: google_apis|default, memory_mb?}") else empty end),
        (if ($r.infra | type) != "array" then err($id; "infra must be an array") else empty end),
        (if ($r.drive | type) != "array" or ($r.drive | length) == 0 then err($id; "no drive")
         elif ($r.drive | length) > 1 and (($r.infra // []) | index("egress-guard") != null)
         then err($id; "a row behind the egress guard holds one invocation: the second would run though the guard had failed")
         else ($r.drive[] |
           (if (.argv | type) != "array" or (.argv | length) == 0 or (.argv[0] | test("^tooling/e2e/ci/run-[a-z0-9-]+\\.sh$") | not)
            then err($id; "a drive argv must start with tooling/e2e/ci/run-*.sh") else empty end),
           (if (keys - ["argv", "drive_env"] | length) > 0 then err($id; "a drive entry holds only argv and drive_env") else empty end),
           (if ((.drive_env // {}) | type) != "object" or any((.drive_env // {})[]; (type) != "string" or test("^[^\n\r]*$") == false)
            then err($id; "drive_env must map names to one-line strings") else empty end),
           (if (.argv | type) == "array" and any(.argv[]; (type) != "string" or test("^[A-Za-z0-9_./{}:=+,-]+$") | not)
            then err($id; "a drive argv word may hold only [A-Za-z0-9_./{}:=+,-]: the rendered command is read as written") else empty end))
         end),
        (if ($r.deadline_min | type) != "number" or $r.deadline_min < 1 or ($r.deadline_min | floor) != $r.deadline_min then err($id; "deadline_min must be a positive integer") else empty end),
        (if ($r.uncapped_min | type) != "number" or $r.uncapped_min <= 0 then err($id; "uncapped_min must be positive") else empty end),
        (if ($r.uncapped_measured | type) != "string" or ($r.uncapped_measured | test("^[0-9]+ runs[^,]*, worst [0-9]+") | not)
         then err($id; "uncapped_measured must say \"<n> runs, worst <run id>\": the C6 provenance of uncapped_min") else empty end),
        (if $r.logscan_profile != (if lists($r.infra; "wire-proxy") then "proxy" else "host" end)
         then err($id; "logscan_profile is proxy for a row with infra wire-proxy, whose channel the run declares its values over, and host for any other") else empty end),
        (if ($r.logs | type) != "array" or ($r.logs | length) == 0 or any($r.logs[]; test("^/tmp/[A-Za-z0-9._-]+$") | not) or ($r.logs[0] | endswith(".log"))
         then err($id; "logs must be /tmp/<dir>, where the diagnostics go, then further /tmp/<dir> or /tmp/<file>.log paths") else empty end),
        (if ($r.oracles | type) != "array" then err($id; "oracles must be an array")
         else
           (if lists($r.infra; "egress-guard") != lists($r.oracles; "egress-report")
            then err($id; "infra egress-guard and oracle egress-report go together: a capture nobody judges proves nothing") else empty end),
           (if any($wire | split(" ")[]; . as $o | lists($r.oracles; $o) != lists($r.infra; "wire-proxy"))
            then err($id; "infra wire-proxy and the oracles \($wire) go together, all of them: a journal nobody judges proves nothing") else empty end),
           (if lists($r.infra; "app-egress-gate") != lists($r.oracles; "app-egress-verdict")
            then err($id; "infra app-egress-gate and oracle app-egress-verdict go together: a count nobody judges proves nothing") else empty end),
           (if lists($r.infra; "app-egress-gate") and (lists($r.infra; "egress-guard") | not)
            then err($id; "infra app-egress-gate needs egress-guard: it is armed behind it, in the one command that installs both") else empty end)
         end),
        (if ($r | has("diag_on_pass")) and $r.diag_on_pass != true then err($id; "diag_on_pass is true or absent") else empty end),
        (if ($r.diag | type) != "array" then err($id; "diag must be an array") else empty end),
        (if ($r.restore | type) != "array" then err($id; "restore must be an array") else empty end),
        (if $r.caller != "e2e-android" then err($id; "caller must be e2e-android") else empty end),
        (if any($r.release_gate, $r.nightly; type != "boolean") then err($id; "release_gate and nightly must each be true or false") else empty end),
        (if ($r | keys - ["id","platform","why","env","apks","device","infra","drive","deadline_min","uncapped_min","uncapped_measured","logscan_profile","logs","oracles","diag","diag_on_pass","restore","caller","release_gate","nightly"] | length) > 0
         then err($id; "unknown field(s) \($r | keys - ["id","platform","why","env","apks","device","infra","drive","deadline_min","uncapped_min","uncapped_measured","logscan_profile","logs","oracles","diag","diag_on_pass","restore","caller","release_gate","nightly"] | join(","))") else empty end)
      )
    end
  ' "${MANIFEST}" || echo "manifest: does not parse as JSON"

  # What jq cannot see: names this file implements, files that exist, and that
  # the drives name exactly the row's own APKs, each after its own target where
  # a runner takes `<target>={apk:<name>}`.
  local id row name arg t
  while IFS= read -r id; do
    row="$(jq -c --arg id "${id}" '.lanes[] | select(.id == $id)' "${MANIFEST}")"
    while IFS= read -r name; do
      [[ " ${KNOWN_INFRA} " == *" ${name} "* ]] || echo "${id}: unknown infra '${name}'"
    done < <(jq -r '.infra[]?' <<<"${row}")
    while IFS= read -r name; do
      [[ " ${KNOWN_ORACLES} " == *" ${name} "* ]] || echo "${id}: unknown oracle '${name}'"
    done < <(jq -r '.oracles[]?' <<<"${row}")
    while IFS= read -r name; do
      [[ " ${KNOWN_DRIVE_ENV} " == *" ${name} "* ]] || echo "${id}: drive_env may not set '${name}'"
    done < <(jq -r '.drive[]?.drive_env? // {} | keys[]' <<<"${row}")
    while IFS= read -r name; do
      [[ " ${KNOWN_DIAG} " == *" ${name} "* ]] || echo "${id}: unknown diag slice '${name}'"
    done < <(jq -r '.diag[]?' <<<"${row}")
    while IFS= read -r name; do
      [[ " ${KNOWN_RESTORE} " == *" ${name} "* ]] || echo "${id}: unknown restore '${name}'"
    done < <(jq -r '.restore[]?' <<<"${row}")
    while IFS= read -r t; do
      [[ -f "${REPO_ROOT}/haven/${t}" ]] || echo "${id}: target haven/${t} does not exist"
    done < <(jq -r '.apks[]?.target // empty' <<<"${row}")
    while IFS= read -r arg; do
      if [[ ! -f "${REPO_ROOT}/${arg}" ]]; then
        echo "${id}: runner ${arg} does not exist"
      elif grep -qE '^[^#]*airplane-mode' "${REPO_ROOT}/${arg}" && ! jq -e '.restore | index("network")' <<<"${row}" >/dev/null; then
        echo "${id}: ${arg} cuts the network, so the row must list restore: network"
      fi
    done < <(jq -r '.drive[]?.argv[0]? // empty' <<<"${row}")
    jq -r --arg id "${id}" '
      ([.apks[]?.target?] | map(strings | {key: (split("/") | last | rtrimstr(".dart")), value: .}) | from_entries) as $own
      | [.drive[]?.argv[]? | strings] as $words
      | ($words[] | capture("(?<pre>.*)\\{apk:(?<n>[^}]*)\\}(?<post>.*)") | . as {$pre, $n, $post}
         | if ($own | has($n) | not) then "placeholder {apk:\($n)} names none of the row\u0027s APKs"
           elif $post != "" or ($pre != "" and $pre != $own[$n] + "=") then "{apk:\($n)} may stand alone or after \($own[$n])=" else empty end),
        ($own | keys[] | select(. as $n | any($words[]; endswith("{apk:\($n)}")) | not) | "the APK \(.) is built and no drive names it")
      | "\($id): \(.)"' <<<"${row}" || echo "${id}: its drives and APKs cannot be read"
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

has_infra() { jq -e --arg n "$2" '.infra | index($n) != null' <<<"$1" >/dev/null; }

# host_tools <row> — the host binaries its infra runs, `<name> <path>`: the job
# that tested them built them, and the scripts that run them look there.
host_tools() {
  local relay="${REPO_ROOT}/tooling/e2e/local-relay/target/release"
  ! has_infra "$1" fault-relays || echo "haven-fault-relay ${relay}/haven-fault-relay"
  ! has_infra "$1" wire-proxy || printf '%s\n' "haven-wire-proxy ${relay}/haven-wire-proxy" "haven-wire-planes ${relay}/haven-wire-planes"
  ! has_infra "$1" local-blossom || echo "haven-local-blossom ${REPO_ROOT}/tooling/e2e/local-blossom/target/release/haven-local-blossom"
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
  (( $# <= 1 )) || die "usage: plan [nightly | <id>]"
  require_valid
  # An empty matrix is undocumented in Actions, and an empty argument is a
  # caller that lost its own: both are refused rather than read as "every row".
  local rows
  rows="$(jq -c --argjson all "$(( $# == 0 ))" --arg only "${1:-}" \
    '[.lanes[] | select($all == 1 or (if $only == "nightly" then .nightly else .id == $only end))]' "${MANIFEST}")"
  [[ "${rows}" != '[]' ]] || die "no row answers to the selection '${1:-}': nightly, or one lane id"
  # Build shards. One holds rows of one receive path only: no define is read
  # back from an APK, and a lane whose APK kept another row's HAVEN_LIVE_SYNC
  # would still run, proving the other path. The rows go in by env, so that
  # those which share an APK meet, each into the open shard while the worst case
  # stays under the Build step's cap and into a new one when it would not. Each
  # lane carries its shard: it downloads that shard's APKs and nothing else.
  local assign refused
  assign="$(jq -c --argjson cap "${BUILD_STEP_CAP_SECS}" --argjson cold "${BUILD_COLD_SECS}" \
    --argjson next "${BUILD_ROW_SECS}" --argjson warm "${BUILD_WARM_SECS}" --argjson retry "${BUILD_RETRY_SECS}" '
    def add_row($r):
      ([$r.apks[] | [$r.env, ($r.infra | index("wire-proxy") != null), .target]] - .built) as $new | ($new | length) as $n
      | .secs += (if $n == 0 then 0 else (if .built == [] then $cold else $next end) + ($n - 1) * $warm end)
      | .built += $new | .ids += [$r.id];
    {ids: [], built: [], secs: $retry} as $empty
    | [group_by(.env.HAVEN_LIVE_SYNC)[]
       | (reduce sort_by(.env, .id)[] as $r ([];
            ((last // $empty) | add_row($r)) as $on
            | if length > 0 and $on.secs <= $cap then .[-1] = $on else . + [$empty | add_row($r)] end))[]]
    | to_entries | map({shard: (.key + 1 | tostring), ids: .value.ids, apks: (.value.built | length), secs: .value.secs})
  ' <<<"${rows}")" || die "the build shards cannot be planned"
  # What one row alone takes past the cap is refused here, not by a CI timeout.
  refused="$(jq -r --argjson cap "${BUILD_STEP_CAP_SECS}" '.[] | select(.secs > $cap)
    | "build shard \(.shard) (\(.ids | join(" "))): \(.apks) APK(s) can take \(.secs) s, over the \($cap / 60) min cap of android-build.yml\u0027s Build step (BUILD_STEP_CAP_SECS)"' <<<"${assign}")"
  [[ -z "${refused}" ]] || die "${refused}"
  local id row lanes='[]' entry
  while IFS= read -r id; do
    row="$(row_of "${id}")"
    entry="$(jq -cn --arg id "${id}" --argjson api "$(jq '.device.api' <<<"${row}")" \
      --arg image "$(jq -r '.device.image' <<<"${row}")" \
      --arg opts "$(emulator_options_of "${row}")" \
      --argjson step "$(step_cap_of "${row}")" --argjson job "$(job_cap_of "${row}")" \
      --arg shard "$(jq -r --arg id "${id}" '.[] | select(.ids | index($id)) | .shard' <<<"${assign}")" \
      '{id: $id, api: $api, image: $image, emulator_options: $opts, step_cap: $step, job_cap: $job, shard: $shard}')"
    lanes="$(jq -c --argjson e "${entry}" '. + [$e]' <<<"${lanes}")"
  done < <(jq -r '.[].id' <<<"${rows}")
  echo "android=${lanes}"
  echo "build_shards=$(jq -c 'map({shard, lanes: (.ids | join(" "))})' <<<"${assign}")"
}

# build_row <row> <target>... — those targets through the lanes' one builder,
# the row's env as their defines: the builder bakes the relay and the receive
# path itself, and every other key goes to it as a define of the same name. A
# row with the recorder also gets the run's sentinel, which the app sends last
# and every wire oracle anchors its read on.
build_row() {
  local -a targets=("${@:2}") defines=()
  mapfile -t defines < <(jq -r '.env | to_entries[] | select(.key | IN("HAVEN_E2E_RELAY", "HAVEN_LIVE_SYNC") | not)
    | "--dart-define=\(.key)=\(.value)"' <<<"$1")
  ! has_infra "$1" wire-proxy || defines+=( --dart-define=HAVEN_WIRE_SENTINEL="${HAVEN_WIRE_SENTINEL}" )
  (
    while IFS=$'\t' read -r k v; do export "${k}=${v}"; done < <(jq -r '.env | to_entries[] | "\(.key)\t\(.value)"' <<<"$1")
    cd "${REPO_ROOT}/haven"
    bash ../tooling/e2e/ci/build-integration-apks.sh ${defines[@]+"${defines[@]}"} "${targets[@]}"
  )
}

cmd_build() {
  (( $# >= 2 )) || die "usage: build <out-dir> <id>..."
  local out="$1" id row t name dest env_sum defines_sum commit flutter_version HAVEN_WIRE_SENTINEL
  # <env digest>[ wire] <target> -> the APK this call built for it.
  local -A built=()
  local -a targets=()
  shift
  require_valid
  commit="$(git -C "${REPO_ROOT}" rev-parse HEAD)"
  flutter_version="$(flutter --version --machine | jq -r '.frameworkVersion')"
  [[ "${flutter_version}" =~ ^[0-9]+\.[0-9]+\.[0-9]+ ]] || die "could not read the Flutter version"
  HAVEN_WIRE_SENTINEL="HAVEN_WIRE_SENTINEL:$(openssl rand -hex 16)"
  for id in "$@"; do
    row="$(row_of "${id}")"
    env_sum="$(env_sha256 "${row}")"
    defines_sum="${env_sum}"
    ! has_infra "${row}" wire-proxy || defines_sum+=" wire"
    # A target an earlier row built under this env is copied, not built again.
    targets=()
    while IFS= read -r t; do
      [[ -n "${built["${defines_sum} ${t}"]:-}" ]] || targets+=("${t}")
    done < <(jq -r '.apks[].target' <<<"${row}")
    if (( ${#targets[@]} > 0 )); then
      # No define of the previous row may survive into this one's APKs, so what
      # Gradle and Flutter kept of its Dart build goes: also between rows of one
      # env, since the builder gives a target a define of its own that no row's
      # env shows. cargokit's Rust target (haven/build/rust_lib_haven) stays: no
      # define reaches it, and it is the expensive half.
      (( ${#built[@]} == 0 )) || rm -rf "${REPO_ROOT:?}/haven/build/app" "${REPO_ROOT:?}/haven/.dart_tool/flutter_build"
      build_row "${row}" "${targets[@]}"
    fi
    dest="${out}/android-apks-${id}"
    mkdir -p "${dest}"
    local apks='[]'
    while IFS= read -r t; do
      name="$(apk_name "${t}")"
      cp "${built["${defines_sum} ${t}"]:-${APK_DIR}/${name}.apk}" "${dest}/${name}.apk"
      built["${defines_sum} ${t}"]="${dest}/${name}.apk"
      apks="$(jq -c --arg n "${name}" --arg t "${t}" --arg s "$(sha256_of "${dest}/${name}.apk")" \
        '. + [{name: $n, target: $t, sha256: $s}]' <<<"${apks}")"
    done < <(jq -r '.apks[].target' <<<"${row}")
    jq -n --argjson schema "${BUILD_INFO_SCHEMA}" --arg lane "${id}" --arg commit "${commit}" \
      --argjson env "$(jq -c '.env' <<<"${row}")" --arg env_sha256 "${env_sum}" \
      --arg flutter "${flutter_version}" --argjson apks "${apks}" \
      --arg sentinel "$([[ "${defines_sum}" != *wire ]] || echo "${HAVEN_WIRE_SENTINEL}")" \
      '{schema: $schema, lane: $lane, commit: $commit, env: $env, env_sha256: $env_sha256,
        flutter_version: $flutter, apks: $apks} + (if $sentinel == "" then {} else {wire_sentinel: $sentinel} end)' > "${dest}/build-info.json"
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

# verify_tool <what> <file> <digest> — a host binary against the digest the job
# that built and tested it published as its output, outside the artifact.
verify_tool() {
  [[ "$3" =~ ^[0-9a-f]{64}$ ]] || die "no digest for $1: its job published none"
  [[ -f "$2" ]] || die "$1 is missing from the lane's inputs"
  [[ "$(sha256_of "$2")" == "$3" ]] || die "$1 does not match the digest its job published"
}

# verify_inputs <id> <in-dir> — everything prepare checks before it installs
# anything; separate so the self-test can drive it without a device.
verify_inputs() {
  local id="$1" in="$2" row info name want got sum path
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
  verify_tool "the scanner" "${in}/e2e-host-tools/haven-logscan" "${HAVEN_SCANNER_SHA256:-}"
  while read -r name path; do
    verify_tool "${name}" "${in}/e2e-host-tools/${name}" "$(tr ' ' '\n' <<<"${HAVEN_E2E_TOOLS_SHA256:-}" | sed -n "s/^${name}=//p")"
  done < <(host_tools "${row}")
  # Without the sentinel the APKs hold, every wire oracle would anchor on
  # nothing.
  if has_infra "${row}" wire-proxy; then
    [[ "$(jq -r '.wire_sentinel // ""' "${info}")" =~ ^HAVEN_WIRE_SENTINEL:[0-9a-f]{32}$ ]] || die "build-info.json carries no wire sentinel"
  fi
  local fv
  fv="$(flutter --version --machine | jq -r '.frameworkVersion')"
  [[ "${fv}" == "$(jq -r '.flutter_version' "${info}")" ]] || die "Flutter ${fv} drives, but the APKs were built with another"
}

start_infra() {
  local name
  for name in "$@"; do
    case "${name}" in
      strfry) bash "${LANE_DIR}/start-strfry.sh" ;;
      strfry-r2) STRFRY_CONTAINER=strfry2 STRFRY_PORT=7778 STRFRY_DATA_DIR=/tmp/strfry2-data bash "${LANE_DIR}/start-strfry.sh" ;;
      strfry-r2-nip77)
        STRFRY_CONFIG=strfry-negentropy.conf STRFRY_CONTAINER=strfry2 STRFRY_PORT=7778 STRFRY_DATA_DIR=/tmp/strfry2-data \
          bash "${LANE_DIR}/start-strfry.sh" ;;
      # The gated inbox relay's store; the recorder plays the gate before it.
      strfry-gated) STRFRY_CONTAINER=strfry-gated STRFRY_PORT=7778 STRFRY_DATA_DIR=/tmp/strfry-gated-data bash "${LANE_DIR}/start-strfry.sh" ;;
      profile-relays) bash "${LANE_DIR}/start-profile-relays.sh" docker 7778 7779 7780 ;;
      local-blossom) HAVEN_E2E_PREBUILT=1 bash "${LANE_DIR}/start-local-blossom.sh" 3000 --profile primal --cdn-port 3001 --control ;;
      blossom-fallback) BLOSSOM_PORT=3002 bash "${LANE_DIR}/start-blossom.sh" ;;
      wire-proxy) (cd "${LANE_DIR}/../../.." && HAVEN_E2E_PREBUILT=1 bash -c "${WIRE_START}") ;;
      # The runner starts them afresh for every target, from the binary
      # `prepare` installs, and fails a target whose relays did not all start.
      fault-relays) ;;
      # Installed by the drive's own command: the guard drops the host's
      # outbound 80/443, which the steps between this one and the drive still
      # need, and the gate needs the guest.
      egress-guard | app-egress-gate) ;;
      *) die "unknown infra '${name}'" ;;
    esac
  done
}

# record_wire <build-info.json> — what every later step reads the recorder's run
# by: the sentinel in the APKs, and the journal the proxy claimed, whose claim
# goes when it stops.
record_wire() {
  local journal
  journal="$(head -n 1 "${WIRE_RUN_DIR}/haven-wire-proxy.journalpath" 2>/dev/null || true)"
  [[ -n "${journal}" ]] || die "the wire proxy started but claimed no journal path: every wire oracle would read a file nobody wrote"
  echo "${journal}" > "${STATE}/wire.journal"
  jq -r '.wire_sentinel' "$1" > "${STATE}/wire.sentinel"
}

cmd_prepare() {
  (( $# == 2 )) || die "usage: prepare <id> <in-dir>"
  local id="$1" in="$2" row name path
  require_valid
  row="$(row_of "${id}")"
  verify_inputs "${id}" "${in}"
  [[ ! -e "${SCANNER_PATH}" ]] || die "a scanner is already at ${SCANNER_PATH}: prepare is its one writer"
  mkdir -p "$(dirname "${SCANNER_PATH}")" "${APK_DIR}" "${STATE}"
  install -m 0755 "${in}/e2e-host-tools/haven-logscan" "${SCANNER_PATH}"
  while read -r name path; do
    mkdir -p "$(dirname "${path}")"
    install -m 0755 "${in}/e2e-host-tools/${name}" "${path}"
  done < <(host_tools "${row}")
  while IFS= read -r name; do
    cp "${in}/android-apks-${id}/${name}.apk" "${APK_DIR}/${name}.apk"
  done < <(jq -r '.apks[].name' "$(build_info_of "${in}" "${id}")")
  (cd "${REPO_ROOT}/haven" && bash ../scripts/ci/retry_on_network_failure.sh -- flutter pub get)
  bash "${LANE_DIR}/rotate-needle-dir.sh"
  local -a infra=()
  mapfile -t infra < <(jq -r '.infra[]' <<<"${row}")
  start_infra ${infra[@]+"${infra[@]}"}
  ! has_infra "${row}" wire-proxy || record_wire "$(build_info_of "${in}" "${id}")"
}

export_row_env() {
  local k v
  while IFS=$'\t' read -r k v; do export "${k}=${v}"; done < <(jq -r '.env | to_entries[] | "\(.key)\t\(.value)"' <<<"$1")
  export HAVEN_LOGSCAN=true
  HAVEN_LOGSCAN_PROFILE="$(jq -r '.logscan_profile' <<<"$1")"
  export HAVEN_LOGSCAN_PROFILE
  # The runner's log gate and the staging's exempt the recorder's upstreams by
  # these names, and the oracles' commands name all four.
  has_infra "$1" wire-proxy || return 0
  WIRE_JOURNAL="$(cat "${STATE}/wire.journal" 2>/dev/null || true)"
  HAVEN_WIRE_SENTINEL="$(cat "${STATE}/wire.sentinel" 2>/dev/null || true)"
  export WIRE_JOURNAL HAVEN_WIRE_SENTINEL WIRE_UPSTREAM=ws://127.0.0.1:7777 WIRE_GATED_UPSTREAM=ws://127.0.0.1:7778
}

# drive_words <row> — the drive step's command, one word per line: what
# `drive` runs and what `render` writes into the step's `script:`, so the
# command a guard reads is the command that runs. The APK placeholders
# resolve to the directory `prepare` installs them in. Behind the egress guard
# the runner starts only once the guard has installed and proved it can see,
# inside the same deadline; behind the app's own egress gate too, once its
# counters are armed in the guest, and they are read back after it, while the
# emulator is up, whatever it ended on: `collect` exits with the runner's code.
# Several invocations share that deadline: each runs
# whatever the one before it ended on, with its own drive_env, and the drive
# fails if any did.
drive_words() {
  local row="$1" i n k v invocation script="" verdict=""
  local -a cmd=()
  n="$(jq '.drive | length' <<<"${row}")"
  for (( i = 0; i < n; i++ )); do
    mapfile -t cmd < <(jq -r --argjson i "${i}" --arg dir "${APK_DIR}" \
      '"bash", (.drive[$i].argv[] | gsub("\\{apk:(?<n>[A-Za-z0-9_]+)\\}"; "\($dir)/\(.n).apk"))' <<<"${row}")
    invocation="$(printf '%q ' "${cmd[@]}")"
    (( n > 1 )) || break
    while IFS=$'\t' read -r k v; do invocation="${k}=$(printf '%q' "${v}") ${invocation}"; done < <(drive_env_of "${row}" "${i}" | tac)
    script+="${invocation% }; r$(( i + 1 ))=\$?; "
    verdict+="${verdict:+ && }test \"\${r$(( i + 1 ))}\" = 0"
  done
  if (( n > 1 )); then
    cmd=(bash -c "${script}${verdict}")
  elif has_infra "${row}" egress-guard; then
    script="${invocation% }"
    ! has_infra "${row}" app-egress-gate \
      || script="bash tooling/e2e/ci/app-egress-gate.sh arm && ${script}; HAVEN_DRIVE_RC=\$? bash tooling/e2e/ci/app-egress-gate.sh collect"
    cmd=(bash -c "bash tooling/e2e/ci/setup-network-guard.sh install && ${script}")
  fi
  printf '%s\n' bash tooling/e2e/ci/run-with-deadline.sh "$(jq '.deadline_min' <<<"${row}")m" \
    "$(jq -r '.id' <<<"${row}") drive" -- "${cmd[@]}"
}

# drive_env_of <row> <n> — the n-th drive's own variables, as `KEY<tab>value`;
# `{emulator_options}` is what the action booted the row's emulator with, for a
# runner that boots it again.
drive_env_of() {
  jq -r --arg opts "$(emulator_options_of "$1")" --argjson i "$2" '.drive[$i].drive_env // {} | to_entries[]
    | "\(.key)\t\(if .value == "{emulator_options}" then $opts else .value end)"' <<<"$1"
}

# step_env_of <row> — what the drive step's `env:` holds of them: a single
# invocation's; several carry their own in the command.
step_env_of() { [[ "$(jq '.drive | length' <<<"$1")" != 1 ]] || drive_env_of "$1" 0; }

cmd_drive() {
  (( $# == 1 )) || die "usage: drive <id>"
  local id="$1" row rc=0 k v
  require_valid
  row="$(row_of "${id}")"
  mkdir -p "${STATE}"
  rm -f "${STATE}/drive.rc"
  local -a words=()
  mapfile -t words < <(drive_words "${row}")
  cd "${REPO_ROOT}"
  (
    export_row_env "${row}"
    while IFS=$'\t' read -r k v; do export "${k}=${v}"; done < <(step_env_of "${row}")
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
# derived caps and command meet the same rules a hand-written lane did. A row
# with the recorder also gets what `prepare`, `restore` and `finish` run for it
# written into their steps (`shown_lines`), which is how
# check_wire_oracle_lane_reachable.sh reads the wire chain.
readonly TEMPLATE_DRIVE='bash tooling/e2e/ci/lane.sh drive "${HAVEN_LANE}"'
shown_lines() { # shown_lines <row> <verb>
  local name
  has_infra "$1" wire-proxy || return 0
  case "$2" in
    prepare) echo "${WIRE_START}" ;;
    restore) echo "${WIRE_STOP}" ;;
    finish)
      echo 'HAVEN_WIRE_SENTINEL="$(cat "${RUNNER_TEMP}/lane/wire.sentinel")"'
      while IFS= read -r name; do [[ "${name}" == egress-report ]] || oracle_cmd "${name}"; done < <(jq -r '.oracles[]' <<<"$1") ;;
  esac | sed 's/^/          /'
}
cmd_render() {
  (( $# == 1 )) || die "usage: render <out-file>"
  local out="$1" plan lanes entry id row script w q env_lines drive_env_lines uncapped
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
        case "${w}" in *" && "*) q="'${w}'" ;; *" "*) q="\"${w}\"" ;; esac
        script+="${script:+ }${q}"
      done < <(drive_words "${row}")
      env_lines="$(jq -r '(.env + {HAVEN_LOGSCAN: "true", HAVEN_LOGSCAN_PROFILE: .logscan_profile}) | to_entries[] | "      \(.key): \(.value | tojson)"' <<<"${row}")"
      drive_env_lines="$(step_env_of "${row}" | jq -Rr 'split("\t") | "          \(.[0]): \(.[1] | tojson)"')"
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
        | SHOWN_prepare="$(shown_lines "${row}" prepare)" SHOWN_restore="$(shown_lines "${row}" restore)" SHOWN_finish="$(shown_lines "${row}" finish)" \
          awk -v env_lines="${env_lines}" -v uncapped="${uncapped}" \
            -v drive="      - name: Drive" -v drive_env_lines="${drive_env_lines}" '
            /^    timeout-minutes: [0-9]+$/ && !capped { print "    # job-uncapped-minutes: " uncapped; capped = 1 }
            /^        run: bash tooling\/e2e\/ci\/lane\.sh (prepare|restore|finish) / && ENVIRON["SHOWN_" $4] != "" {
              shown = ENVIRON["SHOWN_" $4]; sub(/run: /, "  "); print "        run: |\n" $0 "\n" shown; placed++; next }
            { print }
            /^    env:$/ && !envd { print env_lines; envd = 1 }
            /^      - / { in_drive = ($0 == drive) }
            /^        env:$/ && in_drive && drive_env_lines != "" { print drive_env_lines; drive_env_lines = "" }
            END { exit (drive_env_lines != "" || (ENVIRON["SHOWN_finish"] != "" && placed != 3)) }
          ' || die "the lane workflow's drive step has no env: to carry ${id}'s drive_env, or its prepare, restore and finish steps are not each one 'run: bash tooling/e2e/ci/lane.sh …' line"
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

# cmd_restore <id> — the belt for a runner whose own EXIT trap never ran (a
# step cap's SIGKILL): a guest left in airplane mode, or a host chain left
# rejecting the relay's port, would break what follows in the job and read as
# a product failure. Best effort: what is not there cannot be undone, and adb
# has no device once the emulator action has torn it down.
#
# Then the egress guard, for a row behind it: its report, which reads the rules'
# own counters and so comes before its removal, and whose code is this step's.
# Here and not in `finish`, which a cancelled job skips. Both are bounded so that
# a report that hangs cannot keep the guard up.
#
# Then the recorder: SIGTERM is what makes it flush its journal and print the
# summary `finish` reads, and a leaked one would hold its journal's claim.
cmd_restore() {
  (( $# == 1 )) || die "usage: restore <id>"
  local row name rc=0
  row="$(row_of "$1")"
  while IFS= read -r name; do
    case "${name}" in
      network)
        timeout 30 adb shell cmd connectivity airplane-mode disable </dev/null || true
        sudo iptables -D OUTPUT -j "${OUTAGE_CHAIN}" 2>/dev/null || true
        sudo iptables -F "${OUTAGE_CHAIN}" 2>/dev/null || true
        sudo iptables -X "${OUTAGE_CHAIN}" 2>/dev/null || true
        ;;
      *) die "unknown restore '${name}'" ;;
    esac
  done < <(jq -r '.restore[]' <<<"${row}")
  if has_infra "${row}" egress-guard; then
    mkdir -p "${STATE}"
    timeout -k 5 45 bash "${LANE_DIR}/setup-network-guard.sh" report </dev/null || rc=$?
    echo "${rc}" > "${STATE}/oracle.egress-report"
    timeout -k 5 45 bash "${LANE_DIR}/setup-network-guard.sh" teardown </dev/null || true
  fi
  ! has_infra "${row}" wire-proxy || (cd "${LANE_DIR}/../../.." && timeout -k 5 10 ${WIRE_STOP} </dev/null) || true
  return "${rc}"
}

# worse_rc <a> <b> — the graver of two oracle codes: a violation, then a journal
# that proved too little, then an instrument that could not see, then any other.
worse_rc() {
  local rc
  for rc in 1 4 3; do
    if [[ "$1" == "${rc}" || "$2" == "${rc}" ]]; then echo "${rc}"; return; fi
  done
  if [[ "$1" != 0 ]]; then echo "$1"; else echo "$2"; fi
}

# oracle_state <row> — 0 when every oracle the row lists recorded 0, else the
# gravest record, `none` standing for one that is missing.
oracle_state() {
  local name state=0
  while IFS= read -r name; do
    state="$(worse_rc "${state}" "$(cat "${STATE}/oracle.${name}" 2>/dev/null || echo none)")"
  done < <(jq -r '.oracles[]' <<<"$1")
  echo "${state}"
}

# oracle_cmd <name> — each oracle's command, the one text `finish` runs (with
# what only the run knows added, run_oracles) and `render` shows. One line each,
# since check_wire_oracle_lane_reachable.sh reads an invocation as a line.
#   wire-journal      C2-C4: the closed-world allow-list, the tags, the routing
#                     id. Two publishers and two connections are the floor of a
#                     run in which the app itself sent.
#   wire-planes       C8: every frame on a relay plane its route's roles allow.
#   wire-correlation  C5: what a pool operator can join. A kind's pool is the
#                     relays it may reach: a kind 445 never reaches the gated
#                     inbox store.
#   wire-canaries     C6: every value the run declared, in every encoding.
oracle_cmd() {
  local read='--journal "${WIRE_JOURNAL}" --sentinel "${HAVEN_WIRE_SENTINEL}"' kind
  case "$1" in
    proxy-sidecar) echo 'bash tooling/e2e/ci/check-proxy-sidecar-summary.sh /tmp/haven-wire-proxy.log' ;;
    wire-journal) echo "bash tooling/e2e/ci/check-wire-journal.sh ${read} --min-distinct-publishers 2 --min-distinct-conns 2" ;;
    wire-planes)
      echo "bash tooling/e2e/ci/check-wire-planes.sh ${read}" \
        "--plane inbox=127.0.0.1:7788 --plane keypackage=127.0.0.1:7788 --plane inbox=127.0.0.1:7790 --plane keypackage=127.0.0.1:7790" \
        "--plane inbox=127.0.0.1:7791 --plane keypackage=127.0.0.1:7791 --plane location=127.0.0.1:7789 --plane discovery=127.0.0.1:7792" ;;
    wire-correlation)
      echo "bash tooling/e2e/ci/check-wire-correlation.sh ${read}$(
        for kind in 0 5 445 1059 10002 10050 30443; do
          printf ' --pool "%s=${WIRE_UPSTREAM}%s"' "${kind}" "$([[ "${kind}" == 445 ]] || echo ',${WIRE_GATED_UPSTREAM}')"
        done)" ;;
    wire-canaries) echo 'dart tooling/e2e/ci/check-wire-canaries.dart --journal "${WIRE_JOURNAL}" --manifest /tmp/haven-soak/needles/*.canaries.json --sentinel "${HAVEN_WIRE_SENTINEL}"' ;;
    app-egress-verdict) echo 'bash tooling/e2e/ci/app-egress-gate.sh verdict' ;;
    *) die "unknown oracle '$1'" ;;
  esac
}

# oracle_verdict <label> <rc> — what an oracle's code means, as an annotation.
oracle_verdict() {
  case "$2" in
    0) echo "::notice::oracle $1: clean" ;;
    1) echo "::error::oracle $1: VIOLATION (rc=1) — a privacy finding." ;;
    2) echo "::error::oracle $1: USAGE (rc=2) — this lane invoked the oracle wrong; the wiring is broken, not the app." ;;
    3) echo "::error::oracle $1: UNUSABLE (rc=3) — the instrument or its inputs broke. This run proves NOTHING either way; do not read it as a pass." ;;
    4) echo "::error::oracle $1: META-FLOOR (rc=4) — the journal parsed but the scenario proved too little. Not a pass." ;;
    *) echo "::error::oracle $1: undocumented exit code $2 — the contract is a closed set {0,1,2,3,4}; treat the oracle itself as broken." ;;
  esac
}

# run_oracles <row> <drive rc> — the row's oracles but the egress report, which
# `restore` took. Each leaves its code as a record; the gravest is returned. The
# four over the journal judge a passed drive alone; a drive that did not pass
# leaves them no record, and is red by itself. What a channel that broke would
# have told an oracle (which connection is the harness's own, which MLS group ids
# must never show) makes that oracle's own verdict 3 at the least: the argument
# is never dropped quietly.
run_oracles() {
  local row="$1" name rc worst=0 conn announced sidecar id conn_rc=0 mls_rc=0
  local -a excl=() mls=() ids=() expect=() waiver=() more=()
  if has_infra "${row}" wire-proxy && [[ "$2" == 0 ]]; then
    # The connection the harness itself opened, whose probes are not Haven's
    # traffic: counted, they alone could meet the floors of a run in which the
    # app sent nothing.
    conn="$(LC_ALL=C grep -aoE 'wire-journal sentinel acked.*conn=[A-Za-z0-9_-]+' "${DRIVE_LOG}" 2>/dev/null | tail -n 1 | sed -E 's/.*conn=//' || true)"
    if [[ -n "${conn}" ]]; then excl=(--exclude-conn "${conn}")
    else
      conn_rc=3
      echo "::error::the harness's connection id is not in the drive log, so its own probes cannot be told from the app's traffic."
    fi
    # The MLS group ids the drive announced to the recorder, for the check that
    # none of them ever left the device (Security Rule 4), and how many it
    # announced, or a sidecar that lost some would still read clean.
    sidecar="$(head -n 1 "${WIRE_RUN_DIR}/haven-wire-proxy.mlsgroupidpath" 2>/dev/null || true)"
    mapfile -t ids < <(tr -d ' \t\r\v\f' 2>/dev/null < "${sidecar:-/nonexistent}" | grep -v '^$' || true)
    for id in ${ids[@]+"${ids[@]}"}; do mls+=(--mls-group-id "${id}"); done
    if (( ${#ids[@]} == 0 )); then
      mls_rc=3
      echo "::error::the recorder holds no announced MLS group id, so Security Rule 4 would be judged against an empty set."
    else
      echo "::notice::${#ids[@]} MLS group id(s) declared from the recorder's sidecar (values withheld)."
    fi
    announced="$(LC_ALL=C grep -aoE 'announced MLS group id #[0-9]+' "${DRIVE_LOG}" 2>/dev/null | sed -E 's/.*#//' | sort -n | tail -n 1 || true)"
    if [[ -n "${announced}" ]]; then expect=(--expect-mls-group-ids "${announced}")
    else
      mls_rc=3
      echo "::error::the drive log does not say how many MLS group ids were announced, so the recorder's set cannot be checked for completeness."
    fi
    [[ "${HAVEN_LIVE_SYNC}" == true ]] \
      || waiver=(--c51-precondition-not-asserted "on the poll path the app holds one circle at a time (each INV scenario starts from a wiped store); the two-circles-at-once scenarios (M11) are live-sync only")
  fi
  while IFS= read -r name; do
    [[ "${name}" != egress-report ]] || continue
    rm -f "${STATE}/oracle.${name}"
    [[ "${name}" != wire-* || "$2" == 0 ]] || continue
    rc=0
    more=()
    case "${name}" in
      wire-journal | wire-planes) more=(${excl[@]+"${excl[@]}"}) ;;
      wire-correlation) more=(${excl[@]+"${excl[@]}"} ${mls[@]+"${mls[@]}"} ${expect[@]+"${expect[@]}"} ${waiver[@]+"${waiver[@]}"}) ;;
    esac
    timeout -k 5 "${ORACLE_SECS}" bash -c "$(oracle_cmd "${name}")"' "$@"' _ ${more[@]+"${more[@]}"} </dev/null || rc=$?
    [[ "${name}" != wire-journal && "${name}" != wire-planes && "${name}" != wire-correlation ]] || rc="$(worse_rc "${rc}" "${conn_rc}")"
    [[ "${name}" != wire-correlation ]] || rc="$(worse_rc "${rc}" "${mls_rc}")"
    oracle_verdict "${name}" "${rc}"
    echo "${rc}" > "${STATE}/oracle.${name}"
    worst="$(worse_rc "${worst}" "${rc}")"
  done < <(jq -r '.oracles[]' <<<"${row}")
  return "${worst}"
}

# The diagnostic slices, the old lane steps' text verbatim. `base` is the
# shared head every Android lane wrote; the rest are one subject each.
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
      diag_adb devices -l || true
      ;;
    clock)
      echo
      echo "=== host vs device clock (the lane's own subject) ==="
      echo "host   $(date -u +%s)"
      echo "device $(diag_adb shell date -u +%s 2>/dev/null | tr -dc '0-9')"
      echo
      echo "=== automatic-time settings (must both read 0) ==="
      echo "auto_time      $(diag_adb shell settings get global auto_time 2>/dev/null | tr -d '\r')"
      echo "auto_time_zone $(diag_adb shell settings get global auto_time_zone 2>/dev/null | tr -d '\r')"
      ;;
    device-clock)
      echo
      echo "=== device clock / auto_time state ==="
      diag_adb shell date -u || true
      diag_adb shell settings get global auto_time || true
      diag_adb shell settings get global auto_time_zone || true
      ;;
    services)
      echo
      echo "=== running services (app slice) ==="
      diag_adb shell dumpsys activity services com.oblivioustech.haven || true
      ;;
    foreground-services)
      echo
      echo "=== dumpsys activity services (app slice) ==="
      diag_adb shell dumpsys activity services com.oblivioustech.haven | grep -E 'ServiceRecord|isForeground' || true
      ;;
    appops)
      echo
      echo "=== appops location slice ==="
      diag_adb shell cmd appops get com.oblivioustech.haven || true
      ;;
    location-provider)
      echo
      echo "=== location provider state ==="
      diag_adb shell cmd location is-location-enabled || true
      ;;
    location-permissions)
      echo
      echo "=== location permission state ==="
      diag_adb shell dumpsys package com.oblivioustech.haven \
        | grep -E 'ACCESS_(FINE|COARSE|BACKGROUND)_LOCATION' || true
      ;;
    network)
      echo
      echo "=== airplane mode ==="
      diag_adb shell settings get global airplane_mode_on || true
      echo
      echo "=== active default network ==="
      diag_adb shell dumpsys connectivity 2>/dev/null | head -30 || true
      echo
      echo "=== host iptables OUTPUT ==="
      sudo iptables -L OUTPUT -n -v --line-numbers || true
      ;;
    relay-containers)
      echo
      echo "=== relay containers ==="
      timeout 30 docker ps -a --filter name=strfry || true
      ;;
    jobscheduler)
      echo
      echo "=== dumpsys jobscheduler (app slice) ==="
      diag_adb shell dumpsys jobscheduler | grep -A3 com.oblivioustech.haven || true
      ;;
    meminfo)
      echo
      echo "=== adb shell dumpsys meminfo com.oblivioustech.haven ==="
      diag_adb shell dumpsys meminfo com.oblivioustech.haven || true
      ;;
    top)
      echo
      echo "=== top (1 sample) ==="
      top -bn1 | head -40 || true
      ;;
    *) die "unknown diag slice '$1'" ;;
  esac
}

# diag_adb <args...> — the diagnostics' only way to the device: bounded by
# DIAG_CALL_SECS and by what is left of the diagnostics' budget, and a call
# that did not answer is recorded in a file, since a slice may filter or
# discard its output.
diag_adb() {
  local left=$(( DIAG_DEADLINE - SECONDS )) rc=0
  (( left < DIAG_CALL_SECS )) || left="${DIAG_CALL_SECS}"
  # `adb shell` reads stdin, which in diag_text is the list of slices to come.
  if (( left > 0 )); then timeout -k 5 "${left}" adb "$@" </dev/null || rc=$?; else rc=124; fi
  (( rc != 124 && rc != 137 )) || echo "no answer in time: adb $*" >> "${STATE}/diag.timeouts"
  return "${rc}"
}

# diag_text <row> <adb state> <device state> — the row's slices, in its order.
diag_text() {
  local slice
  while IFS= read -r slice; do diag_slice "${slice}" "$2" "$3"; done < <(jq -r '.diag[]' <<<"$1")
}

# capture_diag <row> — the old `if: failure()` diagnostics step: written as
# `diag.log` into the row's first log directory (`.log`, so the staging scan
# below walks it too) and scanned at once, a leak withholding it.
capture_diag() {
  local row="$1" dir sdk adb_state=absent device_state=none devices="" rc=0
  dir="$(jq -r '.logs[0]' <<<"${row}")"
  mkdir -p "${dir}" "${STATE}"
  rm -f "${STATE}/diag.timeouts"
  DIAG_DEADLINE=$(( SECONDS + DIAG_BUDGET_SECS ))
  # `adb` reaches PATH only through the emulator action; when it never ran,
  # resolve it from the SDK and say in fixed words which case this is.
  sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
  if [[ -n "${sdk}" ]]; then PATH="${sdk}/platform-tools:${PATH}"; fi
  if command -v adb >/dev/null 2>&1; then adb_state=resolved; fi
  if [[ "${adb_state}" == resolved ]]; then
    diag_adb reconnect offline >/dev/null 2>&1 || true
    devices="$(diag_adb devices 2>/dev/null || true)"
  fi
  if grep -qE '^[^[:space:]]+[[:space:]]+[a-z]+$' <<<"${devices}"; then
    device_state=present
    diag_adb wait-for-device || true
  fi
  {
    diag_text "${row}" "${adb_state}" "${device_state}"
    if [[ -s "${STATE}/diag.timeouts" ]]; then
      echo
      echo "=== adb calls that did not answer ==="
      cat "${STATE}/diag.timeouts"
    fi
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

# The three scans, as functions only so the self-test can stand a recording
# fake in for them: the needle directory is a constant, which a hermetic test
# must not write.
diag_scan() {
  bash "${LANE_DIR}/scan-logs.sh" --manifest-dir "${NEEDLE_DIR}" --sink "diag=$1" --report "$2"
}
egress_scan() { bash "${LANE_DIR}/scan-logs-for-secrets.sh" "$@"; }
stage_scan() {
  # shellcheck source=tooling/e2e/ci/logscan-gate.sh
  source "${LANE_DIR}/logscan-gate.sh"
  # The runner sealed the run's needles already, unless the drive was killed
  # first; then they are sealed here, with the endpoints and floors it uses.
  local -a more=()
  mapfile -t more < <(logscan_android_seal_args "$1")
  RELAY_URL="${HAVEN_E2E_RELAY:-}" logscan_gate_dir "$@" ${more[@]+"${more[@]}"}
}

# collect_log <file> — a row's log that nothing of the drive wrote: a
# container's, or a server's. One that cannot be read leaves no file, which
# `stage` refuses.
collect_log() {
  local name="${1##*/}"
  case "${name}" in
    strfry.log | strfry-gated.log | strfry-profile-*.log) timeout 15 docker logs "${name%.log}" > "$1" 2>&1 || rm -f "$1" ;;
    # An HTTP server's log of its client: digests, the uploader's key, its auth
    # events. It is reduced to counts here and never becomes a file.
    blossom-summary.log)
      # shellcheck source=tooling/e2e/ci/logscan-gate.sh
      (source "${LANE_DIR}/logscan-gate.sh"; timeout 15 docker logs blossom 2>&1 | logscan_http_log_summary > "$1") || rm -f "$1" ;;
    blossom-primary.log) cp "${BLOSSOM_LOG}" "$1" 2>/dev/null || rm -f "$1" ;;
  esac
}

# The fixed-text markers a runner or the diagnostics leave in place of a
# withheld or uncertified log; nothing else that is not a scanned `.log` may
# be staged.
readonly STAGE_MARKERS="LEAK_DETECTED.txt DIAG_LEAK.txt DIAG_UNSCANNABLE.txt"

# stage_egress <out> — the egress guard's capture and its summary, staged on
# every outcome. They are packet headers off the runner's own interface, so what
# the identifier rules refuse, an address, is their whole content: the copies are
# scanned for key material alone, as the guard's report scans them, and none
# leaves unless they pass.
stage_egress() {
  local out="$1/haven-egress" f rc=0
  local -a staged=()
  for f in ${EGRESS_FILES}; do
    [[ -s "${EGRESS_DIR}/${f}" ]] || continue
    mkdir -p "${out}"
    cp "${EGRESS_DIR}/${f}" "${out}/${f}"
    staged+=("${out}/${f}")
  done
  (( ${#staged[@]} > 0 )) || return 0
  egress_scan "${staged[@]}" || rc=$?
  if (( rc != 0 )); then
    rm -rf "${out:?}"
    mkdir -p "${out}"
    echo "Egress capture withheld: it did not pass the key-material scan." > "${out}/LEAK_DETECTED.txt"
  fi
  return "${rc}"
}

# stage <row> <out> — the ONE writer of what a lane uploads (Appendix A.4).
# Closed-world: a file is copied only if it is a `*.log` or a marker. A `.log`
# the row names itself must be there and hold something: 3 when it does not, or
# when a copy fails. The
# copies are then scanned as a directory by the runners' own gate (same sink
# classes, the run's sealed manifest), and a leak empties the directory.
# Afterwards nothing may be in it that the scan did not see. The copies are
# made and scanned beside <out> and renamed to it only after the verdict, so a
# cancel or a cap mid-scan leaves nothing for the always() upload.
stage() {
  local row="$1" dest="$2" out="$2.staging" dir f base rel rc=0 egress_rc=0 missing=0
  rm -rf "${dest:?}" "${out:?}"
  mkdir -p "${out}"
  while IFS= read -r dir; do
    if [[ "${dir}" == *.log ]]; then
      if [[ -s "${dir}" ]]; then cp -p "${dir}" "${out}/${dir##*/}" || missing=3
      else
        missing=3
        note "a log this lane must have is absent or empty: ${dir##*/}"
      fi
      continue
    fi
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
        cp -p "${f}" "${out}/${dir##*/}/${rel}" || missing=3
      else
        note "not staged (not a scanned capture): ${rel}"
      fi
    done < <(find "${dir}" -type f -print0)
  done < <(jq -r '.logs[]' <<<"${row}")
  if [[ -n "$(find "${out}" -type f -name '*.log' -print -quit)" ]]; then
    stage_scan "$(jq -r '.logscan_profile' <<<"${row}")" "${NEEDLE_DIR}" "${out}" \
      "${STATE}/stage.ndjson" || rc=$?
  fi
  (( rc != 0 )) || rc="${missing}"
  if (( rc == 1 )); then
    rm -rf "${out:?}"
    mkdir -p "${out}"
    echo "Logs withheld: the log-privacy gate tripped on the staged upload." > "${out}/LEAK_DETECTED.txt"
  fi
  if has_infra "${row}" egress-guard; then
    stage_egress "${out}" || egress_rc=$?
    (( rc == 1 || egress_rc == 0 )) || rc="${egress_rc}"
  fi
  # The closed-world assertion, after everything above: a file the scan did
  # not walk is a broken stager, and the directory goes.
  while IFS= read -r -d '' f; do
    base="${f##*/}"
    if [[ "${base}" != *.log && " ${STAGE_MARKERS} " != *" ${base} "* && "${f}" != "${out}/haven-egress/egress-summary.txt" ]]; then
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
  local id="$1" row drive_rc=none oracle_rc=0 diag_rc=0 stage_rc=0 rc=0 f
  require_valid
  row="$(row_of "${id}")"
  mkdir -p "${STATE}"
  rm -f "${STATE}/finish.rc"
  [[ -f "${STATE}/drive.rc" ]] && drive_rc="$(cat "${STATE}/drive.rc")"
  cd "${REPO_ROOT}"
  export_row_env "${row}"
  run_oracles "${row}" "${drive_rc}" || oracle_rc=$?
  # What is red without its journal to look at: the redacted summary, counts and
  # kinds alone, into the row's directory.
  if has_infra "${row}" wire-proxy && [[ "${drive_rc}" != 0 || "$(oracle_state "${row}")" != 0 ]]; then
    f="$(jq -r '.logs[0]' <<<"${row}")"
    mkdir -p "${f}"
    timeout -k 5 "${ORACLE_SECS}" bash tooling/e2e/ci/summarize-wire-journal.sh "${WIRE_JOURNAL}" "${f}/wire-summary.log" || true
  fi
  while IFS= read -r f; do collect_log "${f}"; done < <(jq -r '.logs[] | select(endswith(".log"))' <<<"${row}")
  if [[ "${drive_rc}" != 0 || "$(oracle_state "${row}")" != 0 ]] || jq -e '.diag_on_pass == true' <<<"${row}" >/dev/null; then
    capture_diag "${row}" || diag_rc=$?
  fi
  stage "${row}" "${STATE}/out" || stage_rc=$?
  # 1 means a leak, or an oracle's violation, and nothing else
  # (check_diag_scan_exit_codes.sh's rule, kept here): a scan or an oracle that
  # could not certify keeps its own code.
  if (( diag_rc == 1 || stage_rc == 1 || oracle_rc == 1 )); then rc=1
  elif (( diag_rc != 0 )); then rc="${diag_rc}"
  elif (( stage_rc != 0 )); then rc="${stage_rc}"
  else rc="${oracle_rc}"; fi
  printf '%s %s\n' "${diag_rc}" "${stage_rc}" > "${STATE}/finish.scan"
  echo "${rc}" > "${STATE}/finish.rc"
  (( rc == 0 )) || note "finish: oracles rc ${oracle_rc}, diagnostics scan rc ${diag_rc}, staging scan rc ${stage_rc}"
  exit "${rc}"
}

# class_of <drive_rc> <diag_rc> <stage_rc> <oracle_state> — a label for the
# annotation and the metrics, never a decision: every non-pass is red whatever
# it says. An oracle's 1 is its violation, any other code an instrument that
# could not see.
class_of() {
  local d="$1" g="$2" s="$3" o="$4"
  if [[ "${g}" == 1 || "${s}" == 1 || "${o}" == 1 ]]; then echo product; return; fi
  case "${d}" in
    0) if [[ "${g}" == 0 && "${s}" == 0 && "${o}" == 0 ]]; then echo pass; else echo unproven; fi ;;
    1|124|137) echo product ;;
    2) echo harness ;;
    75) echo infra ;;
    *) echo unproven ;;
  esac
}

cmd_judge() {
  (( $# == 1 )) || die "usage: judge <id>"
  local id="$1" row drive_rc=none finish_rc=none diag_rc=none stage_rc=none oracle class
  row="$(row_of "${id}")"
  mkdir -p "${STATE}"
  [[ -f "${STATE}/drive.rc" ]] && drive_rc="$(cat "${STATE}/drive.rc")"
  [[ -f "${STATE}/finish.rc" ]] && finish_rc="$(cat "${STATE}/finish.rc")"
  [[ -f "${STATE}/finish.scan" ]] && read -r diag_rc stage_rc < "${STATE}/finish.scan"
  oracle="$(oracle_state "${row}")"
  class="$(class_of "${drive_rc}" "${diag_rc}" "${stage_rc}" "${oracle}")"
  [[ "${drive_rc}" =~ ^[0-9]+$ ]] || drive_rc=-1
  jq -n --arg lane "${id}" --arg class "${class}" --argjson rc "${drive_rc}" \
    '{lane: $lane, class: $class, rc: $rc}' > "${STATE}/verdict.json"
  if [[ "${drive_rc}" == 0 && "${finish_rc}" == 0 && "${class}" == pass ]]; then
    echo "lane ${id}: pass"
    return 0
  fi
  echo "::error::lane ${id}: ${class} (drive rc ${drive_rc}, oracles ${oracle}, finish rc ${finish_rc})"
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
      strfry-r2 | strfry-r2-nip77) STRFRY_CONTAINER=strfry2 STRFRY_DATA_DIR=/tmp/strfry2-data bash "${LANE_DIR}/stop-strfry.sh" || rc=$? ;;
      strfry-gated) STRFRY_CONTAINER=strfry-gated STRFRY_DATA_DIR=/tmp/strfry-gated-data bash "${LANE_DIR}/stop-strfry.sh" || rc=$? ;;
      profile-relays) bash "${LANE_DIR}/stop-profile-relays.sh" docker 7778 7779 7780 || rc=$? ;;
      local-blossom) bash "${LANE_DIR}/stop-local-blossom.sh" 3000 || rc=$? ;;
      blossom-fallback) bash "${LANE_DIR}/stop-blossom.sh" || rc=$? ;;
      # Whatever a killed runner's EXIT trap left.
      fault-relays) pkill -f -- '--haven-fault-relay-instance=' || true ;;
      # Removed or stopped by `restore`; the app's gate went with the guest.
      egress-guard | wire-proxy | app-egress-gate) ;;
      *) die "unknown infra '${name}'" ;;
    esac
  done < <(jq -r '.infra[]' <<<"${row}")
  return "${rc}"
}

# --self-test — every subcommand but the device's, against fixtures: the
# manifest rules (one mutation each), the input checks, the drive's exit code
# and argv, the closed-world staging and the verdict. The real manifest is
# planned too, and each row whose old workflow still runs is held to that file
# (compare_with_old); clock-skew's is deleted (parity shown,
# docs/CI_RESTRUCTURE_PLAN.md §8.4), so its caps, emulator options and drive
# command are pinned here as literals.
self_test() {
  local fails=0 n=0 frozen migrating
  # The migrating rows and their old workflows, from the guard that freezes
  # those files; COMPARED cases run for each.
  frozen="$(awk '/^readonly FROZEN="$/ { f = 1; next } f && /^"$/ { exit } f' "${REPO_ROOT}/scripts/ci/check_migrating_lanes_frozen.sh")"
  migrating="$(awk '$3 != "retired" && $3 != "new" { print $1 "\t" $2 }' <<<"${frozen}")"
  local -r COMPARED=11
  local -r SELF_TEST_CASES=$(( 291 + COMPARED * $(grep -c . <<<"${migrating}" || true) ))
  # Globals, not locals: the EXIT trap that removes them runs after this
  # function has returned. The staging rule wants the fixture's log directory
  # directly under /tmp.
  tmp="$(mktemp -d)"
  fxlogs="/tmp/lane-selftest-$$"
  trap 'rm -rf "${tmp:?}" "${fxlogs:?}" "${fxlogs:?}.log"' EXIT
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

  # Readers of a job's text, comments and blank lines dropped.
  job_text() { # job_text <file> <job>
    awk -v job="$2" '/^ *(#|$)/ { next } /^  [A-Za-z0-9_-]+:$/ { on = ($1 == job ":"); next } on' "$1"
  }
  step_text() { # step_text <job text> <regex> [<n>] — the n-th step that matches, the first by default
    awk -v re="$2" -v n="${3:-1}" '
      function flush() { if (step ~ re && ++seen == n) printf "%s", step; step = "" }
      /^    steps:$/ { on = 1; next }
      !on { next }
      /^      - / { flush() }
      { step = step $0 "\n" }
      END { flush() }' <<<"$1"
  }
  run_text() { # run_text <step text> — its run: command, dedented
    awk '/^        run: \|$/ { f = 1; next } /^        run: / { sub(/^ *run: /, ""); print; exit }
         f && /^ {0,8}[^ ]/ { exit } f { sub(/^          /, ""); print }' <<<"$1"
  }
  job_env() { # job_env <job text> — its `env:` as sorted KEY=value lines
    awk '/^    env:$/ { f = 1; next } f && /^ {0,4}[^ ]/ { exit } f' <<<"$1" \
      | sed -E 's/^ +([A-Z0-9_]+): "?([^"]*)"?$/\1=\2/' | LC_ALL=C sort
  }
  step_env() { # step_env <step text> — the same, of one step
    awk '/^        env:$/ { f = 1; next } f && /^ {0,8}[^ ]/ { exit } f' <<<"$1" \
      | sed -E 's/^ +([A-Z0-9_]+): "?([^"]*)"?$/\1=\2/'
  }
  drive_sees() { # drive_sees <job text> <step text> — both, `${{ env.X }}` resolved, the step's winning
    { job_env "$1"; step_env "$2"; } | awk '
        { k = substr($0, 1, index($0, "=") - 1); v = substr($0, index($0, "=") + 1)
          if (v ~ /^\$\{\{ env\.[A-Z0-9_]+ \}\}$/) v = env[substr(v, 9, length(v) - 11)]
          env[k] = v }
        END { for (k in env) print k "=" env[k] }' | LC_ALL=C sort
  }
  # A step's /tmp paths, moved into the fixture: what a real run left on this
  # machine is neither read nor removed.
  in_fixture() { sed "s|/tmp/haven-|${tmp}/run/haven-|g"; }
  run_steps() { # run_steps <job text> <regex> — runs each step that matches, among the stubs
    local n s d
    for n in {1..9}; do
      s="$(step_text "$1" "$2" "${n}")"
      [[ -n "${s}" ]] || return 0
      ( cd "${tmp}/tree"
        while IFS= read -r d; do export "${d?}"; done < <(step_env "${s}" | grep -v '_IMAGE=')
        PATH="${tmp}/stub:${PATH}" bash -c "$(run_text "${s}" | in_fixture)" 2>&1 </dev/null )
    done
  }
  emulator_inputs() { # emulator_inputs <step text> — the action's `with:`, one line per key, folds joined
    awk '/^        with:$/ { f = 1; next } !f { next } /^        [^ ]/ { exit }
         /^          [a-z-]+:/ { if (l != "") print l; sub(/^ +/, ""); sub(/: >-$/, ":"); l = $0; next }
         { sub(/^ +/, ""); l = l " " $0 } END { print l }' <<<"$1"
  }
  cap_of() { sed -n 's/^ *timeout-minutes: \([0-9]*\).*/\1/p' <<<"$1" | head -n 1; }

  # wire_runs <old|new> — every case, by the old steps or by run_oracles; reads
  # compare_with_old's locals.
  wire_runs() {
    local case codes rc d
    (( ${#judged[@]} )) || return 0
    if [[ "$1" == new ]]; then
      mkdir -p "${tmp}/belt-state"
      WIRE_RUN_DIR="${tmp}/run" STATE="${tmp}/belt-state"
      jq -n '{wire_sentinel: "the-sentinel"}' > "${tmp}/wire-info.json"
      record_wire "${tmp}/wire-info.json"
      export_row_env "${row}"
      env | grep -E '^WIRE_(JOURNAL|UPSTREAM|GATED_UPSTREAM)=' | LC_ALL=C sort
      DRIVE_LOG="${tmp}/run/flutter-drive.log"
      cd "${tmp}/tree"
    fi
    while IFS='|' read -r case codes; do
      echo "case ${case} ${codes}"
      printf '%s\n' 'x wire-journal sentinel acked as 1 conn=c-1' 'x wire-journal sentinel acked again conn=c-2' \
        'announced MLS group id #2' 'announced MLS group id #10' > "${tmp}/run/flutter-drive.log"
      printf 'aa\n b b \n\ncc\n' > "${tmp}/run/ids"
      echo "${tmp}/run/ids" > "${tmp}/run/haven-wire-proxy.mlsgroupidpath"
      case "${case}" in
        no-conn) sed -i '/conn=/d' "${tmp}/run/flutter-drive.log" ;;
        no-count) sed -i '/announced/d' "${tmp}/run/flutter-drive.log" ;;
        no-ids) echo > "${tmp}/run/ids" ;;
        no-claim) rm -f "${tmp}/run/haven-wire-proxy.mlsgroupidpath" ;;
        no-newline) printf 'aa\ndd' > "${tmp}/run/ids" ;;
      esac
      rc=0
      ( export PATH="${tmp}/stub:${PATH}" FAKE_ORACLES="${codes}"
        if [[ "$1" == new ]]; then run_oracles "${row}" 0; exit; fi
        cd "${tmp}/tree"
        export WIRE_SENTINEL=the-sentinel HAVEN_WIRE_PROXY_RUN_DIR="${tmp}/run"
        while IFS= read -r d; do export "${d?}"; done < "${tmp}/github-env"
        bash -c "$(run_text "$(step_text "${old}" 'check-proxy-sidecar-summary[.]sh')")"
        rc=0
        bash -c "$(run_text "$(step_text "${old}" 'name: Wire privacy oracles')" | sed "s|/tmp/flutter-drive[.]log|${tmp}/run/flutter-drive.log|g")" || rc=$?
        bash -c "$(run_text "$(step_text "${old}" 'app-egress-gate[.]sh verdict')")"
        exit "${rc}" ) > "${tmp}/run/out" 2>/dev/null || rc=$?
      grep '^called ' "${tmp}/run/out" || true
      echo "ends ${rc}"
    done <<'EOF'
healthy|
no-conn|
no-count|
no-ids|
no-claim|
no-newline|
violation|check-wire-planes.sh=1 check-wire-canaries.dart=4
floor|check-wire-correlation.sh=4 check-wire-journal.sh=3
unusable|check-wire-canaries.dart=3
other|check-wire-journal.sh=2
EOF
  }

  # compare_with_old <id> <old workflow> — a migrating row against the job it
  # must equal: the rendered lane job and lane.sh's own functions on one side,
  # the frozen file on the other. Commands are compared by running both under
  # stubs, so a rewording that changes nothing passes and a lost line does not.
  compare_with_old() {
    local id="$1" file="$2" row old new old_job old_step new_step got want d moved live defines inline
    row="$(row_of "${id}")"
    live="$(jq -r '.env.HAVEN_LIVE_SYNC' <<<"${row}")"
    # The old job is the one that calls the row's runner: a file may hold two.
    while IFS= read -r old_job; do
      old="$(job_text "${REPO_ROOT}/${file}" "${old_job}")"
      [[ "${old}" != *" $(jq -r '.drive[0].argv[0]' <<<"${row}") "* ]] || break
    done < <(sed -n '/^jobs:$/,$s/^  \([A-Za-z0-9_-]*\):$/\1/p' "${REPO_ROOT}/${file}")
    # A job that takes its receive path as an input, read as this row's.
    old="$(sed -E "s/\\$\{\{ inputs[.]live_sync \}\}/${live}/g
      s/\\$\{\{ inputs[.]live_sync && '?([^' ]*)'? \|\| '?([^' ]*)'? \}\}/\\$([[ "${live}" == true ]] && echo 1 || echo 2)/g" <<<"${old}")"
    new="$(job_text "${tmp}/rendered.yml" "lane-${id}")"
    # same <what> <old value> <new value>: equal, and the old one was readable.
    same() {
      if [[ -n "$2" && "$2" == "$3" ]]; then ok "${id}: $1: the old job's"
      else bad "${id}: $1: not what ${file} has"; diff <(echo "$2") <(echo "$3") | sed 's/^/       | /' || true; fi
    }
    old_step="$(step_text "${old}" 'uses: reactivecircus')"
    new_step="$(step_text "${new}" 'uses: reactivecircus')"
    # The template names the relay image for every drive; a runner that starts
    # no relay reads it nowhere, and its old step did not name it.
    # A variable the old command set inline counts as the step's, and so does
    # HAVEN_E2E_NO_BACKGROUND where only the old build had it: no runner reads
    # it, and `build_row` takes a define from nowhere but the row's env.
    defines="$(sed -nE 's/^ *--dart-define=(HAVEN_E2E_NO_BACKGROUND)=(true).*/\1: \2/p' <<<"${old}")"
    inline="$(sed -nE 's/^ *script: .* (&& |-- )(([A-Z0-9_]+=[^ ]+ )+)bash tooling.e2e.ci.run-.*/\2/p' <<<"${old_step}")"
    want="$({ drive_sees "${old}" "${old_step}"; tr ' ' '\n' <<<"${inline}"; sed 's/: /=/' <<<"${defines}"; } | grep . | LC_ALL=C sort -u)"
    got="$(drive_sees "${new}" "${new_step}" | grep -vE '^HAVEN_(LANE|SCANNER_SHA256|E2E_TOOLS_SHA256)=')"
    if [[ "${want}" != *STRFRY_IMAGE=* ]] && ! grep -v '>&2$' "${REPO_ROOT}/$(jq -r '.drive[0].argv[0]' <<<"${row}")" | grep -q '^[^#]*start-strfry'; then
      got="$(grep -v '^STRFRY_IMAGE=' <<<"${got}")"
    fi
    same "the environment the drive sees" "${want}" "${got}"
    # Told apart from the old text: the deadline's label, the directory the
    # APKs are read from, the names two invocations' codes are kept under, the
    # variables set inline (above), and the APK named after a target where the
    # old job had staged it as /tmp/scenario.apk, which is where the runner puts
    # the named one.
    want="$(emulator_inputs "${old_step}")"
    got="$(emulator_inputs "${new_step}")"
    [[ "${want}" == *-apks/* ]] || got="$(sed -E 's|(integration_test/[a-z0-9_/]+[.]dart)=/tmp/integration-apks/[a-z0-9_]+[.]apk|\1|g' <<<"${got}")"
    same "emulator options and drive command" \
      "$(sed -E "s/(run-with-deadline[.]sh [0-9]+m )\"[^\"]*\"/\1\"${id} drive\"/
          s/(&& )([A-Z0-9_]+=[^ ]+ )+(bash tooling.e2e.ci.run-)/\1\3/
          s|/tmp/relay-mgmt-apks/|/tmp/integration-apks/|g
          s/; customization=\\$\?;/; r1=\$?;/; s/; status=\\$\?;/; r2=\$?;/; s/\\$\{customization\}/\${r1}/; s/\\$\{status\}/\${r2}/" <<<"${want}")" \
      "${got}"
    # The job cap may fall below the old one only by what moved to other jobs,
    # the builds and their dependency set.
    moved=0
    while IFS= read -r d; do moved=$(( moved + $(cap_of "$(step_text "${old}" "name: ${d}")") )); done < <(
      sed -nE "s/^      - name: ((Build|Fetch this run's Gradle|Install this run's Gradle) .*)$/\1/p" <<<"${old}")
    if [[ "$(cap_of "${old_step}")" == "$(cap_of "${new_step}")" ]] && (( moved > 0 && $(cap_of "${new}") >= $(cap_of "${old}") - moved )); then
      ok "${id}: the drive cap is the old step's, the job cap no smaller but for the builds' own"
    else
      bad "${id}: caps $(cap_of "${new_step}")/$(cap_of "${new}") against ${file}'s $(cap_of "${old_step}")/$(cap_of "${old}"), ${moved} of it the builds'"
    fi
    same "uncapped minutes and their provenance" \
      "$(sed -n "/^  ${old_job}:\$/,/^    timeout-minutes/s/^ *# job-uncapped-minutes: //p" "${REPO_ROOT}/${file}")" \
      "$(sed -n "/^  lane-${id}:\$/,/^    timeout-minutes/s/^ *# job-uncapped-minutes: //p" "${tmp}/rendered.yml")"
    # `finish` writes the diagnostics, and the recorder's summary, into the
    # row's first log directory; a row that names its files has only them in it.
    # The APK is the build job's artifact, and the final attempt's slice is one
    # the old jobs scanned and did not upload. The old glob over the profile
    # relays' logs stands for one file per port it started them on.
    d="$(sed -nE 's/^ *run: .*start-profile-relays[.]sh docker ([0-9 ]+)$/\1/p' <<<"${old}")"
    same "what is uploaded" \
      "$(for d in 1 2 3; do step_text "${old}" 'uses: actions/upload-artifact' "${d}"; done | sed -nE 's|^ +(/tmp/[^ ]+)$|\1|p' | grep -vxE '/tmp/(diag[.]log|scenario[.]apk|wire-summary[.]log)' \
           | awk -v ports="${d}" '/[*]/ { n = split(ports, p, " "); for (i = 1; i <= n; i++) { f = $0; sub(/[*]/, p[i], f); print f } next } { print }' | LC_ALL=C sort)" \
      "$({ jq -r 'if any(.logs[]; endswith(".log")) then .logs[1:][] else .logs[] + "/" end' <<<"${row}" \
             | grep -vxF /tmp/flutter-drive.final-attempt.log
           ! has_infra "${row}" egress-guard || printf "${EGRESS_DIR}/%s\n" ${EGRESS_FILES}; } | LC_ALL=C sort)"

    # What reaches the one Gradle wrapper from the old build step and from
    # `lane.sh build`, the targets in their order. A define only the old builder
    # passed must be the Dart default it restates.
    local bt="${tmp}/build-${id}" missing
    local -a targets=()
    mkdir -p "${bt}/tooling/e2e/ci" "${bt}/scripts/ci" "${bt}/haven"
    touch "${bt}/haven/pubspec.yaml"
    while IFS= read -r d; do mkdir -p "${bt}/haven/$(dirname "${d}")"; cp "${REPO_ROOT}/haven/${d}" "${bt}/haven/${d}"; done \
      < <(jq -r '.apks[].target' <<<"${row}")
    for d in "${LANE_DIR}"/build-*.sh; do
      sed "s|/tmp/integration-apks|${bt}/out|; s|^readonly BUILD_WRAPPER=.*|readonly BUILD_WRAPPER=${bt}/wrapper|" "${d}" > "${bt}/tooling/e2e/ci/${d##*/}"
    done
    printf '%s\n' '#!/usr/bin/env bash' 'printf "%s\n" "$@" >> "${WRAPPER_ARGS}"' \
      'mkdir -p build/app/outputs/flutter-apk && echo apk > build/app/outputs/flutter-apk/app-debug.apk' \
      > "${bt}/wrapper"
    chmod +x "${bt}/wrapper"
    cp "${bt}/wrapper" "${bt}/scripts/ci/build_apk_with_retry.sh"
    ( cd "${bt}/haven"
      while IFS= read -r d; do export "${d?}"; done < <(job_env "${old}")
      WIRE_SENTINEL=the-sentinel WRAPPER_ARGS="${bt}/old" bash -c "$(run_text "$(step_text "${old}" '(build-[a-z0-9-]+-apks?|build_apk_with_retry)[.]sh')" | grep -v release-apk-build-outputs | sed "s|/tmp/relay-mgmt-apks|${bt}/out|g; s|/tmp/scenario[.]apk|${bt}/scenario.apk|g")"
    ) >"${bt}/log" 2>&1 || true
    mapfile -t targets < <(jq -r '.apks[].target' <<<"${row}")
    ( REPO_ROOT="${bt}" WRAPPER_ARGS="${bt}/new" HAVEN_WIRE_SENTINEL=the-sentinel; export WRAPPER_ARGS; build_row "${row}" "${targets[@]}" ) >>"${bt}/log" 2>&1 || true
    missing="$(LC_ALL=C comm -3 <(LC_ALL=C sort "${bt}/old") <(LC_ALL=C sort "${bt}/new") 2>&1 | while IFS= read -r d; do
      [[ "${d}" =~ ^--dart-define=([A-Z0-9_]+)=(.*)$ ]] \
        && jq -r '.apks[].target' <<<"${row}" | sed "s|^|${REPO_ROOT}/haven/|" | xargs grep -hA1 "'${BASH_REMATCH[1]}'" \
          | grep -F "defaultValue: '${BASH_REMATCH[2]}'" >/dev/null || echo "${d}"
    done)"
    if [[ -s "${bt}/old" && -z "${missing}" && "$(grep -- '^--target=' "${bt}/old")" == "$(grep -- '^--target=' "${bt}/new")" ]]; then ok "${id}: the APKs are built from the old step's targets and defines"
    else bad "${id}: the build differs from ${file}'s (indented: only the new one): ${missing:-no old build ran, or its targets come in another order}"; sed 's/^/       | /' "${bt}/log" | tail -5; fi

    # The failure diagnostics, and the belt.
    want="$(run_text "$(step_text "${old}" 'name: Capture host [+] emulator diagnostics')" | awk '/^\{$/ { f = 1; next } /^\} > / { exit } f')"
    # Three old jobs did not reconnect first, and their heading says so.
    [[ -z "${want}" ]] || want="$(PATH="${tmp}/stub:${PATH}" adb_state=resolved device_state=present bash -c "${want}" 2>&1 </dev/null \
      | sed 's/^=== adb devices -l ===$/=== adb devices -l (after reconnect attempt) ===/')"
    got="$(PATH="${tmp}/stub:${PATH}"; DIAG_DEADLINE=$(( SECONDS + 600 )); diag_text "${row}" resolved present 2>&1)"
    same "failure diagnostics" "${want}" "${got}"
    same "when the diagnostics are captured" \
      "$(step_text "${old}" 'name: Capture host [+] emulator diagnostics' | sed -n 's/^        if: //p')" \
      "$(jq -r 'if .diag_on_pass then "always()" else "failure()" end' <<<"${row}")"

    # What runs under always() right after the drive — the connectivity belt,
    # the egress guard's report and its removal, the recorder's stop — and the
    # relays and servers, started and stopped, each side by its own commands
    # among stubs that say how they were called.
    want="$(run_steps "${old}" 'name: Restore |setup-network-guard[.]sh (report|teardown)|stop-wire-proxy[.]sh')"
    got="$(PATH="${tmp}/stub:${PATH}"; LANE_DIR="${tmp}/tree/tooling/e2e/ci" STATE="${tmp}/belt-state"; cmd_restore "${id}" 2>&1)"
    same "what is undone and judged after the drive" "after: ${want}" "after: ${got}"
    : > "${tmp}/github-env"
    want="$(GITHUB_ENV="${tmp}/github-env" run_steps "${old}" 'start-(strfry|profile-relays|local-blossom|blossom|wire-proxy)[.]sh' | grep '[.]sh ' || true
      run_steps "${old}" 'stop-(strfry|profile-relays|local-blossom|blossom)[.]sh' | LC_ALL=C sort)"
    local -a infra=()
    mapfile -t infra < <(jq -r '.infra[]' <<<"${row}")
    got="$(PATH="${tmp}/stub:${PATH}"; LANE_DIR="${tmp}/tree/tooling/e2e/ci"; start_infra "${infra[@]}"; cmd_teardown "${id}" | LC_ALL=C sort)"
    same "the relays started and stopped" "${want}" "${got}"

    # The oracles but the egress report (above), their arguments and the codes
    # they end in, over what a drive can leave them: everything; no harness
    # connection; no announced id, or none declared; a last id with no newline;
    # and each code an oracle has. And what the recorder's start tells the
    # steps after it.
    local -a judged=()
    mapfile -t judged < <(jq -r '.oracles[] | select(. != "egress-report")' <<<"${row}")
    want="$(LC_ALL=C sort "${tmp}/github-env"; wire_runs old)"
    got="$(wire_runs new)"
    same "the oracles, their arguments and their codes" "oracles: ${want}" "oracles: ${got}"
  }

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
    # Two rows that share an APK (resume and resume-stop) meet in one shard,
    # where `build` copies it.
    [[ -z "$(jq -r --argjson lanes "${lanes}" '($lanes | INDEX(.id)) as $l
        | [.lanes[] | {env, shard: $l[.id].shard, target: .apks[].target}] | unique | group_by([.env, .target])[] | select(length > 1) | .[0].target' "${MANIFEST}")" ]] \
      && ok "no APK is built in two shards" || bad "an APK of one env is built in two shards"
  else
    bad "the real manifest does not plan: $(tail -3 "${tmp}/err")"
  fi
  # What each caller of the lane workflow runs, by its own plan line: literals,
  # so that a lane leaves a run only by an edit here as well as there. The
  # shards must hold those lanes and no other.
  local caller cmd got
  got="$(cd "${REPO_ROOT}"
    grep -lx '    uses: ./.github/workflows/e2e-android-lanes.yml' .github/workflows/*.yml | while IFS= read -r caller; do
      cmd="$(sed -n 's/^        run: \(bash tooling\/e2e\/ci\/lane\.sh plan.*\) >> "${GITHUB_OUTPUT}"$/\1/p' "${caller}")"
      plan="$(bash -c "${cmd}" 2>/dev/null)" || true
      echo "${caller##*/}: $(sed -n 's/^android=//p' <<<"${plan}" | jq -r '[.[].id] | sort | join(" ")')"
      echo "${caller##*/} builds: $(sed -n 's/^build_shards=//p' <<<"${plan}" | jq -r '[.[].lanes | split(" ")[]] | sort | join(" ")')"
    done)"
  local all
  all="$(pinned_ids | paste -sd' ' -)"
  [[ "${got}" == "ci.yml: ${all}
ci.yml builds: ${all}
e2e-live-sync.yml: core-live
e2e-live-sync.yml builds: core-live
e2e-nightly.yml: core-poll integration relay-management
e2e-nightly.yml builds: core-poll integration relay-management" ]] \
    && ok "each caller of the lane workflow plans exactly its own lanes" || bad "a caller of the lane workflow plans other lanes than its own: ${got}"
  # The rendering the workflow guards read: one job per row, no matrix
  # reference left, and clock-skew's drive command the old step's argv but
  # for the deadline's label (phase 4's argv diff).
  if bash "${self}" render "${tmp}/rendered.yml" 2>"${tmp}/err"; then
    ok "the real manifest renders"
    [[ "$(grep -c '^  lane-[a-z0-9-]*:$' "${tmp}/rendered.yml")" == "$(jq '[.lanes[] | select(.caller == "e2e-android")] | length' "${MANIFEST}")" ]] \
      && ok "the rendering has one job per row" || bad "the rendering's jobs are not the rows"
    local new_cmd old_cmd
    new_cmd="$(sed -n 's/^          script: //p' <<<"$(job_text "${tmp}/rendered.yml" lane-clock-skew)")"
    old_cmd='bash tooling/e2e/ci/run-with-deadline.sh 31m "e2e-clock-skew drive" -- bash tooling/e2e/ci/run-b8-clock-skew.sh /tmp/integration-apks/b8_clock_skew_test.apk integration_test/b8_clock_skew_test.dart'
    [[ "${new_cmd}" == "${old_cmd/\"e2e-clock-skew drive\"/\"clock-skew drive\"}" ]] \
      && ok "clock-skew's drive command is the old step's" || bad "clock-skew's drive command differs: '${new_cmd}' vs '${old_cmd}'"
  else
    bad "the real manifest does not render: $(tail -3 "${tmp}/err")"
  fi
  # Stubs that say what they were called with, and answer enough for a filter
  # or a `head` a slice lost to show. `adb shell` reads its stdin, as the real
  # one does.
  mkdir -p "${tmp}/stub"
  local c
  for c in adb sudo df free docker top pkill; do
    printf '%s\n' '#!/usr/bin/env bash' 'echo "${0##*/} $*"' 'printf "%s\n" ACCESS_{FINE,COARSE,BACKGROUND,MOCK}_LOCATION com.oblivioustech.haven ServiceRecord isForeground=true' 'seq 40' \
      > "${tmp}/stub/${c}"
  done
  # The harness scripts a job calls beside its runner, in a tree of their own.
  mkdir -p "${tmp}/tree/tooling/e2e/ci"
  for c in {start,stop}-{strfry,profile-relays,local-blossom,blossom,wire-proxy} setup-network-guard; do
    printf '%s\n' '#!/usr/bin/env bash' \
      'echo "${0##*/} $* container=${STRFRY_CONTAINER:-strfry} port=${STRFRY_PORT:-7777} data=${STRFRY_DATA_DIR:-/tmp/strfry-data} config=${STRFRY_CONFIG:-strfry.conf} alias=${STRFRY_ALIAS_PORT:-} routes=${HAVEN_WIRE_PROXY_ROUTES:-} blossom=${BLOSSOM_PORT:-}"' \
      > "${tmp}/tree/tooling/e2e/ci/${c}.sh"
  done
  # The oracles: each prints its name and arguments, and exits as FAKE_ORACLES
  # tells it.
  for c in tree/tooling/e2e/ci/{check-wire-journal,check-wire-planes,check-wire-correlation,check-proxy-sidecar-summary,app-egress-gate}.sh stub/dart; do
    printf '%s\n' '#!/usr/bin/env bash' 'name="${0##*/}"; if [[ "${name}" == dart ]]; then name="${1##*/}"; shift; fi' \
      'printf "called %s" "${name}"; printf " <%s>" "$@"; echo' \
      'for w in ${FAKE_ORACLES:-}; do [[ "${w}" != "${name}="* ]] || exit "${w#*=}"; done' > "${tmp}/${c}"
  done
  mkdir -p "${tmp}/run"
  echo "${tmp}/run/the-journal.ndjson" > "${tmp}/run/haven-wire-proxy.journalpath"
  echo '[[ "${0##*/} ${1:-}" != "adb shell" ]] || cat >/dev/null' >> "${tmp}/stub/adb"
  chmod +x "${tmp}"/stub/*
  # A table this cannot read would compare nothing and pass.
  [[ -n "${frozen}" && "$(awk '{ print $1 }' <<<"${frozen}" | LC_ALL=C sort)" == "$(jq -r '.lanes[].id' "${MANIFEST}" | LC_ALL=C sort)" ]] \
    && ok "every row is in the table that names its old workflow" || bad "check_migrating_lanes_frozen.sh's table does not name exactly the manifest's rows"
  local mid mfile
  while IFS=$'\t' read -r mid mfile; do
    [[ -z "${mid}" ]] || compare_with_old "${mid}" "${mfile}"
  done <<<"${migrating}"
  # The belt's place: under always(), after the drive, ahead of every step that
  # needs the network or judges the lane; and the relays' teardown on every
  # outcome.
  local belt
  belt="$(awk '/^      - name: /{ step = $0; cond = "" } /^        if: /{ cond = $0 }
      /lane\.sh drive/{ drive = NR } /lane\.sh restore/{ belt = NR; bcond = cond } /lane\.sh teardown/{ tcond = cond }
      /lane\.sh finish|upload-artifact|lane\.sh teardown/ && !next_step { next_step = NR }
      END { print (drive && drive < belt && belt < next_step && bcond == "        if: always()" && tcond == bcond) ? "held" : "lost" }' "${LANE_WORKFLOW}")"
  [[ "${belt}" == held ]] && ok "the belt runs under always(), between the drive and all that follows, and so does the relays' teardown" \
    || bad "the lane workflow's restore step is not an always() step right after the drive, or its teardown is not always()"
  # The chain the belt removes is the one the runner installs.
  local chain_ok=1 runner
  while IFS= read -r runner; do
    grep -qxF "readonly HOST_CHAIN=\"${OUTAGE_CHAIN}\"" "${REPO_ROOT}/${runner}" || chain_ok=0
  done < <(jq -r '.lanes[] | select(.restore | index("network")) | .drive[].argv[0]' "${MANIFEST}")
  (( chain_ok )) && ok "the belt names the chain its runners install" || bad "a runner's HOST_CHAIN is not ${OUTAGE_CHAIN}"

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
  # step_cap <workflow> <step name> — that step's cap in minutes.
  step_cap() { sed -n "/^      - name: $2\$/,/^      - /s/^        timeout-minutes: \([0-9]*\).*/\1/p" "${REPO_ROOT}/.github/workflows/$1"; }
  [[ "$(step_cap android-build.yml "Build the shard's APKs")" == "$(( BUILD_STEP_CAP_SECS / 60 ))" ]] \
    && ok "BUILD_STEP_CAP_SECS is the Build step's cap" || bad "BUILD_STEP_CAP_SECS is ${BUILD_STEP_CAP_SECS} but android-build.yml caps the Build step at $(step_cap android-build.yml "Build the shard's APKs") min"
  # Staging and both scans took 64 s in a red run (51889295690); half the cap
  # is left to them.
  # The oracles, the journal's summary and the containers' logs come out of the
  # other half, each at its own bound.
  (( DIAG_BUDGET_SECS + 6 * ORACLE_SECS + ORACLE_SECS + 5 * 15 <= $(step_cap e2e-android-lanes.yml "Finish the lane") * 60 - 120 )) \
    && ok "every oracle and log at its bound leaves finish two minutes to stage and scan" || bad "the oracles' bounds leave finish's cap too little for staging"
  (( DIAG_BUDGET_SECS + 5 <= $(step_cap e2e-android-lanes.yml "Finish the lane") * 30 )) \
    && ok "the diagnostics may take at most half of finish's cap" || bad "the diagnostics' ${DIAG_BUDGET_SECS} s leave finish's cap too little for staging"

  # A fixture tree: a git repo holding two targets and one runner.
  local root="${tmp}/root"
  mkdir -p "${root}/haven/integration_test" "${root}/tooling/e2e/ci" "${root}/scripts/ci"
  touch "${root}/haven/integration_test/a_test.dart" "${root}/haven/integration_test/b_test.dart"
  cat > "${root}/tooling/e2e/ci/run-fixture.sh" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$@" > "${FIXTURE_OUT}/argv.$$"
printf 'HAVEN_LIVE_SYNC=%s HAVEN_LOGSCAN=%s PROFILE=%s%s\n' "${HAVEN_LIVE_SYNC:-}" "${HAVEN_LOGSCAN:-}" "${HAVEN_LOGSCAN_PROFILE:-}" "${M7_EMULATOR_OPTIONS:+ BOOT=${M7_EMULATOR_OPTIONS}}" > "${FIXTURE_OUT}/env.$$"
echo ran >> "${FIXTURE_OUT}/ran"
exit "${FIXTURE_RC:-0}"
EOF
  cp "${LANE_DIR}/run-with-deadline.sh" "${root}/tooling/e2e/ci/"
  # The egress guard: records its verb, prints it where the runner prints, and
  # exits as told; a report told to hang does.
  printf '%s\n' '#!/usr/bin/env bash' 'echo "$1" >> "${FIXTURE_OUT}/ran"' \
    '[[ "$1" != report || "${FAKE_REPORT_RC:-0}" != hang ]] || exec sleep 60' \
    'case "$1" in install) exit "${FAKE_INSTALL_RC:-0}" ;; report) exit "${FAKE_REPORT_RC:-0}" ;; esac; exit 1' \
    > "${root}/tooling/e2e/ci/setup-network-guard.sh"
  printf '#!/usr/bin/env bash\nadb shell cmd connectivity airplane-mode enable\n' > "${root}/tooling/e2e/ci/run-outage.sh"
  echo 'readonly PINNED_LANE_IDS="fx"' > "${root}/scripts/ci/pins.sh"
  git -C "${root}" init -q && git -C "${root}" -c user.email=t@t -c user.name=t commit -q --allow-empty -m fixture
  local good='{"schema":1,"why":"fixture","lanes":[{"id":"fx","platform":"android","why":"fixture",
    "env":{"HAVEN_E2E_RELAY":"ws://10.0.2.2:7777","HAVEN_LIVE_SYNC":"false"},
    "apks":[{"target":"integration_test/a_test.dart"}],
    "device":{"api":34,"image":"google_apis","memory_mb":6144},"infra":["strfry"],
    "drive":[{"argv":["tooling/e2e/ci/run-fixture.sh","{apk:a_test}","plain"]}],
    "deadline_min":2,"uncapped_min":1,"uncapped_measured":"1 runs, worst 1","logscan_profile":"host","logs":["FXLOGS"],
    "oracles":[],"diag":["base"],"restore":[],"caller":"e2e-android","release_gate":false,"nightly":false}]}'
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
  expect_rc 0 "a runner that cuts the network, with its belt, plans" -- \
    run_fx "$(fx '.lanes[0].drive[0].argv[0] = "tooling/e2e/ci/run-outage.sh" | .lanes[0].restore = ["network"]')" plan
  expect_rc 0 "a selection by id plans" -- run_fx "$(fx .)" plan fx
  expect_rc 0 "the nightly selection plans the nightly rows" -- run_fx "$(fx '.lanes[0].nightly = true')" plan nightly
  expect_rc 2 "refused: a nightly selection no row answers to" -- run_fx "$(fx .)" plan nightly
  expect_rc 2 "refused: an unknown selection" -- run_fx "$(fx .)" plan fy
  expect_rc 2 "refused: an empty selection" -- run_fx "$(fx .)" plan ""
  expect_rc 2 "refused: two selections" -- run_fx "$(fx .)" plan fx nightly
  local m label mutation
  # A row with both instruments, and all that judges them.
  local wire='.lanes[0].infra += ["strfry-gated","wire-proxy","egress-guard","app-egress-gate"] | .lanes[0].logscan_profile = "proxy"
    | .lanes[0].oracles = ["egress-report","proxy-sidecar","wire-journal","wire-planes","wire-correlation","wire-canaries","app-egress-verdict"]'
  local mw
  mw="$(fx "${wire}")"
  expect_rc 0 "a row with the recorder and the app's egress gate plans" -- run_fx "${mw}" plan
  while IFS='|' read -r label mutation; do
    m="$(fx "${mutation/#WIRE/${wire}}")"
    expect_rc 2 "refused: ${label}" -- run_fx "${m}" plan
  done <<'EOF'
a duplicate id|.lanes += [.lanes[0]]
an id the pinned list lacks|.lanes[0].id = "fy"
an unknown infra|.lanes[0].infra = ["strfry","wire-tap"]
an egress guard nobody judges|.lanes[0].infra = ["strfry","egress-guard"]
an egress report with no guard|.lanes[0].oracles = ["egress-report"]
a recorder nobody judges|.lanes[0].infra += ["wire-proxy"] | .lanes[0].logscan_profile = "proxy"
a recorder without one of its oracles|WIRE | .lanes[0].oracles -= ["wire-planes"]
a recorder whose own account nobody reads|WIRE | .lanes[0].oracles -= ["proxy-sidecar"]
a recorder under the host profile|WIRE | .lanes[0].logscan_profile = "host"
an app egress gate nobody judges|WIRE | .lanes[0].oracles -= ["app-egress-verdict"]
an app egress verdict with no gate|.lanes[0].oracles = ["app-egress-verdict"]
an app egress gate without the guard|.lanes[0].infra += ["app-egress-gate"] | .lanes[0].oracles = ["app-egress-verdict"]
an unknown oracle|.lanes[0].oracles = ["wire-tap"]
a public host in a list of URLs|.lanes[0].env.HAVEN_E2E_BLOSSOM_URLS = "http://10.0.2.2:3000,https://blossom.example.com"
a public host behind a loopback name|.lanes[0].env.HAVEN_E2E_BLOSSOM_URLS = "http://10.0.2.2:3000@blossom.example.com"
a file where the diagnostics directory goes|.lanes[0].logs = ["/tmp/a.log"]
a public relay|.lanes[0].env.HAVEN_E2E_RELAY_2 = "wss://relay.example.com"
one relay named twice|.lanes[0].env.HAVEN_E2E_RELAY_2 = .lanes[0].env.HAVEN_E2E_RELAY
diagnostics on pass turned off by name|.lanes[0].diag_on_pass = false
a drive env of two lines|.lanes[0].drive[0].drive_env = {"M7_REQUIRE_DECRYPT":"1\nPATH\t/tmp"}
an unknown diag slice|.lanes[0].diag = ["base","power"]
no restore list|del(.lanes[0].restore)
an unknown restore|.lanes[0].restore = ["clock"]
a runner that cuts the network with no belt|.lanes[0].drive[0].argv[0] = "tooling/e2e/ci/run-outage.sh"
an oracle over a recorder the row lacks|.lanes[0].oracles = ["wire-journal"]
a target that does not exist|.lanes[0].apks = [{"target":"integration_test/missing_test.dart"}]
a runner that does not exist|.lanes[0].drive[0].argv[0] = "tooling/e2e/ci/run-missing.sh"
a drive that is not a run-*.sh|.lanes[0].drive[0].argv[0] = "tooling/e2e/ci/other.sh"
a placeholder naming no APK|.lanes[0].drive[0].argv += ["{apk:b_test}"]
an APK paired with another target|.lanes[0].drive[0].argv[1] = "integration_test/b_test.dart={apk:a_test}"
an APK no drive names|.lanes[0].apks += [{"target":"integration_test/b_test.dart"}]
a drive that names no APK|.lanes[0].drive[0].argv = ["tooling/e2e/ci/run-fixture.sh"]
no HAVEN_LIVE_SYNC|del(.lanes[0].env.HAVEN_LIVE_SYNC)
a non-HAVEN env key|.lanes[0].env.PATH = "/x"
a proxy profile|.lanes[0].logscan_profile = "proxy"
a release_gate that is no boolean|.lanes[0].release_gate = "true"
no nightly|del(.lanes[0].nightly)
an unknown field|.lanes[0].retries = 1
a log directory outside /tmp|.lanes[0].logs = ["/home/x"]
a fractional deadline|.lanes[0].deadline_min = 2.5
an unknown image|.lanes[0].device.image = "aosp_atd"
no drive|.lanes[0].drive = []
two invocations behind the egress guard|.lanes[0].drive += [.lanes[0].drive[0]] | .lanes[0].infra += ["egress-guard"] | .lanes[0].oracles = ["egress-report"]
a second invocation that is no run-*.sh|.lanes[0].drive += [{"argv":["tooling/e2e/ci/other.sh"]}]
a row choosing the scanner binary|.lanes[0].env.HAVEN_LOGSCAN_BIN = "/bin/true"
a row turning the scan off|.lanes[0].env.HAVEN_LOGSCAN = "false"
a row moving lane.sh's state|.lanes[0].env.HAVEN_LANE_STATE = "/tmp/x"
a drive env no runner is known to read|.lanes[0].drive[0].drive_env = {"SCAN_LOGS":"false"}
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
  local env_sum apk_sum scanner_sum fault_sum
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
  # A host binary is an input of a row whose infra runs it, and of no other:
  # the clean fixture above passed with neither a file nor a digest.
  local m_plain="${m0}"
  m0="$(fx '.lanes[0].infra = ["strfry","strfry-r2-nip77","fault-relays"]')"
  printf 'fault relay' > "${tmp}/fault"
  fault_sum="$(sha256sum "${tmp}/fault" | cut -d' ' -f1)"
  expect_rc 2 "refused: a missing fault relay" -- verify HAVEN_E2E_TOOLS_SHA256="haven-wire-proxy=${scanner_sum} haven-fault-relay=${fault_sum}"
  cp "${tmp}/fault" "${in}/e2e-host-tools/haven-fault-relay"
  expect_rc 0 "the fault relay its job published passes" -- verify HAVEN_E2E_TOOLS_SHA256="haven-wire-proxy=${scanner_sum} haven-fault-relay=${fault_sum}"
  expect_rc 2 "refused: a fault relay that does not match its job's digest" -- verify HAVEN_E2E_TOOLS_SHA256="haven-wire-proxy=${fault_sum} haven-fault-relay=${scanner_sum}"
  expect_rc 2 "refused: no fault relay digest" -- verify HAVEN_E2E_TOOLS_SHA256="haven-wire-proxy=${fault_sum}"
  # The recorder's row: its two binaries, and the sentinel its APKs hold.
  local tools="haven-wire-proxy=${fault_sum} haven-wire-planes=${fault_sum}"
  m0="${mw}"
  cp "${tmp}/fault" "${in}/e2e-host-tools/haven-wire-proxy"
  write_info '.wire_sentinel = "HAVEN_WIRE_SENTINEL:0123456789abcdef0123456789abcdef"'
  expect_rc 2 "refused: a recorder without its plane checker" -- verify HAVEN_E2E_TOOLS_SHA256="${tools}"
  cp "${tmp}/fault" "${in}/e2e-host-tools/haven-wire-planes"
  expect_rc 0 "a recorder's row with both and a sentinel passes" -- verify HAVEN_E2E_TOOLS_SHA256="${tools}"
  while IFS='|' read -r label mutation; do
    write_info "${mutation}"
    expect_rc 2 "refused: ${label}" -- verify HAVEN_E2E_TOOLS_SHA256="${tools}"
  done <<'EOF'
APKs that hold no sentinel|.
a sentinel cut short|.wire_sentinel = "HAVEN_WIRE_SENTINEL:0123"
EOF
  write_info .
  [[ "$(host_tools '{"infra":["local-blossom","strfry"]}')" == "haven-local-blossom ${REPO_ROOT}/tooling/e2e/local-blossom/target/release/haven-local-blossom" ]] \
    && ok "the media server's row needs its binary, where start-local-blossom.sh looks" || bad "the media server's binary is not asked for"
  # With HAVEN_E2E_PREBUILT a start script runs what prepare installed or
  # nothing: without it, it refuses and names the file, and builds none.
  local bare="${tmp}/bare" path
  mkdir -p "${bare}/tooling/e2e/ci" "${bare}/bin"
  cp "${LANE_DIR}"/start-{wire-proxy,local-blossom}.sh "${bare}/tooling/e2e/ci/"
  printf '#!/usr/bin/env bash\necho cargo >> "%s"\n' "${bare}/built" > "${bare}/bin/cargo"
  chmod +x "${bare}/bin/cargo"
  while IFS='|' read -r c path; do
    # shellcheck disable=SC2086
    PATH="${bare}/bin:${PATH}" HAVEN_E2E_PREBUILT=1 HAVEN_WIRE_PROXY_RUN_DIR="${bare}" expect_rc 2 "${c%% *} with no installed binary" -- bash "${bare}/tooling/e2e/ci/"${c}
    grep -qF "${path}" "${tmp}/out" && [[ ! -e "${bare}/built" ]] && ok "names it and builds nothing" || bad "it built one, or said: $(tail -1 "${tmp}/out")"
  done <<'EOF'
start-wire-proxy.sh|local-relay/target/release/haven-wire-proxy
start-local-blossom.sh 3000 --profile primal|local-blossom/target/release/haven-local-blossom
EOF
  m0="${m_plain}"
  mv "${in}/android-apks-fx/a_test.apk" "${tmp}/held.apk"
  expect_rc 2 "refused: a missing APK" -- verify
  mv "${tmp}/held.apk" "${in}/android-apks-fx/a_test.apk"
  mv "${in}/android-apks-fx/build-info.json" "${tmp}/held.json"
  expect_rc 2 "refused: no build-info.json" -- verify

  # 3a. plan's shards and build, over four rows of three envs: a shard is one
  # receive path, its rows of one env together; a row's env reaches the builder
  # as its defines; what the previous row's build left is gone before the next
  # row's; a target already built under the env is copied; and prepare accepts
  # what build wrote.
  local m4 b4="${tmp}/built" seen
  echo 'readonly PINNED_LANE_IDS="fa fb fc fd"' > "${root}/scripts/ci/pins4.sh"
  m4="$(fx '.lanes[0] as $l | .lanes = [("fa","fc","fb","fd") | . as $id | $l + {id: $id}
    | if $id == "fc" then .env.HAVEN_FX_LAT = "-1.5" elif $id == "fb" then .env.HAVEN_LIVE_SYNC = "true"
      elif $id == "fd" then .apks += [{target: "integration_test/b_test.dart"}] | .drive[0].argv += ["{apk:b_test}"] else . end]')"
  run4() { env PATH="${bin}:${PATH}" HAVEN_LANE_PINNED_FILE="${root}/scripts/ci/pins4.sh" HAVEN_LANE_REPO_ROOT="${root}" HAVEN_LANES_MANIFEST="${m4}" \
    HAVEN_LANE_STATE="${tmp}/state" HAVEN_LANE_APK_DIR="${tmp}/apks4" BUILDS="${tmp}/builds" HAVEN_SCANNER_SHA256="${scanner_sum}" bash "${self}" "$@"; }
  seen="$(run4 plan 2>&1 | sed -n 's/^build_shards=//p')"
  [[ "$(jq -c 'map(.lanes)' <<<"${seen}")" == '["fc fa fd","fb"]' ]] \
    && ok "a shard is one receive path, its rows of one env together" || bad "the shards are ${seen}"
  # Rows fill a shard up to the Build step's cap and the next one goes into
  # another; a row that alone outgrows it (16 APKs where 15 fit) is refused.
  plan_as() { env HAVEN_LANE_PINNED_FILE="${root}/scripts/ci/$1.sh" HAVEN_LANE_REPO_ROOT="${root}" HAVEN_LANES_MANIFEST="$2" bash "${self}" plan; }
  shards_as() { plan_as "$@" 2>&1 | sed -n 's/^build_shards=//p' | jq -c 'map(.lanes | split(" ") | length)'; }
  local k
  for k in {1..16}; do touch "${root}/haven/integration_test/n${k}_test.dart"; done
  many() { fx ".lanes[0].drive[0].argv = [\"tooling/e2e/ci/run-fixture.sh\", (range(1; $1 + 1) | \"{apk:n\(.)_test}\")] | .lanes[0].apks = [range(1; $1 + 1) | {target: \"integration_test/n\(.)_test.dart\"}]"; }
  rows() { # rows <n> <jq> — n rows, each changed by <jq> over its `$i`; pinsr<n>.sh names them
    echo "readonly PINNED_LANE_IDS=\"$(seq -s' ' -f 'f%g' "$1")\"" > "${root}/scripts/ci/pinsr$1.sh"
    fx ".lanes[0] as \$l | .lanes = [range(1; $1 + 1) as \$i | \$l + {id: \"f\(\$i)\"} | $2]"
  }
  expect_rc 0 "a row of 15 APKs plans" -- plan_as pins "$(many 15)"
  expect_rc 2 "a row of 16 APKs is refused" -- plan_as pins "$(many 16)"
  [[ "$(plan_as pins "$(many 16)" 2>&1)" == *"over the 30 min cap of android-build.yml's Build step"* ]] \
    && ok "and the refusal names the cap" || bad "a shard's refusal does not name the cap"
  local own='.apks = [{target: "integration_test/n\($i)_test.dart"}] | .drive[0].argv[1] = "{apk:n\($i)_test}"'
  [[ "$(shards_as pinsr7 "$(rows 7 "${own}")") $(shards_as pinsr8 "$(rows 8 "${own}")")" == "[7] [7,1]" ]] \
    && ok "seven rows of one APK fill a shard, and the eighth opens another" || bad "7 and 8 rows make $(shards_as pinsr7 "$(rows 7 "${own}")") and $(shards_as pinsr8 "$(rows 8 "${own}")")"
  [[ "$(shards_as pinsr8 "$(rows 8 .)")" == "[8]" ]] \
    && ok "a row whose APK another has built costs its shard nothing" || bad "eight rows of one APK make $(shards_as pinsr8 "$(rows 8 .)")"
  cat > "${root}/tooling/e2e/ci/build-integration-apks.sh" <<'EOF'
#!/usr/bin/env bash
[[ "$*" != *"${FAIL_BUILD_WITH:-never}"* ]] || exit 7
[[ -e build/app/kept ]] && app=kept || app=clean
[[ -e .dart_tool/flutter_build/kept ]] && dart=kept || dart=clean
[[ -e build/rust_lib_haven/kept ]] && rust=kept || rust=clean
echo "${app} ${dart} ${rust} live=${HAVEN_LIVE_SYNC} $*" >> "${BUILDS}"
mkdir -p build/app build/rust_lib_haven .dart_tool/flutter_build "${HAVEN_LANE_APK_DIR}"
touch build/app/kept build/rust_lib_haven/kept .dart_tool/flutter_build/kept
for t in "$@"; do
  [[ "${t}" == --* ]] || echo "${t} $*" > "${HAVEN_LANE_APK_DIR}/$(basename "${t}" .dart).apk"
done
EOF
  expect_rc 0 "build builds a shard whose rows' env differ" -- run4 build "${b4}" fa fd fc
  [[ "$(cat "${tmp}/builds")" == "clean clean clean live=false integration_test/a_test.dart
clean clean kept live=false integration_test/b_test.dart
clean clean kept live=false --dart-define=HAVEN_FX_LAT=-1.5 integration_test/a_test.dart" ]] \
    && ok "each row's env is its defines, another row's Dart outputs are gone first, and no APK is built twice" || bad "the builder saw: $(cat "${tmp}/builds")"
  cmp -s "${b4}/android-apks-fa/a_test.apk" "${b4}/android-apks-fd/a_test.apk" \
    && [[ "$(cat "${b4}/android-apks-fc/a_test.apk")" == *HAVEN_FX_LAT* && "$(cat "${b4}/android-apks-fd/a_test.apk")" != *HAVEN_FX_LAT* ]] \
    && ok "a row that shares an APK gets that one, and never another env's" || bad "a shared APK is not the first row's, or another env's was taken for it"
  mkdir -p "${b4}/e2e-host-tools" && cp "${in}/e2e-host-tools/haven-logscan" "${b4}/e2e-host-tools/"
  expect_rc 0 "prepare accepts what build wrote" -- run4 __verify fc "${b4}"
  expect_rc 0 "and what it copied" -- run4 __verify fd "${b4}"
  FAIL_BUILD_WITH=HAVEN_FX_LAT expect_rc 7 "a row whose build fails, fails the shard" -- run4 build "${tmp}/b4-failed" fa fc
  [[ -e "${tmp}/b4-failed/android-apks-fa" && ! -e "${tmp}/b4-failed/android-apks-fc" ]] \
    && ok "and another env's APK does not stand in for the one it did not build" || bad "the failed row left $(ls "${tmp}/b4-failed" | tr '\n' ' ')"

  # 3b. The recorder's row: the sentinel is a define of its APKs and written
  # beside them, a new one at every call; no row without the recorder gets it,
  # or an APK built with it, whatever their env.
  # The key apart, or check_wire_oracle_lane_reachable.sh reads this line as a
  # second define of the drive's.
  local m5 key=HAVEN_WIRE_SENTINEL
  m5="$(fx "${wire}"' | .lanes[0] as $l | .lanes = [$l + {id: "fa"}, ($l + {id: "fb", infra: ["strfry"], oracles: [], logscan_profile: "host"}), ($l + {id: "fc"})]')"
  echo 'readonly PINNED_LANE_IDS="fa fb fc"' > "${root}/scripts/ci/pins5.sh"
  run5() { env PATH="${bin}:${PATH}" HAVEN_LANE_PINNED_FILE="${root}/scripts/ci/pins5.sh" HAVEN_LANE_REPO_ROOT="${root}" HAVEN_LANES_MANIFEST="${m5}" \
    HAVEN_LANE_STATE="${tmp}/state" HAVEN_LANE_APK_DIR="${tmp}/apks5" BUILDS="${tmp}/builds5" bash "${self}" "$@"; }
  expect_rc 0 "build builds a shard with the recorder's rows and another" -- run5 build "${tmp}/built5" fa fb fc
  sentinel="$(jq -r '.wire_sentinel' "${tmp}/built5/android-apks-fa/build-info.json")"
  [[ "${sentinel}" =~ ^HAVEN_WIRE_SENTINEL:[0-9a-f]{32}$ && "$(sed 's/^.* live=/live=/' "${tmp}/builds5")" == "live=false --dart-define=${key}=${sentinel} integration_test/a_test.dart
live=false integration_test/a_test.dart" ]] \
    && ok "the recorder's rows share one APK with the sentinel in it, the other row's is built without" || bad "the builder saw: $(cat "${tmp}/builds5")"
  [[ "$(jq -r '.wire_sentinel' "${tmp}/built5/android-apks-fc/build-info.json")" == "${sentinel}" \
     && "$(jq 'has("wire_sentinel")' "${tmp}/built5/android-apks-fb/build-info.json")" == false ]] \
    && ok "and each build-info.json says which it holds" || bad "a build-info.json names another sentinel than its APK's"
  run5 build "${tmp}/built5b" fa >/dev/null 2>&1 || true
  [[ "$(jq -r '.wire_sentinel' "${tmp}/built5b/android-apks-fa/build-info.json")" =~ ^HAVEN_WIRE_SENTINEL:[0-9a-f]{32}$ \
     && "$(jq -r '.wire_sentinel' "${tmp}/built5b/android-apks-fa/build-info.json")" != "${sentinel}" ]] \
    && ok "a second build mints a sentinel of its own" || bad "two builds share a sentinel"

  # 3c. What prepare keeps of the recorder's start for the later steps.
  mkdir -p "${tmp}/state"
  wire_state() { ( STATE="${tmp}/state" WIRE_RUN_DIR="${tmp}/run"; record_wire "${tmp}/built5/android-apks-fa/build-info.json" ); }
  expect_rc 0 "prepare records the recorder's journal and sentinel" -- wire_state
  [[ "$(cat "${tmp}/state/wire.journal")" == "${tmp}/run/the-journal.ndjson" && "$(cat "${tmp}/state/wire.sentinel")" == "${sentinel}" ]] \
    && ok "as the proxy claimed the one and the APKs hold the other" || bad "it recorded $(cat "${tmp}"/state/wire.*)"
  : > "${tmp}/run/haven-wire-proxy.journalpath"
  expect_rc 2 "a proxy that claimed no journal ends prepare" -- wire_state
  echo "${tmp}/run/the-journal.ndjson" > "${tmp}/run/haven-wire-proxy.journalpath"

  # 3d. prepare itself, for the recorder's row, in a checkout of its own: each
  # tool is where its start script looks, runnable, before the first start; a
  # tool the row does not name is left out; the infra starts in the row's order;
  # and a tool that is not its job's stops prepare before it installs or starts
  # anything.
  local ck="${tmp}/checkout" prepared
  mkdir -p "${ck}/haven" "${ck}/scripts/ci"
  cp -r "${tmp}/tree/tooling" "${ck}/"
  cp "${LANE_DIR}/lane.sh" "${ck}/tooling/e2e/ci/"
  cp "${REPO_ROOT}/scripts/ci/retry_on_network_failure.sh" "${ck}/scripts/ci/"
  printf '#!/usr/bin/env bash\necho rotated\n' > "${ck}/tooling/e2e/ci/rotate-needle-dir.sh"
  printf '%s\n' 'readonly PINNED_LANE_IDS="fx"' > "${ck}/pins.sh"
  mkdir -p "${ck}/haven/integration_test" && touch "${ck}/haven/integration_test/a_test.dart" "${ck}/tooling/e2e/ci/run-fixture.sh"
  # The recorder's start says whether its binaries were there, and claims a
  # journal as the real one does.
  printf '%s\n' '#!/usr/bin/env bash' 'd=tooling/e2e/local-relay/target/release' \
    '[[ -x "${d}/haven-wire-proxy" && -x "${d}/haven-wire-planes" ]] && echo "proxy with its tools prebuilt=${HAVEN_E2E_PREBUILT:-}"' \
    > "${ck}/tooling/e2e/ci/start-wire-proxy.sh"
  git -C "${ck}" init -q && git -C "${ck}" -c user.email=t@t -c user.name=t commit -q --allow-empty -m fixture
  for c in haven-wire-proxy haven-wire-planes haven-fault-relay; do cp "${tmp}/fault" "${in}/e2e-host-tools/${c}"; done
  write_info '.wire_sentinel = "HAVEN_WIRE_SENTINEL:0123456789abcdef0123456789abcdef"'
  jq --arg c "$(git -C "${ck}" rev-parse HEAD)" --arg e "$(jq -cS '.lanes[0].env' "${mw}" | sha256sum | cut -d' ' -f1)" '.commit = $c | .env_sha256 = $e' \
    "${in}/android-apks-fx/build-info.json" > "${tmp}/info" && mv "${tmp}/info" "${in}/android-apks-fx/build-info.json"
  prepare_fx() { # prepare_fx <tools words> — the claim the recorder reads is the fixture's
    sed -i "s|^WIRE_RUN_DIR=.*|WIRE_RUN_DIR=${tmp}/run|" "${ck}/tooling/e2e/ci/lane.sh"
    env PATH="${bin}:${PATH}" HAVEN_LANE_REPO_ROOT="${ck}" HAVEN_LANES_MANIFEST="${mw}" HAVEN_LANE_PINNED_FILE="${ck}/pins.sh" HAVEN_LANE_STATE="${tmp}/pstate" \
      HAVEN_LANE_APK_DIR="${tmp}/papks" HAVEN_SCANNER_SHA256="${scanner_sum}" HAVEN_E2E_TOOLS_SHA256="$1" bash "${ck}/tooling/e2e/ci/lane.sh" prepare fx "${in}"
  }
  installed() { (cd "${ck}" && find . -path '*/target/release/*' -type f -perm -u+x | LC_ALL=C sort | tr '\n' ' '); }
  expect_rc 2 "prepare: a plane checker that is not its job's" -- prepare_fx "haven-wire-proxy=${fault_sum} haven-wire-planes=${scanner_sum}"
  [[ -z "$(installed)" ]] && ! grep -q 'start-' "${tmp}/out" && ok "installs nothing and starts nothing" || bad "it installed $(installed)"
  expect_rc 0 "prepare: the recorder's row" -- prepare_fx "${tools}"
  prepared="$(grep -E '^(rotated|start-|proxy )' "${tmp}/out" | sed -E 's/^(start-[a-z-]*).*container=([a-z-]*).*/\1 \2/' | tr '\n' '|')"
  [[ "${prepared}" == "rotated|start-strfry strfry|start-strfry strfry-gated|proxy with its tools prebuilt=1|" ]] \
    && ok "rotates the needles, starts the relays, then the recorder with its tools in place" || bad "it ran ${prepared}"
  [[ "$(installed)" == "./tooling/e2e/local-relay/target/release/haven-wire-planes ./tooling/e2e/local-relay/target/release/haven-wire-proxy ./tooling/logscan/target/release/haven-logscan " ]] \
    && ok "and installs the scanner and those two alone" || bad "it installed $(installed)"
  [[ "$(cat "${tmp}/pstate/wire.sentinel" "${tmp}/pstate/wire.journal")" == "HAVEN_WIRE_SENTINEL:0123456789abcdef0123456789abcdef"$'\n'"${tmp}/run/the-journal.ndjson" \
     && "$(cat "${tmp}/papks/a_test.apk")" == apk ]] \
    && ok "and keeps the sentinel, the journal and the APK for the later steps" || bad "it kept $(cat "${tmp}"/pstate/wire.* 2>&1)"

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
  # 4a. A drive entry's own variables reach its runner, `{emulator_options}` as
  # what the row's emulator was booted with.
  local mg
  rm -f "${out:?}"/*
  m="$(fx '.lanes[0].drive[0].drive_env = {"M7_EMULATOR_OPTIONS": "{emulator_options}"}')"
  FIXTURE_OUT="${out}" expect_rc 0 "drive with a drive_env" -- run_fx "${m}" drive fx
  [[ "$(cat "${out}"/env.* 2>/dev/null)" == "HAVEN_LIVE_SYNC=false HAVEN_LOGSCAN=true PROFILE=host BOOT=${EMULATOR_OPTIONS_BASE} -memory 6144" ]] \
    && ok "it reaches the runner, with the row's emulator options" || bad "the runner saw $(cat "${out}"/env.* 2>/dev/null)"

  # 4a-2. Two invocations under one deadline: in order, the second whatever the
  # first ended on, the drive red if either was, and each with its own
  # variables and no other's.
  cat > "${root}/tooling/e2e/ci/run-one.sh" <<'EOF'
#!/usr/bin/env bash
echo "$1 $2 timeout=${HAVEN_DRIVE_TIMEOUT:-} boot=${M7_EMULATOR_OPTIONS:-}" >> "${FIXTURE_OUT}/ran"
[[ " ${FIXTURE_FAIL:-} " != *" $1 "* ]]
EOF
  m="$(fx '.lanes[0].drive = [
    {argv: ["tooling/e2e/ci/run-one.sh", "first", "integration_test/a_test.dart={apk:a_test}"], drive_env: {M7_EMULATOR_OPTIONS: "{emulator_options}"}},
    {argv: ["tooling/e2e/ci/run-one.sh", "second", "{apk:a_test}"], drive_env: {HAVEN_DRIVE_TIMEOUT: "27m"}}]')"
  while IFS='|' read -r label want; do
    rm -f "${out:?}"/*
    FIXTURE_OUT="${out}" FIXTURE_FAIL="${label}" expect_rc "${want}" "two invocations, failing: ${label:-neither}" -- run_fx "${m}" drive fx
    [[ "$(cat "${out}/ran" 2>/dev/null)" == "first integration_test/a_test.dart=${tmp}/apks/a_test.apk timeout= boot=${EMULATOR_OPTIONS_BASE} -memory 6144
second ${tmp}/apks/a_test.apk timeout=27m boot=" ]] \
      && ok "both ran, in order, each with its own variables" || bad "two invocations ran: $(cat "${out}/ran" 2>/dev/null)"
  done <<'EOF'
|0
first|1
second|1
first second|1
EOF

  # 4b. Behind the egress guard: the runner starts only after the guard has
  # installed, and a guard that did not is the drive's own failure.
  mg="$(fx '.lanes[0].infra += ["egress-guard"] | .lanes[0].oracles = ["egress-report"]')"
  rm -f "${out:?}"/*
  FIXTURE_OUT="${out}" expect_rc 0 "drive behind the egress guard" -- run_fx "${mg}" drive fx
  [[ "$(cat "${out}/ran")" == $'install\nran' && "$(cat "${out}"/argv.*)" == "${tmp}/apks/a_test.apk"$'\n'"plain" ]] \
    && ok "installs the guard, then runs the runner with its arguments" || bad "the guarded drive ran: $(cat "${out}"/ran "${out}"/argv.* | tr '\n' ' ')"
  rm -f "${out:?}"/*
  FIXTURE_OUT="${out}" FAKE_INSTALL_RC=3 expect_rc 3 "a guard that cannot observe fails the drive" -- run_fx "${mg}" drive fx
  [[ "$(cat "${out}/ran")" == install ]] && ok "and the runner never starts" || bad "the runner ran without its guard"

  # 4b-2. And behind the app's own gate: armed after the guard and before the
  # runner, read back whatever the runner ended on, and the drive ends with the
  # runner's code, which `collect` takes over. A gate that did not arm runs
  # nothing.
  printf '%s\n' '#!/usr/bin/env bash' 'echo "gate $1 ${HAVEN_DRIVE_RC:-}" >> "${FIXTURE_OUT}/ran"' \
    'case "$1" in arm) exit "${FAKE_ARM_RC:-0}" ;; collect) exit "${HAVEN_DRIVE_RC}" ;; esac; exit 1' \
    > "${root}/tooling/e2e/ci/app-egress-gate.sh"
  local arm
  while IFS='|' read -r rc arm want; do
    rm -f "${out:?}"/*
    FIXTURE_OUT="${out}" FIXTURE_RC="${rc}" FAKE_ARM_RC="${arm}" expect_rc "${want%% *}" "drive behind the app's gate: runner ${rc}, arming ${arm}" -- run_fx "${mw}" drive fx
    [[ "$(tr '\n' ' ' < "${out}/ran")" == "${want#* }" ]] \
      && ok "in the order it needs" || bad "it ran: $(tr '\n' ' ' < "${out}/ran")"
  done <<'EOF'
0|0|0 install gate arm  ran gate collect 0 
1|0|1 install gate arm  ran gate collect 1 
75|0|75 install gate arm  ran gate collect 75 
0|3|3 install gate arm  gate collect 3 
EOF
  [[ "$(cat "${out}"/env.* 2>/dev/null)" == "" ]] && ok "and a gate that did not arm runs no drive" || bad "the runner ran unarmed"

  # 4c. restore, for such a row: the report's code is the step's and is
  # recorded, and the guard goes whatever the report did, a hang included.
  local want_rec
  while IFS='|' read -r rc want want_rec; do
    rm -f "${out:?}"/* "${tmp:?}/state/oracle.egress-report"
    FIXTURE_OUT="${out}" FAKE_REPORT_RC="${rc}" expect_rc "${want}" "restore: the egress report ends ${rc}" -- \
      bash -c "$(sed 's/timeout -k 5 45/timeout -k 1 1/' <<<"$(declare -f cmd_restore row_of has_infra die)")
        MANIFEST='${mg}' STATE='${tmp}/state' LANE_DIR='${root}/tooling/e2e/ci'; cmd_restore fx"
    [[ "$(cat "${tmp}/state/oracle.egress-report" 2>/dev/null)" == "${want_rec}" && "$(cat "${out}/ran")" == $'report\nteardown' ]] \
      && ok "and is recorded, and the guard is removed after it" || bad "record $(cat "${tmp}/state/oracle.egress-report" 2>/dev/null), ran: $(tr '\n' ' ' < "${out}/ran")"
  done <<'EOF'
0|0|0
1|1|1
3|3|3
hang|124|124
EOF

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
  # The scan the upload meets when the runner sealed no needles: sealed with the
  # runner's own floors and endpoints, so what it exempts is exempt here too.
  mkdir -p "${tmp}/gate"
  printf '%s\n' 'logscan_gate_dir() { echo "relay=${RELAY_URL} $*"; return "${FAKE_GATE_RC:-0}"; }' 'logscan_android_seal_args() { printf "%s\n" --for "$1"; }' > "${tmp}/gate/logscan-gate.sh"
  [[ "$( LANE_DIR="${tmp}/gate"; HAVEN_E2E_RELAY=ws://127.0.0.1:9 stage_scan proxy needles out report)" == "relay=ws://127.0.0.1:9 proxy needles out report --for proxy" ]] \
    && ok "the staged scan seals as the runner does" || bad "the staged scan does not pass the runner's floors and endpoints"
  # Both scans end with what the scanner answered: nothing else judges these files.
  printf 'exit "${FAKE_GATE_RC}"\n' > "${tmp}/gate/scan-logs.sh"
  local gated=0
  for rc in 1 3; do
    ( LANE_DIR="${tmp}/gate" FAKE_GATE_RC="${rc}"; export FAKE_GATE_RC; stage_scan proxy needles out report ) >/dev/null || (( $? != rc )) || gated=$((gated + 1))
    ( LANE_DIR="${tmp}/gate" FAKE_GATE_RC="${rc}"; export FAKE_GATE_RC; diag_scan diag.log report ) || (( $? != rc )) || gated=$((gated + 1))
  done
  (( gated == 4 )) && ok "a scan's code is the scan's answer" || bad "${gated} of 4 scan codes came through"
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
  # A file the row names is one it must have: staged under its own name, and red
  # when it is absent or empty, though the scan of the rest passed.
  local rowf kept="${d0}/LEAK_DETECTED.txt ${d0}/drive.log ${d0}/sub/logcat.log "
  rowf="$(jq -c --arg f "${fxlogs}.log" '.lanes[0] | .logs += [$f]' "${m0}")"
  for label in present empty absent; do
    stage_fixture
    want=3 seen="${kept}"
    case "${label}" in
      present) echo line > "${fxlogs}.log"; want=0 seen="${d0}.log ${kept}" ;;
      empty) : > "${fxlogs}.log" ;;
      absent) rm -f "${fxlogs}.log" ;;
    esac
    expect_rc "${want}" "stage: a named log, ${label}" -- stage "${rowf}" "${tmp}/state/out"
    [[ "$(staged)" == "${seen}" ]] && ok "stages what there is" || bad "it staged: $(staged)"
  done
  stage_fixture
  uncopied() { ( cp() { return 1; }; stage "$@" ); }
  expect_rc 3 "stage: a log that could not be copied is red" -- uncopied "${row0}" "${tmp}/state/out"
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

  # 5-0. The egress guard's capture and summary, through the real key-material
  # scan: staged on every outcome for a row behind the guard and for no other,
  # those two files and nothing beside them, and withheld when the scan refuses.
  local rowg egress="${tmp}/egress" de="./haven-egress"
  rowg="$(jq -c '.lanes[0]' "${mg}")"
  EGRESS_DIR="${egress}"
  egress_fixture() {
    stage_fixture
    rm -rf "${egress:?}"
    mkdir -p "${egress}"
    echo 'HAVEN_EGRESS_EXT: SRC=10.1.0.4 DST=192.0.2.1 PROTO=TCP DPT=9' > "${egress}/egress-raw.log"
    echo '     1 TCP   192.0.2.1   9      1001   self-probe' > "${egress}/egress-summary.txt"
    echo 'uid=1' > "${egress}/.state.env"
  }
  egress_fixture
  expect_rc 0 "stage: a row behind the egress guard" -- stage "${rowg}" "${tmp}/state/out"
  [[ "$(staged)" == "${de}/egress-raw.log ${de}/egress-summary.txt ${d0}/LEAK_DETECTED.txt ${d0}/drive.log ${d0}/sub/logcat.log " ]] \
    && ok "stages the capture and its summary, and nothing else of the guard's" || bad "it staged: $(staged)"
  expect_rc 0 "stage: a row without the guard" -- stage "${row0}" "${tmp}/state/out"
  [[ "$(staged)" != *haven-egress* ]] && ok "stages none of it" || bad "a row without the guard staged: $(staged)"
  FAKE_STAGE_RC=1 expect_rc 1 "stage: a leak in the lane's logs" -- stage "${rowg}" "${tmp}/state/out"
  [[ "$(staged)" == "./LEAK_DETECTED.txt ${de}/egress-raw.log ${de}/egress-summary.txt " ]] \
    && ok "leaves the capture, which was scanned apart" || bad "a leak left: $(staged)"
  echo 'keyring: secret: Some([1, 2, 3])' >> "${egress}/egress-raw.log"
  expect_rc 1 "stage: key material in the egress capture is red" -- stage "${rowg}" "${tmp}/state/out"
  [[ "$(staged)" == "${de}/LEAK_DETECTED.txt ${d0}/LEAK_DETECTED.txt ${d0}/drive.log ${d0}/sub/logcat.log " ]] \
    && ok "and withholds both files" || bad "it staged: $(staged)"
  rm -rf "${egress:?}"
  expect_rc 0 "stage: a guard that never installed leaves nothing to stage" -- stage "${rowg}" "${tmp}/state/out"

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
  # …unless the row asks for them, or an oracle did not pass or left no record.
  local m_was="${m0}"
  while IFS='|' read -r label m rc; do
    stage_fixture
    m0="${m}"
    rm -f "${tmp:?}/diag-argv" "${tmp:?}/state/oracle.egress-report"
    [[ "${rc}" == - ]] || echo "${rc}" > "${tmp}/state/oracle.egress-report"
    expect_rc 0 "finish after a passed drive, ${label}" -- finish_in_process
    if [[ "${rc}" == 0 ]]; then
      [[ ! -e "${tmp}/diag-argv" ]] && ok "captures no diagnostics" || bad "diagnostics were captured, ${label}"
    else
      [[ -e "${tmp}/diag-argv" ]] && ok "captures the diagnostics" || bad "no diagnostics were captured, ${label}"
    fi
  done <<EOF
a passed oracle|${mg}|0
a failed oracle|${mg}|3
an oracle with no record|${mg}|-
diag_on_pass|$(fx '.lanes[0].diag_on_pass = true')|-
EOF
  m0="${m_was}"

  # 5b-2. finish, for a row with both instruments: the oracles over the journal
  # judge a passed drive alone, and one that did not pass leaves them no record,
  # an old one included; the recorder's own account and the app's verdict are
  # taken whatever the drive did. The gravest code is finish's, 1 before a scan's.
  # What is red comes with the journal's summary.
  cp "${tmp}"/tree/tooling/e2e/ci/{check-*,app-egress-gate}.sh "${root}/tooling/e2e/ci/"
  m0="${mw}"
  DRIVE_LOG="${tmp}/run/flutter-drive.log" WIRE_RUN_DIR="${tmp}/run"
  echo "${tmp}/run/the-journal.ndjson" > "${tmp}/state/wire.journal"
  printf '#!/usr/bin/env bash\necho "of $1" > "$2"\n' > "${root}/tooling/e2e/ci/summarize-wire-journal.sh"
  local records codes
  while IFS='|' read -r label dr codes sr want records; do
    stage_fixture
    printf '%s\n' 'sentinel' 'x wire-journal sentinel acked conn=c-1' 'announced MLS group id #1' > "${DRIVE_LOG}"
    [[ "${label}" != *"no harness connection"* ]] || sed -i '/conn=/d' "${DRIVE_LOG}"
    echo aa > "${tmp}/run/ids"
    echo "${tmp}/run/ids" > "${tmp}/run/haven-wire-proxy.mlsgroupidpath"
    echo "${dr}" > "${tmp}/state/drive.rc"
    echo 0 > "${tmp}/state/oracle.egress-report"
    FAKE_ORACLES="${codes}" FAKE_STAGE_RC="${sr}" PATH="${tmp}/stub:${PATH}" expect_rc "${want}" "finish: ${label}" -- finish_in_process
    seen="$(for c in ${WIRE_ORACLES} app-egress-verdict; do cat "${tmp}/state/oracle.${c}" 2>/dev/null || echo -; done | tr '\n' ' ')"
    [[ "${seen}" == "${records} " ]] && ok "and records ${records}" || bad "it recorded ${seen}"
    seen=none
    [[ "$(cat "${fxlogs}/wire-summary.log" 2>/dev/null)" != "of ${tmp}/run/the-journal.ndjson" ]] || seen=summary
    [[ "${seen}" == "$([[ "${dr} ${records}" == "0 0 0 0 0 0 0" ]] && echo none || echo summary)" ]] \
      && ok "and leaves the journal's summary when it is red, and only then" || bad "the journal's summary: ${seen}"
  done <<'EOF'
a passed drive, all clean|0||0|0|0 0 0 0 0 0
a violation beside a scan that could not certify|0|check-wire-planes.sh=1 check-wire-journal.sh=3|3|1|0 3 1 0 0 0
a floor beside an unusable oracle|0|check-wire-correlation.sh=4 check-wire-canaries.dart=3|0|4|0 0 0 4 3 0
an app that reached elsewhere|0|app-egress-gate.sh=1|0|1|0 0 0 0 0 1
no harness connection|0||0|3|0 3 3 3 0 0
a drive that did not pass|1|check-wire-planes.sh=1|0|0|0 - - - - 0
a drive that did not pass, its recorder unhealthy|1|check-proxy-sidecar-summary.sh=3|0|3|3 - - - - 0
EOF
  # Every oracle, every code: `finish` and `judge` are red, and `judge` is red
  # when the record is not there at all.
  local red
  echo 0 > "${tmp}/state/drive.rc"
  echo 0 > "${tmp}/state/oracle.egress-report"
  printf '%s\n' 'x wire-journal sentinel acked conn=c-1' 'announced MLS group id #1' > "${DRIVE_LOG}"
  for label in proxy-sidecar=check-proxy-sidecar-summary.sh wire-{journal,planes,correlation}=check-wire-%.sh wire-canaries=check-wire-canaries.dart app-egress-verdict=app-egress-gate.sh; do
    c="${label%%=*}" codes="${label#*=}"
    codes="${codes/\%/${c#wire-}}" red=0
    for rc in 1 2 3 4 9 124; do
      stage_fixture
      FAKE_ORACLES="${codes}=${rc}" PATH="${tmp}/stub:${PATH}" finish_in_process >/dev/null 2>&1 || red=$((red + 1))
      run_fx "${m0}" judge fx >/dev/null 2>&1 || red=$((red + 1))
    done
    stage_fixture
    PATH="${tmp}/stub:${PATH}" finish_in_process >/dev/null 2>&1 && run_fx "${m0}" judge fx >/dev/null 2>&1 && red=$((red + 1))
    rm -f "${tmp}/state/oracle.${c}"
    run_fx "${m0}" judge fx >/dev/null 2>&1 || red=$((red + 1))
    (( red == 14 )) && ok "${c}: each of its codes, and no record, is red; 0 is not" || bad "${c}: ${red} of 14 outcomes are what they should be"
  done
  m0="${m_was}"

  # 5b-3. The logs nothing of the drive wrote: each from its own source; a
  # source that fails leaves no file, which `stage` refuses; the fallback media
  # server's log never becomes one.
  local cl="${tmp}/collected"
  mkdir -p "${cl}"
  BLOSSOM_LOG="${tmp}/primary.log"
  echo primary > "${BLOSSOM_LOG}"
  for c in strfry strfry-gated strfry-profile-7779 blossom-summary blossom-primary adb-logcat; do PATH="${tmp}/stub:${PATH}" collect_log "${cl}/${c}.log"; done
  [[ "$(head -qn 1 "${cl}"/{strfry,strfry-gated,strfry-profile-7779,blossom-primary}.log | tr '\n' '|')" == "docker logs strfry|docker logs strfry-gated|docker logs strfry-profile-7779|primary|" \
     && ! -e "${cl}/adb-logcat.log" ]] \
    && ok "a container's log is that container's, and a runner's file is left to it" || bad "collected: $(head -n 1 "${cl}"/*.log | tr '\n' ' ')"
  [[ -s "${cl}/blossom-summary.log" ]] && ! grep -q 'docker logs\|LOCATION' "${cl}/blossom-summary.log" \
    && ok "the fallback media server's log is a summary" || bad "the fallback media server's log is missing or raw"
  mkdir -p "${tmp}/nodocker"
  printf '#!/usr/bin/env bash\necho partial\nexit 1\n' > "${tmp}/nodocker/docker"
  chmod +x "${tmp}/nodocker/docker"
  rm -f "${BLOSSOM_LOG:?}"
  for c in strfry blossom-summary blossom-primary; do PATH="${tmp}/nodocker:${PATH}" collect_log "${cl}/${c}.log"; done
  [[ ! -e "${cl}/strfry.log" && ! -e "${cl}/blossom-summary.log" && ! -e "${cl}/blossom-primary.log" ]] \
    && ok "a log that could not be read leaves no file" || bad "a failed read left $(ls "${cl}")"

  # 5c. A guest that answers `adb devices` and nothing after it. With every
  # slice listed, no call runs to its own end, the later ones are not even
  # started, each is named, and the captures are staged.
  printf '%s\n' '#!/usr/bin/env bash' 'if [[ "$*" == devices ]]; then printf "emulator-5554\tdevice\n"; exit; fi' \
    'echo x >> "${ADB_LOG}.started"; sleep 20; echo x >> "${ADB_LOG}.ended"' > "${tmp}/stub/adb"
  stage_fixture
  echo 1 > "${tmp}/state/drive.rc"
  m0="$(fx ".lanes[0].diag = $(jq -nc '$ARGS.positional' --args ${KNOWN_DIAG})")"
  export ADB_LOG="${tmp}/adb"
  DIAG_CALL_SECS=1 DIAG_BUDGET_SECS=3 PATH="${tmp}/stub:${PATH}" ANDROID_HOME="" ANDROID_SDK_ROOT="" \
    expect_rc 0 "finish ends with a guest that never answers" -- finish_in_process
  [[ -s "${ADB_LOG}.started" && ! -e "${ADB_LOG}.ended" ]] \
    && ok "no adb call outlives its bound" || bad "an adb call of the diagnostics is not bounded"
  local unanswered
  unanswered="$(grep -c '^no answer in time: adb ' "${fxlogs}/diag.log" || true)"
  (( unanswered > $(grep -c . "${ADB_LOG}.started") )) && grep -qxF 'no answer in time: adb shell cmd appops get com.oblivioustech.haven' "${fxlogs}/diag.log" \
    && ok "nor all of them theirs, and the diagnostics name each that did not answer" || bad "the diagnostics name ${unanswered} unanswered call(s) and do not stop at their budget"
  [[ "$(staged)" == *drive.log* ]] && ok "and the captures are staged" || bad "a guest that never answers cost the captures: $(staged)"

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
  # An oracle the row lists, with the drive and finish clean.
  echo 0 > "${tmp}/state/drive.rc"; echo 0 > "${tmp}/state/finish.rc"; echo "0 0" > "${tmp}/state/finish.scan"
  while IFS='|' read -r r want class; do
    rm -f "${tmp:?}/state/oracle.egress-report"
    [[ "${r}" == - ]] || echo "${r}" > "${tmp}/state/oracle.egress-report"
    expect_rc "${want}" "judge: egress report ${r} -> ${class}" -- run_fx "${mg}" judge fx
    [[ "$(jq -r .class "${tmp}/state/verdict.json")" == "${class}" ]] && ok "verdict.json says ${class}" || bad "verdict.json: $(cat "${tmp}/state/verdict.json")"
  done <<'EOF'
0|0|pass
1|1|product
3|1|unproven
124|1|unproven
-|1|unproven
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
  restore) shift; cmd_restore "$@" ;;
  finish) shift; cmd_finish "$@" ;;
  judge) shift; cmd_judge "$@" ;;
  discard-needles) shift; cmd_discard_needles ;;
  teardown) shift; cmd_teardown "$@" ;;
  *) die "usage: lane.sh plan|build|flutter-version|prepare|drive|render|restore|finish|judge|discard-needles|teardown|--self-test" ;;
esac
