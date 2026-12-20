#!/usr/bin/env bash
# CI guard: every job installs the one Flutter SDK scripts/ci/flutter_pin.env
# names, and proves it did.
#
# A Flutter SDK is a dependency the app ships: the engine, the framework and
# the Dart runtime are compiled into every APK and IPA. A job that installs
# "whatever stable is today" builds and tests an SDK no audit looked at, and a
# release built that way can ship one nobody chose. So the SDK is pinned, the
# pin is audited (dependency_audit.py reports it behind the current stable
# release), and every job holds to it:
#
#   F1  every `subosito/flutter-action` step in .github/workflows installs
#       `flutter-version: ${{ env.HAVEN_FLUTTER_VERSION }}`; the one exception
#       is coverage.yml's, which measures with its own pin
#       (`${{ steps.toolchain.outputs.flutter }}`, coverage_toolchain.env);
#   F2  the step right after each of the others runs `--verify` (below) under
#       the same `if:` as the Setup step, by its path from $GITHUB_WORKSPACE
#       (a job whose steps run from haven/ finds it all the same), so a job
#       whose SDK is not the pin, by version or by framework revision, fails
#       before it builds or tests anything, and a job that installed no SDK
#       verifies none;
#   F3  flutter_pin.env holds one version, one framework revision and any
#       declined releases, each well formed, and nothing else.
# Where HAVEN_FLUTTER_VERSION comes from is not checked: unset, the action
# installs the newest stable and F2's verify fails the job.
#
# Usage:
#   check_flutter_pinned.sh [<root>]      F1–F3 over a tree (repo-guards)
#   check_flutter_pinned.sh --env         append HAVEN_FLUTTER_VERSION to $GITHUB_ENV
#   check_flutter_pinned.sh --verify      the `flutter` on PATH is the pin
#   check_flutter_pinned.sh --self-test
#
# Exit: 0 holds; 1 a violation, or (--verify) another SDK; 2 the pin file is
# unreadable, no Setup Flutter step was found, or the self-test failed.

set -euo pipefail
export LC_ALL=C

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readonly REPO_ROOT
readonly PIN_FILE="scripts/ci/flutter_pin.env"
readonly PINNED='${{ env.HAVEN_FLUTTER_VERSION }}'
readonly COVERAGE_PIN='${{ steps.toolchain.outputs.flutter }}'
readonly VERIFY_RUN='bash "${GITHUB_WORKSPACE}/scripts/ci/check_flutter_pinned.sh" --verify'

err() { printf 'check_flutter_pinned: %s\n' "$*" >&2; }

# pin_field <pin file> <name> — the value of the one line naming it.
pin_field() {
  [[ "$(grep -c "^$2=" "$1")" == 1 ]] || return 1
  sed -n "s/^$2=//p" "$1"
}

# check_pin <pin file> — F3.
check_pin() {
  local f="$1" bad v
  [[ -r "${f}" ]] || { err "${PIN_FILE} is missing"; return 2; }
  bad="$(grep -nEv '^(#.*|HAVEN_FLUTTER_(VERSION|DECLINED)=[0-9]+\.[0-9]+\.[0-9]+|HAVEN_FLUTTER_REVISION=[0-9a-f]{40}|)$' "${f}" || true)"
  [[ -z "${bad}" ]] || { err "F3 ${PIN_FILE}: not a comment, a version, a revision or a declined release: line ${bad%%:*}"; return 2; }
  v="$(pin_field "${f}" HAVEN_FLUTTER_VERSION)" || { err "F3 ${PIN_FILE} must name exactly one HAVEN_FLUTTER_VERSION"; return 2; }
  pin_field "${f}" HAVEN_FLUTTER_REVISION > /dev/null || { err "F3 ${PIN_FILE} must name exactly one HAVEN_FLUTTER_REVISION"; return 2; }
  if grep -qx "HAVEN_FLUTTER_DECLINED=${v}" "${f}"; then
    err "F3 ${PIN_FILE} declines the release it pins"
    return 2
  fi
}

