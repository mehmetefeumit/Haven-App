#!/usr/bin/env bash
# CI guard: a run asks Docker Hub for the relay image once, and every job that
# starts a strfry relay loads that copy first.
#
# relay-image.yml pulls the pinned image once per run and uploads it; a lane
# that skipped the load would pull it itself again, which is how one refusal
# from Docker Hub turned sixteen lanes red in one run. start-strfry.sh would
# still run only its pinned digest, so a lane without the load reads in review
# exactly like one with it. Hence a check.
#
# A job STARTS A RELAY when a step of it sets `STRFRY_IMAGE:`, runs
# start-strfry.sh (its `--self-test` aside) or runs `lane.sh prepare`, which
# starts a manifest-driven lane's relays. A job that reached the start only
# through another script, setting no `STRFRY_IMAGE:`, would not be seen; none
# does. Rules:
#   R1  such a job has the steps "Fetch this run's relay image" and "Load this
#       run's relay image", in that order, before its first relay start and
#       after its last free-disk-space.sh, which prunes every Docker image
#       (or a `docker … prune` / `docker rmi` of the job's own); the
#       fetch downloads the `relay-image` artifact with
#       actions/download-artifact, the load's `run:` is exactly
#       `bash tooling/e2e/ci/relay-image.sh load "${RUNNER_TEMP}/relay-image"`;
#       each carries a `timeout-minutes` and neither has an `if:` or is
#       `continue-on-error`;
#   R2  every job that calls a workflow holding such a job `needs:` a job of
#       its own file that calls relay-image.yml;
#   R3  exactly one step anywhere uploads `relay-image`;
#   R4  every `strfry@sha256:<digest>` under .github/workflows and tooling/e2e
#       is one digest, so the copy a run carries is the one every start names.
#       The Blossom image, which no run carries, is held to one digest too.
#
# Usage:
#   check_relay_image_once.sh [<root>]
#   check_relay_image_once.sh --self-test
#
# Exit: 0 holds; 1 a rule is broken; 2 no job starts a relay (the rules would
# be vacuous), or a failed self-test.

set -euo pipefail
export LC_ALL=C

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly REPO_ROOT
readonly PRODUCER='relay-image.yml'

# One row per job, `|`-separated (a whitespace separator would fold an empty
# field into its neighbour): job, line of its first relay start (0: none), line
# of its last disk cleanup (0: none), then for the fetch and the load step:
# line (0: absent), has-timeout, is-fail-open (`continue-on-error` or `if:`),
# does-its-work; then `uploads` (steps uploading the artifact), the workflow
# its `uses:` names, and its `needs:`, comma-separated. Comment lines are not
# code.
_jobs() {
  awk '
    function emit() {
      if (job == "") return
      printf "%s|%d|%d|%d|%d|%d|%d|%d|%d|%d|%d|%d|%s|%s\n", job, start, prune,
        line["f"], cap["f"], open["f"], (dl && art), line["l"], cap["l"], open["l"], runs, uploads, calls, needs
    }
    function reset() {
      start = 0; prune = 0; uploads = 0; calls = ""; needs = ""; cur = ""; dl = 0; art = 0; runs = 0; up = 0; inneeds = 0
      split("", line); split("", cap); split("", open)
    }
    /^[[:space:]]*#/ { next }
    /^jobs:[[:space:]]*$/ { injobs = 1; next }
    !injobs { next }
    /^  [A-Za-z0-9_-]+:[[:space:]]*(#.*)?$/ { emit(); reset(); job = $1; sub(/:$/, "", job); next }
    job == "" { next }
    /^    uses:[[:space:]]/ { calls = $2; sub(/^.*\//, "", calls); sub(/@.*$/, "", calls) }
    /^    needs:/ {
      inneeds = 1; s = $0; sub(/^    needs:[[:space:]]*/, "", s); gsub(/[][[:space:]]/, "", s)
      if (s != "") { needs = s; inneeds = 0 }
      next
    }
    inneeds && /^      - / { s = $0; sub(/^      - /, "", s); gsub(/[[:space:]]/, "", s); needs = needs (needs == "" ? "" : ",") s; next }
    { inneeds = 0 }
    /^      - / {
      cur = ""; up = 0
      if ($0 ~ /^      - name: Fetch this run\047s relay image[[:space:]]*$/) cur = "f"
      if ($0 ~ /^      - name: Load this run\047s relay image[[:space:]]*$/) cur = "l"
      if (cur != "" && !line[cur]) line[cur] = NR
    }
    /^        uses: actions\/upload-artifact@/ { up = 1 }
    up && /^          name: relay-image[[:space:]]*$/ { uploads++ }
    cur != "" && /^        timeout-minutes:[[:space:]]*[0-9]+/ { cap[cur] = 1 }
    cur != "" && /^        (continue-on-error|if):/ { open[cur] = 1 }
    cur == "f" && /^        uses: actions\/download-artifact@/ { dl = 1 }
    cur == "f" && /^          name: relay-image[[:space:]]*$/ { art = 1 }
    cur == "l" && /^        run: bash tooling\/e2e\/ci\/relay-image\.sh load "\$\{RUNNER_TEMP\}\/relay-image"[[:space:]]*$/ { runs = 1 }
    /free-disk-space\.sh|docker (image |system )?prune|docker (rmi|image rm)/ { prune = NR }
    !start && (/^[[:space:]]+STRFRY_IMAGE:/ || (/start-strfry\.sh/ && !/start-strfry\.sh --self-test/) || /tooling\/e2e\/ci\/lane\.sh prepare/) { start = NR }
    END { emit() }
  ' "$1"
}

check() {
  local root="$1" wf base rc=0 lanes=0 uploads=0 digests
  local job start prune fl fcap fopen fwork ll lcap lopen lwork ups calls needs need ok
  local -A starts=() producer_jobs=()
  local rows=()
  shopt -s nullglob
  for wf in "${root}"/.github/workflows/*.yml "${root}"/.github/workflows/*.yaml; do
    base="${wf##*/}"
    while IFS='|' read -r job start prune fl fcap fopen fwork ll lcap lopen lwork ups calls needs; do
      rows+=("${base}|${job}|${calls}|${needs}")
      uploads=$(( uploads + ups ))
      [[ "${calls}" == "${PRODUCER}" ]] && producer_jobs["${base}::${job}"]=1
      [[ "${base}" == "${PRODUCER}" ]] && continue
      (( start > 0 )) || continue
      lanes=$(( lanes + 1 )); starts["${base}"]=1
      _fail() { echo "FAIL R1 ${base} :: ${job}: $*"; rc=1; }
      if (( fl == 0 )); then _fail "starts a relay (line ${start}) with no \"Fetch this run's relay image\" step"
      elif (( ll == 0 )); then _fail "starts a relay (line ${start}) with no \"Load this run's relay image\" step"
      elif (( fl > ll )); then _fail "loads the relay image (line ${ll}) before fetching it (line ${fl})"
      elif (( ll > start )); then _fail "starts a relay (line ${start}) before loading this run's image (line ${ll})"
      elif (( prune > ll )); then _fail "removes Docker images (line ${prune}) after loading this run's (line ${ll})"
      fi
      (( fl == 0 || fwork )) || _fail "the fetch (line ${fl}) must download the \`relay-image\` artifact with actions/download-artifact"
      (( ll == 0 || lwork )) || _fail "the load (line ${ll}) must run exactly \`bash tooling/e2e/ci/relay-image.sh load \"\${RUNNER_TEMP}/relay-image\"\`"
      (( fl == 0 || fcap )) || _fail "the fetch (line ${fl}) has no \`timeout-minutes\`"
      (( ll == 0 || lcap )) || _fail "the load (line ${ll}) has no \`timeout-minutes\`"
      (( ! fopen && ! lopen )) || _fail "a relay-image step has an \`if:\` or is \`continue-on-error\`"
    done < <(_jobs "${wf}")
  done
  shopt -u nullglob
  if (( lanes == 0 )); then
    echo "check_relay_image_once: no job under ${root}/.github/workflows starts a relay" >&2
    return 2
  fi

  local row
  for row in "${rows[@]}"; do
    IFS='|' read -r base job calls needs <<<"${row}"
    [[ -n "${calls}" && -n "${starts[${calls}]:-}" ]] || continue
    ok=0
    IFS=',' read -r -a need <<<"${needs}"
    for job_needed in "${need[@]}"; do
      [[ -n "${producer_jobs[${base}::${job_needed}]:-}" ]] && ok=1
    done
    (( ok )) || { echo "FAIL R2 ${base} :: ${job}: calls ${calls}, whose jobs start a relay, without needing a job that calls ${PRODUCER}"; rc=1; }
  done

  (( uploads == 1 )) || { echo "FAIL R3: ${uploads} step(s) upload \`relay-image\`; exactly one may"; rc=1; }

  digests="$(grep -rhoE 'strfry@sha256:[0-9a-f]{64}' "${root}/.github/workflows" "${root}/tooling/e2e" 2>/dev/null | sort -u || true)"
  if [[ "$(grep -c . <<<"${digests}")" != 1 ]]; then
    echo "FAIL R4: the strfry image is pinned to $(grep -c . <<<"${digests}") digests; every reference must name one"
    rc=1
  fi
  digests="$(grep -rhoE 'blossom-server@sha256:[0-9a-f]{64}' "${root}/.github/workflows" "${root}/tooling/e2e" 2>/dev/null | sort -u || true)"
  if [[ "$(grep -c . <<<"${digests}")" -gt 1 ]]; then
    echo "FAIL R4: the Blossom image is pinned to more than one digest; every reference must name one"
    rc=1
  fi

  (( rc == 0 )) && echo "check_relay_image_once: OK — ${lanes} job(s) start a relay, each from this run's one copy"
  return "${rc}"
}

self_test() {
  local tmp ran=0 failed=0 rc
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp}"' RETURN
  local wfd="${tmp}/.github/workflows"
  local d1="strfry@sha256:$(printf 'a%.0s' {1..64})" d2="strfry@sha256:$(printf 'b%.0s' {1..64})"

  _fetch() { printf '%s\n' "      - name: Fetch this run's relay image" '        timeout-minutes: 3' \
    '        uses: actions/download-artifact@0000000000000000000000000000000000000000 # v8' '        with:' \
    '          name: relay-image' '          path: x'; }
  _load() { printf '%s\n' "      - name: Load this run's relay image" '        timeout-minutes: 2' \
    '        run: bash tooling/e2e/ci/relay-image.sh load "${RUNNER_TEMP}/relay-image"'; }
  _free() { printf '%s\n' '      - name: Free disk space' '        run: bash tooling/e2e/ci/free-disk-space.sh'; }
  _start() { printf '%s\n' '      - name: Start strfry relay' '        env:' "          STRFRY_IMAGE: dockurr/${d1}" \
    '        run: bash tooling/e2e/ci/start-strfry.sh'; }
  _lane() { printf '%s\n' 'on:' '  workflow_call:' 'jobs:' '  lane:' '    runs-on: ubuntu-latest' '    steps:'; cat; }
  _tree() {  # the sound tree
    rm -rf "${tmp}/.github" "${tmp}/tooling"; mkdir -p "${wfd}" "${tmp}/tooling/e2e/ci"
    { _fetch; _load; _start; } | _lane > "${wfd}/lane.yml"
    printf '%s\n' 'jobs:' '  relay-image:' '    uses: ./.github/workflows/relay-image.yml' \
      '  lane:' '    needs: [rust, relay-image]' '    uses: ./.github/workflows/lane.yml' > "${wfd}/ci.yml"
    printf '%s\n' 'jobs:' '  pull:' '    steps:' '      - name: Pull' '        env:' "          STRFRY_IMAGE: dockurr/${d1}" \
      '        run: bash tooling/e2e/ci/relay-image.sh save x' '      - name: Upload' \
      '        uses: actions/upload-artifact@0000000000000000000000000000000000000000 # v7' '        with:' \
      '          name: relay-image' > "${wfd}/relay-image.yml"
    echo "IMAGE=dockurr/${d1}" > "${tmp}/tooling/e2e/ci/start-strfry.sh"
  }
  # <name> <want-rc> [<pattern after "FAIL ">] — the tree is already mutated.
  # A process of its own, so `set -e` acts as it does for a caller.
  _case() {
    local name="$1" want="$2" rule="${3:-}" out
    rc=0; out="$(bash "${BASH_SOURCE[0]}" "${tmp}" 2>&1)" || rc=$?
    ran=$(( ran + 1 ))
    if (( rc == want )) && { [[ -z "${rule}" ]] || grep -q "FAIL ${rule}" <<<"${out}"; }; then echo "  ok   ${name}"
    else echo "  FAIL ${name}: want rc ${want}${rule:+ naming ${rule}}, got rc ${rc}" >&2; failed=$(( failed + 1 )); fi
  }

  _tree; _case 'a lane that fetches, loads, then starts passes' 0
  _tree; printf '%s\n' 'jobs:' '  relay-image:' '    uses: ./.github/workflows/relay-image.yml' '  lane:' '    needs:' \
    '      - rust' '      - relay-image' '    uses: ./.github/workflows/lane.yml' > "${wfd}/ci.yml"
  _case 'a caller whose needs are a block list passes' 0
  _tree; _start | _lane > "${wfd}/lane.yml"; _case 'a relay start with no fetch or load fails' 1 R1
  _tree; { _fetch; _start; } | _lane > "${wfd}/lane.yml"; _case 'a relay start with no load fails' 1 R1
  _tree; { _load; _fetch; _start; } | _lane > "${wfd}/lane.yml"; _case 'a load before its fetch fails' 1 R1
  _tree; { _start; _fetch; _load; } | _lane > "${wfd}/lane.yml"; _case 'a relay start before the load fails' 1 R1
  _tree; { _fetch | sed 's/^/# /'; _load; _start; } | _lane > "${wfd}/lane.yml"; _case 'a commented-out fetch fails' 1 R1
  _tree; { _fetch | grep -v 'timeout-minutes'; _load; _start; } | _lane > "${wfd}/lane.yml"; _case 'an uncapped fetch fails' 1 R1
  _tree; { _fetch; _load | grep -v 'timeout-minutes'; _start; } | _lane > "${wfd}/lane.yml"; _case 'an uncapped load fails' 1 R1
  _tree; { _fetch; _load; echo '        continue-on-error: true'; _start; } | _lane > "${wfd}/lane.yml"; _case 'a fail-open load fails' 1 R1
  _tree; { _fetch; echo '        continue-on-error: true'; _load; _start; } | _lane > "${wfd}/lane.yml"; _case 'a fail-open fetch fails' 1 R1
  _tree; { _fetch; _load; echo "        if: \${{ inputs.x }}"; _start; } | _lane > "${wfd}/lane.yml"; _case 'a conditional load fails' 1 R1
  _tree; { _fetch; echo '        if: always()'; _load; _start; } | _lane > "${wfd}/lane.yml"; _case 'a conditional fetch fails' 1 R1
  _tree; { _fetch; _load | grep -v 'timeout-minutes'; _start; echo '        timeout-minutes: 5'; } | _lane > "${wfd}/lane.yml"
  _case 'a later step'"'"'s cap is not the load'"'"'s' 1 R1
  _tree; { _fetch | sed 's|actions/download-artifact|someone/download-artifact|'; _load; _start; } | _lane > "${wfd}/lane.yml"
  _case 'a fetch by another action fails' 1 R1
  _tree; { _fetch; _load | sed 's/relay-image"$/relay-image" || true/'; _start; } | _lane > "${wfd}/lane.yml"; _case 'a load whose failure is swallowed fails' 1 R1
  _tree; { _fetch; _load; _free; _start; } | _lane > "${wfd}/lane.yml"; _case 'a disk cleanup after the load fails' 1 R1
  _tree; { _free; _fetch; _load; _start; } | _lane > "${wfd}/lane.yml"; _case 'a disk cleanup before the load passes' 0
  _tree; { _fetch; _load; echo '      - run: docker image prune --all --force'; _start; } | _lane > "${wfd}/lane.yml"
  _case 'a prune of the job'"'"'s own after the load fails' 1 R1
  _tree; _start | _lane > "${wfd}/other.yaml"; _case 'a lane in a .yaml file is held too' 1 'R1 other.yaml'
  _tree; { _start; _fetch; _load; _start; } | _lane > "${wfd}/lane.yml"; _case 'the first of two relay starts is the one that counts' 1 R1
  _tree; { _fetch; _load; _start; echo '  second:'; echo '    steps:'; _start; } | _lane > "${wfd}/lane.yml"
  _case 'a second job of the file answers for itself' 1 'R1 lane.yml :: second: starts a relay (line [0-9]*) with no "Fetch'
  _tree; { _fetch; _load; _start; echo '  second:'; echo '    steps:'; echo '      - run: true'; } | _lane > "${wfd}/lane.yml"
  _case 'a job that starts no relay beside one that does owes nothing' 0
  _tree; { _fetch; _load; _start; echo '  second:'; echo '    steps:'; _fetch | grep -v 'timeout-minutes'; _load; _start; } | _lane > "${wfd}/lane.yml"
  _case 'a second job'"'"'s uncapped fetch is not covered by the first'"'"'s cap' 1 'R1 lane.yml :: second: the fetch (line [0-9]*) has no'
  _tree; sed -i 's/^  lane:$/  lane: # the lane/' "${wfd}/lane.yml"; sed -i '/Fetch this run/,/path: x/d' "${wfd}/lane.yml"
  _case 'a job id with a trailing comment is still a job' 1 R1
  _tree; printf '%s\n' '      - name: Run the scenario' '        env:' "          STRFRY_IMAGE: dockurr/${d1}" '        run: bash tooling/e2e/ci/run-x.sh' | _lane > "${wfd}/lane.yml"
  _case 'a step that only names the image is a relay start' 1 R1
  _tree; _start | sed 's/^/# /' | _lane > "${wfd}/other.yml"; _case 'a commented-out start is no relay start' 0
  _tree; { _fetch | sed 's/name: relay-image/name: gradle-deps/'; _load; _start; } | _lane > "${wfd}/lane.yml"; _case 'a fetch of another artifact fails' 1 R1
  _tree; { _fetch; _load | sed 's/relay-image.sh load/relay-image.sh save/'; _start; } | _lane > "${wfd}/lane.yml"; _case 'a load step that does not load fails' 1 R1
  _tree; printf '%s\n' '      - name: Start strfry relay' '        run: bash tooling/e2e/ci/start-strfry.sh' | _lane > "${wfd}/lane.yml"
  _case 'a start that names no image is still a relay start' 1 R1
  _tree; printf '%s\n' '      - name: Self-test' '        run: bash tooling/e2e/ci/start-strfry.sh --self-test' | _lane > "${wfd}/guards.yml"
  _case 'the start script'"'"'s self-test is no relay start' 0
  _tree; printf '%s\n' '      - name: Prepare the lane' '        run: bash tooling/e2e/ci/lane.sh prepare "${HAVEN_LANE}" in' | _lane > "${wfd}/lane.yml"
  _case 'a manifest lane'"'"'s prepare is a relay start' 1 R1
  _tree; sed -i 's/needs: \[rust, relay-image\]/needs: [rust]/' "${wfd}/ci.yml"; _case 'a caller that does not need the image job fails' 1 R2
  _tree; sed -i 's|uses: ./.github/workflows/relay-image.yml|uses: ./.github/workflows/other.yml|' "${wfd}/ci.yml"
  _case 'a caller needing a job that is not the image job fails' 1 R2
  _tree; printf '%s\n' '      - name: Upload again' '        uses: actions/upload-artifact@0000000000000000000000000000000000000000 # v7' \
    '        with:' '          name: relay-image' >> "${wfd}/lane.yml"
  _case 'a second uploader fails' 1 R3
  _tree; sed -i '/upload-artifact/,$d' "${wfd}/relay-image.yml"; _case 'no uploader fails' 1 R3
  _tree; echo "IMAGE=dockurr/${d2}" > "${tmp}/tooling/e2e/ci/start-strfry.sh"; _case 'two digests fail' 1 R4
  _tree; sed -i "s/@sha256:[0-9a-f]*/:latest/" "${wfd}/lane.yml" "${wfd}/relay-image.yml" "${tmp}/tooling/e2e/ci/start-strfry.sh"
  _case 'no digest at all fails' 1 R4
  _tree; echo "IMAGE=x/blossom-server@${d1#*@}" > "${tmp}/tooling/e2e/ci/start-blossom.sh"; _case 'one Blossom digest passes' 0
  echo "# x/blossom-server@${d2#*@}" >> "${wfd}/lane.yml"; _case 'two Blossom digests fail' 1 'R4: the Blossom'
  _tree; rm "${wfd}/lane.yml"; _case 'a tree where no job starts a relay is vacuous' 2

  if (( failed > 0 || ran != 41 )); then
    echo "check_relay_image_once --self-test: FAILED (${failed} failed, ${ran} of 41 cases ran)" >&2
    return 2
  fi
  echo "check_relay_image_once --self-test: all ${ran} cases passed"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) check "${1:-${REPO_ROOT}}" ;;
esac