# setup_steps <workflow> — one line per `subosito/flutter-action` step, its
# fields separated by \x1f (never whitespace, so an empty field survives read):
# <line> <1 if the next step runs the verify, else 0> <the Setup step's if:>
# <the next step's if:> <flutter-version value>
setup_steps() {
  awk -v verify="${VERIFY_RUN}" '
    function indent(s) { match(s, /^ */); return RLENGTH }
    function boundary(s, d) { return s !~ /^[[:space:]]*(#.*)?$/ && indent(s) <= d }
    function cond(s,   t) {
      t = s
      sub(/^[[:space:]]*(- )?if:[[:space:]]*/, "", t)
      sub(/[[:space:]]+$/, "", t)
      return t
    }
    function is_if(s) { return s ~ /^[[:space:]]*(- )?if:/ }
    function runs_verify(s,   t) {
      t = s
      sub(/^[[:space:]]*(- )?run:[[:space:]]*/, "", t)
      sub(/[[:space:]]+$/, "", t)
      return s ~ /^[[:space:]]*(- )?run:/ && t == verify
    }
    { L[NR] = $0 }
    END {
      for (i = 1; i <= NR; i++) {
        if (L[i] ~ /^[[:space:]]*#/ || L[i] !~ /uses:[[:space:]]*["\x27]?subosito\/flutter-action@/) continue
        s = i
        while (s > 1 && L[s] !~ /^ *- /) s--
        d = indent(L[s])
        ver = ""
        sif = is_if(L[s]) ? cond(L[s]) : ""
        for (e = s + 1; e <= NR && !boundary(L[e], d); e++) {
          if (is_if(L[e])) sif = cond(L[e])
          if (L[e] ~ /^[[:space:]]*flutter-version:/) {
            ver = L[e]
            sub(/^[[:space:]]*flutter-version:[[:space:]]*/, "", ver)
            sub(/[[:space:]]+#.*$/, "", ver)
            sub(/[[:space:]]+$/, "", ver)
          }
        }
        ok = 0; vif = ""
        if (e <= NR && indent(L[e]) == d && L[e] ~ /^ *- /) {
          ok = runs_verify(L[e])
          if (is_if(L[e])) vif = cond(L[e])
          for (n = e + 1; n <= NR && !boundary(L[n], d); n++) {
            if (runs_verify(L[n])) ok = 1
            if (is_if(L[n])) vif = cond(L[n])
          }
        }
        printf "%d\037%d\037%s\037%s\037%s\n", i, ok, sif, vif, ver
      }
    }' "$1"
}

# check_tree <root> — F1–F3.
check_tree() {
  local root="$1" rc=0 found=0 wf base line ver ok sif vif
  check_pin "${root}/${PIN_FILE}" || return $?
  for wf in "${root}"/.github/workflows/*.yml; do
    base="${wf##*/}"
    while IFS=$'\037' read -r line ok sif vif ver; do
      found=$(( found + 1 ))
      if [[ "${base}" == coverage.yml && "${ver}" == "${COVERAGE_PIN}" ]]; then
        continue
      fi
      if [[ "${ver}" != "${PINNED}" ]]; then
        err "F1 ${base}:${line}: Setup Flutter must install \`flutter-version: ${PINNED}\`, the SDK ${PIN_FILE} pins (found '${ver:-nothing}')"
        rc=1
      fi
      if [[ "${ok}" != 1 ]]; then
        err "F2 ${base}:${line}: the step after Setup Flutter must run \`${VERIFY_RUN}\`"
        rc=1
      elif [[ "${vif}" != "${sif}" ]]; then
        err "F2 ${base}:${line}: the verify step must run under the Setup step's condition ('${sif:-none}'), not '${vif:-none}'"
        rc=1
      fi
    done < <(setup_steps "${wf}")
  done
  (( found > 0 )) || { err "no Setup Flutter step found under ${root}/.github/workflows: the rule would be vacuous"; return 2; }
  (( rc == 0 )) && echo "check_flutter_pinned: ${found} Setup Flutter step(s) install and verify the pinned SDK"
  return "${rc}"
}

# verify <pin file> — the `flutter` on PATH reports the pinned version and revision.
verify() {
  local f="$1" want_v want_r out got_v got_r
  check_pin "${f}" || return $?
  want_v="$(pin_field "${f}" HAVEN_FLUTTER_VERSION)"
  want_r="$(pin_field "${f}" HAVEN_FLUTTER_REVISION)"
  # Anything flutter prints before its JSON (a first-run banner) is not the answer.
  out="$(flutter --version --machine 2>/dev/null | sed -n '/^{/,$p')" || true
  # python3, not jq: the macOS images this runs on are not known to carry jq.
  read -r got_v got_r < <(python3 -I -c '
import json, sys
d = json.loads(sys.stdin.read())
print(d["frameworkVersion"], d["frameworkRevision"])' <<< "${out}" 2>/dev/null) \
    || { err "cannot read the installed Flutter's version and framework revision"; return 1; }
  if [[ "${got_v}" != "${want_v}" || "${got_r}" != "${want_r}" ]]; then
    err "the installed Flutter is ${got_v} (${got_r}); ${PIN_FILE} pins ${want_v} (${want_r})"
    return 1
  fi
  echo "check_flutter_pinned: Flutter ${got_v} (${got_r}) is the pinned SDK"
}

self_test() {
  local tmp fails=0 checked=0 rev=493b58a7f990b9f69491a0116208c713946ece77
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp}"' RETURN

  _expect() {  # <name> <want-rc> <got-rc>
    checked=$(( checked + 1 ))
    if [[ "$2" == "$3" ]]; then echo "  ok   $1"; else echo "  FAIL $1: rc $3, want $2"; fails=$(( fails + 1 )); fi
  }
  _pin() {  # <root> <lines>...
    mkdir -p "$1/scripts/ci"
    printf '%s\n' "${@:2}" > "$1/${PIN_FILE}"
  }
  _wf() {  # <root> <name> <lines>...
    mkdir -p "$1/.github/workflows"
    printf '%s\n' "${@:3}" > "$1/.github/workflows/$2"
  }
  local good=("# pin" "HAVEN_FLUTTER_VERSION=3.50.3" "HAVEN_FLUTTER_REVISION=${rev}")
  local setup=("    steps:" "      - name: Setup Flutter" "        uses: subosito/flutter-action@${rev} # v2.24.0"
               "        with:" "          channel: stable")
  local pinned="          flutter-version: \${{ env.HAVEN_FLUTTER_VERSION }}"
  local verified=("      - name: Verify the pinned Flutter" "        run: ${VERIFY_RUN}")
  _case() {  # <name> <want-rc> <workflow lines>...
    local d="${tmp}/c${checked}"
    _pin "${d}" "${good[@]}"
    _wf "${d}" ci.yml "${@:3}"
    local rc=0
    check_tree "${d}" > /dev/null 2>&1 || rc=$?
    _expect "$1" "$2" "${rc}"
  }
  _pin_case() {  # <name> <want-rc> <pin lines>...
    local d="${tmp}/p${checked}" rc=0
    _pin "${d}" "${@:3}"
    _wf "${d}" ci.yml "${setup[@]}" "${pinned}" "${verified[@]}"
    check_tree "${d}" > /dev/null 2>&1 || rc=$?
    _expect "$1" "$2" "${rc}"
  }

  echo "check_flutter_pinned.sh --self-test"
  _case 'a pinned and verified Setup Flutter passes' 0 "${setup[@]}" "${pinned}" "${verified[@]}"
  _case 'a step with no flutter-version fails F1' 1 "${setup[@]}" "${verified[@]}"
  _case 'a literal version fails F1' 1 "${setup[@]}" "          flutter-version: 3.50.3" "${verified[@]}"
  _case 'no verify after it fails F2' 1 "${setup[@]}" "${pinned}" "      - name: Build" "        run: flutter build apk"
  _case 'a verify two steps later fails F2' 1 "${setup[@]}" "${pinned}" "      - run: true" "${verified[@]}"
  _case 'a verify only in a comment fails F2' 1 "${setup[@]}" "${pinned}" "      - name: x" "        # run: ${VERIFY_RUN}" "        run: true"
  _case 'a verify with an inline run passes' 0 "${setup[@]}" "${pinned}" "      - run: ${VERIFY_RUN}"
  _case 'the pin after a comment line in the step passes' 0 "${setup[@]}" "          # pinned" "${pinned}" "${verified[@]}"
  _case 'a Setup Flutter that is the last step fails F2' 1 "${setup[@]}" "${pinned}"
  _case 'a verify by a path relative to the step'"'"'s directory fails F2' 1 "${setup[@]}" "${pinned}" \
    "      - run: bash scripts/ci/check_flutter_pinned.sh --verify"
  local gated=("    steps:" "      - name: Setup Flutter" "        if: env.MODE == 'build'"
               "        uses: subosito/flutter-action@${rev} # v2.24.0" "        with:" "          channel: stable")
  _case 'a verify under the Setup step'"'"'s condition passes' 0 "${gated[@]}" "${pinned}" \
    "      - name: Verify" "        if: env.MODE == 'build'" "        run: ${VERIFY_RUN}"
  _case 'a verify with no condition after a conditional Setup fails F2' 1 "${gated[@]}" "${pinned}" "${verified[@]}"
  _case 'a conditional verify after an unconditional Setup fails F2' 1 "${setup[@]}" "${pinned}" \
    "      - name: Verify" "        if: always()" "        run: ${VERIFY_RUN}"
  _case 'a Setup Flutter in a comment is not a step' 2 "      # uses: subosito/flutter-action@${rev}"
  _case "coverage's own pin outside coverage.yml fails" 1 "${setup[@]}" "          flutter-version: ${COVERAGE_PIN}" "${verified[@]}"
  local d="${tmp}/cov" rc=0
  _pin "${d}" "${good[@]}"
  _wf "${d}" coverage.yml "${setup[@]}" "          flutter-version: ${COVERAGE_PIN}" "      - run: flutter test"
  check_tree "${d}" > /dev/null 2>&1 || rc=$?
  _expect "coverage.yml's own pin passes" 0 "${rc}"

  _pin_case 'a pin file with a declined release passes' 0 "${good[@]}" "# why" "# review-by: 2027-03-01" "HAVEN_FLUTTER_DECLINED=3.50.4"
  _pin_case 'a missing revision is refused' 2 "HAVEN_FLUTTER_VERSION=3.50.3"
  _pin_case 'two versions are refused' 2 "${good[@]}" "HAVEN_FLUTTER_VERSION=3.50.2"
  _pin_case 'a short revision is refused' 2 "HAVEN_FLUTTER_VERSION=3.50.3" "HAVEN_FLUTTER_REVISION=${rev:0:12}"
  _pin_case 'a channel name for a version is refused' 2 "HAVEN_FLUTTER_VERSION=stable" "HAVEN_FLUTTER_REVISION=${rev}"
  _pin_case 'any other line is refused' 2 "${good[@]}" "export PATH=/tmp"
  _pin_case 'declining the pinned release is refused' 2 "${good[@]}" "HAVEN_FLUTTER_DECLINED=3.50.3"

  _pin "${tmp}/pin" "${good[@]}"
  mkdir -p "${tmp}/bin"
  cat > "${tmp}/bin/flutter" <<'EOF'
#!/usr/bin/env bash
[[ "$*" == "--version --machine" ]] || exit 97
[[ -n "${BANNER:-}" ]] && echo "${BANNER}"
printf '{"frameworkVersion":"%s","frameworkRevision":"%s"}\n' "${FV}" "${FR}"
EOF
  chmod +x "${tmp}/bin/flutter"
  _verify() {  # <name> <want-rc> <version> <revision> [banner]
    local rc=0
    (PATH="${tmp}/bin:${PATH}" FV="$3" FR="$4" BANNER="${5:-}" verify "${tmp}/pin/${PIN_FILE}") > /dev/null 2>&1 || rc=$?
    _expect "$1" "$2" "${rc}"
  }
  _verify 'the pinned SDK verifies' 0 3.50.3 "${rev}"
  _verify 'a banner before the JSON is skipped' 0 3.50.3 "${rev}" "Welcome to Flutter!"
  _verify 'another version fails' 1 3.50.2 "${rev}"
  _verify 'the pinned version at another revision fails' 1 3.50.3 "${rev/4/5}"
  _verify 'no answer fails' 1 "" ""

  if (( checked != 28 )); then echo "  FAIL every case ran: ${checked} of 28"; fails=$(( fails + 1 )); fi
  if (( fails )); then echo "self-test: ${fails} case(s) failed"; return 2; fi
  echo "self-test: all cases passed"
}

case "${1:-}" in
  --self-test) self_test ;;
  --env)
    check_pin "${REPO_ROOT}/${PIN_FILE}"
    : "${GITHUB_ENV:?--env writes to \$GITHUB_ENV}"
    printf 'HAVEN_FLUTTER_VERSION=%s\n' "$(pin_field "${REPO_ROOT}/${PIN_FILE}" HAVEN_FLUTTER_VERSION)" >> "${GITHUB_ENV}"
    ;;
  --verify) verify "${REPO_ROOT}/${PIN_FILE}" ;;
  -*) err "unknown option '$1'"; exit 2 ;;
  *) check_tree "${1:-${REPO_ROOT}}" ;;
esac
