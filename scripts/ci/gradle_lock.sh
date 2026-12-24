#!/usr/bin/env bash
#
# haven/android/app/gradle.lockfile: written, and held to what this tree
# resolves to.
#
# ## What the lock is
#
# haven/android/app/build.gradle.kts locks the app's releaseRuntimeClasspath,
# STRICT, with `io.flutter:*` left to scripts/ci/flutter_pin.env. That
# configuration is every Maven module the release APK packages, each plugin's
# included (the Flutter Gradle plugin adds them per build type), so a release
# takes no version nobody committed and dependency_audit.py has a list to judge.
#
# ## Why it must be checked, not only enforced
#
# STRICT fails a build that resolves a module the lock does not list, one the
# lock lists that it no longer resolves, and one the app itself declares above
# its locked version. It does NOT fail a plugin that bumps a dependency the lock
# holds: the lock's `strictly` constraint pins it back down, the build is green
# and the APK ships the old version (reproduced on Gradle 9.9.4). So `check`
# re-writes the lock from nothing and compares it with the committed one.
#
# It is written only through `:app:havenResolveLock`
# (gradle-lock-settings.init.gradle.kts), which resolves the one locked
# configuration non-leniently, so the check needs the network only for what
# that configuration lacks. The lockfile's own header suggests
# `:app:dependencies --write-locks`, a report task that resolves leniently:
# it exits 0 over a module it could not resolve, and writes a lock without it.
# The lock is deleted before the resolution, because `--write-locks` leaves an
# unresolved configuration's lock untouched: a resolution that never reached
# the configuration would otherwise leave the committed lock in place, and the
# comparison would pass.
#
# Two passes, because the lock a fresh resolution writes is not one STRICT
# accepts: enforcing it pulls into the graph a module the unlocked resolution
# drops (kotlin-stdlib-common 2.4.21, through kotlin-stdlib's constraints; a
# POM-only module with no artifact), and the build fails on it (measured,
# Gradle 9.9.4). So the second pass resolves under the first pass's lock with
# `--update-locks` naming no module: every version stays as the fresh
# resolution chose it, and the lock gains what enforcing it brings in.
#
# Neither pass can see a build file that changes the locking itself (widens the
# ignored set, turns STRICT off): the lock written and the lock committed then
# agree. So the same init script fails both resolutions unless the settings
# Gradle applied are the committed ones, and `check` proves that assertion
# still refuses on a throwaway build of its own (the canary), whose four
# drifted builds must each fail and whose committed one must pass.
#
# A dynamic version (`1.+`, a range) anywhere in the graph would make the check
# fail when upstream publishes a release that matches it. The graph holds none.
#
# The Flutter SDK must be the pin: the Flutter Gradle plugin and every plugin's
# Gradle build come with it, so another Flutter can lock other versions.
#
# ## Where it runs
#
# `check`: android-gradle-deps.yml, after the run's dependency set is packed
# and before it is uploaded, in the Gradle home that set was made in, so it
# goes online only for what the set lacks (a stale lock's newer versions); and
# release-build.yml's Android job, before its build. Each
# uploads the fresh lock as the artifact `gradle-lockfile` when they differ, so
# a lock can be adopted with no local toolchain. `write`:
# dependabot-lockfile-sync.yml, on a Dependabot bump of pubspec.lock or a
# Gradle file, since Dependabot's own Gradle updater cannot configure this build
# (it has no Flutter SDK) and leaves the lock as it was; and a developer
# (haven/DEVELOPMENT.md).
#
# Usage:
#   gradle_lock.sh write [gradle args...]          re-write the lock in place
#   gradle_lock.sh check <dir> [gradle args...]    re-write it and compare; a
#                                                  fresh lock that differs is
#                                                  left in <dir>, the committed
#                                                  one always restored
#   gradle_lock.sh --self-test
#
# Gradle args go to the resolution (a local mirror's init script, say).
#
# Exit codes:
#   0  written, or the committed lock is what the tree resolves to
#   1  the lock is stale, or the resolution failed or wrote no lock
#   2  wrong arguments, no lock to check, a Flutter that is not the pin, or the
#      self-test failed

set -euo pipefail

readonly SCRIPT_NAME="gradle_lock.sh"
readonly RC_BROKEN=2
readonly SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

readonly LOCK="haven/android/app/gradle.lockfile"
readonly SETTINGS_INIT="${SCRIPT_DIR}/gradle-lock-settings.init.gradle.kts"
readonly LOCKED_CONFIGURATION="releaseRuntimeClasspath"
readonly NO_MODULE="haven.gradle-lock:none"
readonly ARTIFACT="gradle-lockfile"
# The deps job's budget for its own online resolution (gradle_deps.sh), for the
# same reason: this is one full online resolution, not a lane's build.
readonly BUDGET_SECS=900
readonly MAX_ATTEMPTS=12

log() { printf '[%s] %s\n' "${SCRIPT_NAME}" "$*"; }
err() { printf '[%s] %s\n' "${SCRIPT_NAME}" "$*" >&2; }

# The calls the self-test replaces.
retry_wrapper() { printf '%s' "${SCRIPT_DIR}/build_apk_with_retry.sh"; }
verify_flutter() { bash "${SCRIPT_DIR}/check_flutter_pinned.sh" --verify; }
configure_tree() { (cd "${REPO_ROOT}/haven" && flutter build apk --config-only); }

# A retry budget of the check's own (write_lock's state file), so the per-run
# budget a later build in the same job reads is not spent here.
resolve() { # <lock-mode args...> [gradle args...]
  HAVEN_BUILD_RETRY_BUDGET_SECS="${BUDGET_SECS}" HAVEN_BUILD_MAX_ATTEMPTS="${MAX_ATTEMPTS}" \
    bash "$(retry_wrapper)" --resolve-lock --no-daemon "$@"
}

canary_gradle() { # <project dir> — the Gradle the check ran, offline, on a throwaway build
  "${REPO_ROOT}/haven/android/gradlew" -p "$1" --offline --no-daemon -I "${SETTINGS_INIT}" :app:havenResolveLock
}

locked() { # <lock> — it holds lock state for the locked configuration
  [[ -f "$1" ]] && grep -qE "^[^#=]+:[^#=]+:[^#=]+=([^,]+,)*${LOCKED_CONFIGURATION}(,|$)" "$1"
}

# The canary's builds: the app's locking as committed, and four drifts the
# assertion must refuse, each spelled as a build file could. No dependency, so
# each resolves offline in seconds.
readonly CANARY_CASES="committed lenient widened deactivated elsewhere"

write_canary() { # <dir>
  local d="$1" c drift
  for c in ${CANARY_CASES}; do
    mkdir -p "${d}/${c}/app"
    printf 'rootProject.name = "haven-lock-canary"\ninclude(":app")\n' > "${d}/${c}/settings.gradle.kts"
    : > "${d}/${c}/build.gradle.kts"
    printf 'empty=releaseRuntimeClasspath\n' > "${d}/${c}/app/gradle.lockfile"
    case "${c}" in
      committed) drift='' ;;
      lenient) drift='afterEvaluate { dependencyLocking.getLockMode().set(LockMode.LENIENT) }' ;;
      widened) drift=''; printf 'rootProject.allprojects { dependencyLocking { ignoredDependencies.add("ex:*") } }\n' > "${d}/${c}/build.gradle.kts" ;;
      deactivated) drift='configurations.named("releaseRuntimeClasspath") { resolutionStrategy.deactivateDependencyLocking() }' ;;
      elsewhere) drift='dependencyLocking.lockFile.set(file("elsewhere.lockfile"))'; cp "${d}/${c}/app/gradle.lockfile" "${d}/${c}/app/elsewhere.lockfile" ;;
    esac
    cat > "${d}/${c}/app/build.gradle.kts" <<EOF
configurations.create("releaseRuntimeClasspath")
dependencyLocking {
    lockMode = LockMode.STRICT
    ignoredDependencies.add("io.flutter:*")
}
configurations.matching { it.name == "releaseRuntimeClasspath" }.configureEach {
    resolutionStrategy.activateDependencyLocking()
}
${drift}
EOF
  done
}

# judge_canary <rc> <output> per case, in CANARY_CASES order — apart from the
# Gradle calls, so the self-test holds it to both directions.
judge_canary() {
  local ok=0 c want
  for c in ${CANARY_CASES}; do
    case "${c}" in
      committed) want='' ;;
      lenient) want='lockMode is LENIENT, not STRICT' ;;
      widened) want='ignoredDependencies is [ex:*, io.flutter:*], not exactly [io.flutter:*]' ;;
      deactivated) want='dependency locking is not active on it' ;;
      elsewhere) want='the lock is read from ' ;;
    esac
    if [[ -z "${want}" ]]; then
      if [[ "$1" != 0 ]]; then
        printf '::error::the lock-settings canary'"'"'s committed build failed, so the assertion cannot tell a drift from the settings build.gradle.kts declares:\n' >&2
        printf '%s\n' "$2" | tail -n 25 | sed 's/^/    | /' >&2
        ok=1
      fi
    elif [[ "$1" == 0 || "$2" != *"dependency lock settings for :app 'releaseRuntimeClasspath' are not the committed ones"*"${want}"* ]]; then
      printf '::error::the lock-settings canary'"'"'s %s build was not refused for "%s", so gradle-lock-settings.init.gradle.kts no longer holds the locking it exists to hold:\n' "${c}" "${want}" >&2
      printf '%s\n' "$2" | tail -n 25 | sed 's/^/    | /' >&2
      ok=1
    fi
    shift 2
  done
  return "${ok}"
}

run_canary() {
  local d c rc out args=()
  d="$(mktemp -d)"
  write_canary "${d}"
  for c in ${CANARY_CASES}; do
    rc=0; out="$(canary_gradle "${d}/${c}" 2>&1)" || rc=$?
    args+=("${rc}" "${out}")
  done
  rm -rf "${d}"
  judge_canary "${args[@]}"
}

# write_lock [gradle args...] — the lock, from nothing. The caller restores it
# on failure.
write_lock() {
  local rc=0
  HAVEN_BUILD_RETRY_STATE="$(mktemp)"
  export HAVEN_BUILD_RETRY_STATE
  write_lock_passes "$@" || rc=$?
  rm -f "${HAVEN_BUILD_RETRY_STATE}"
  return "${rc}"
}

write_lock_passes() {
  local lock="${REPO_ROOT}/${LOCK}" pass
  verify_flutter || { err "refusing to write the lock with a Flutter SDK that is not scripts/ci/flutter_pin.env's."; return "${RC_BROKEN}"; }
  configure_tree || { err "flutter build apk --config-only failed; the Android project cannot be configured."; return 1; }
  rm -f "${lock}"
  for pass in --write-locks "--update-locks ${NO_MODULE}"; do
    # shellcheck disable=SC2086  # the pass is one or two Gradle words
    resolve ${pass} "$@" || { err "the resolution (${pass}) failed (Gradle's error is above); no lock was written."; return 1; }
    locked "${lock}" || { err "the resolution (${pass}) wrote no ${LOCKED_CONFIGURATION} lock state, so Gradle never resolved it: nothing was locked."; return 1; }
  done
}

write() { # [gradle args...]
  local lock="${REPO_ROOT}/${LOCK}" kept="" rc=0
  if [[ -f "${lock}" ]]; then kept="$(mktemp)"; cp "${lock}" "${kept}"; fi
  write_lock "$@" || rc=$?
  if (( rc != 0 )) && [[ -n "${kept}" ]]; then cp "${kept}" "${lock}"; fi
  rm -f "${kept}"
  (( rc == 0 )) && log "wrote ${LOCK} ($(grep -cE '^[^#=]+:[^#=]+:[^#=]+=' "${lock}") locked module(s))."
  return "${rc}"
}

check() { # <dir> [gradle args...]
  local out="$1" lock="${REPO_ROOT}/${LOCK}" committed rc=0 canary_rc=0 adopt
  shift
  [[ -f "${lock}" ]] || { err "${LOCK} is missing; there is no lock to check."; return "${RC_BROKEN}"; }
  committed="$(mktemp)"
  cp "${lock}" "${committed}"
  write_lock "$@" || rc=$?
  # The comparison runs whatever the canary says, so a stale lock is still
  # left to upload.
  if (( rc == 0 )); then run_canary || canary_rc=1; fi
  if (( rc == 0 )) && ! cmp -s "${committed}" "${lock}"; then
    mkdir -p "${out}"
    cp "${lock}" "${out}/gradle.lockfile"
    diff -u --label "committed ${LOCK}" --label "resolved afresh" "${committed}" "${lock}" || true
    if [[ -n "${GITHUB_RUN_ID:-}" ]]; then
      adopt="this run uploads it as the artifact ${ARTIFACT}: \`gh run download ${GITHUB_RUN_ID} -n ${ARTIFACT} -D haven/android/app\`, then commit it"
    else
      adopt="it is ${out}/gradle.lockfile; copy it over ${LOCK} and commit it"
    fi
    printf '::error::%s is not what this tree resolves to afresh (the diff above, committed lines first). A stale lock pins a dependency down without failing any build, so nothing is built from it. To adopt the fresh lock, %s, or run scripts/ci/gradle_lock.sh write with the pinned Flutter (haven/DEVELOPMENT.md). Every version in the diff ships in the release APK: review it as a dependency change.\n' \
      "${LOCK}" "${adopt}" >&2
    rc=1
  fi
  cp "${committed}" "${lock}"
  rm -f "${committed}"
  (( rc == 0 )) && log "${LOCK} is what this tree resolves to afresh."
  (( rc == 0 && canary_rc != 0 )) && rc=1
  return "${rc}"
}

# ---------------------------------------------------------------------------
# Self-test: hermetic. A throwaway tree, the Gradle resolution replaced by a
# fake that writes what each fixture says Gradle would, and a stub `flutter`
# for the pin. No network, no Gradle.
# ---------------------------------------------------------------------------
readonly SELF_TEST_FIXTURES=14

run_self_test() {
  local tmp ran=0 failures=0 rc out pin_version pin_revision
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" EXIT
  _fail() { echo "SELF-TEST FAIL ($1): $2" >&2; failures=1; }
  pin_version="$(sed -n 's/^HAVEN_FLUTTER_VERSION=//p' "${SCRIPT_DIR}/flutter_pin.env")"
  pin_revision="$(sed -n 's/^HAVEN_FLUTTER_REVISION=//p' "${SCRIPT_DIR}/flutter_pin.env")"

  # The stub `flutter` answers the pin check with FV's version (the pin's by
  # default) and refuses anything else: configure_tree is replaced below.
  mkdir -p "${tmp}/bin"
  cat > "${tmp}/bin/flutter" <<EOF
#!/usr/bin/env bash
[[ "\$*" == "--version --machine" ]] || { echo "stub flutter: unexpected argv \$*" >&2; exit 97; }
printf '{"frameworkVersion":"%s","frameworkRevision":"%s"}\n' "\${FV:-${pin_version}}" "${pin_revision}"
EOF
  chmod +x "${tmp}/bin/flutter"

  # What Gradle writes, as measured: the fresh pass a lock without the module
  # enforcing it brings in, the second pass the lock with it.
  local fresh="# Gradle header
androidx.core:core:1.13.1=releaseRuntimeClasspath
ex:a:1.0=releaseRuntimeClasspath
empty="
  local enforced="ex:enforced-only:1.0=releaseRuntimeClasspath"
  local committed="${fresh/empty=/${enforced}
empty=}"
  local bumped="${committed/ex:a:1.0/ex:a:1.1}"
  local tree="${tmp}/tree" outdir="${tmp}/out"

  # _run <mode> <fake> [script args...] — one entry point call against a fresh
  # tree holding the committed lock. The fake resolution, per pass: `same`
  # writes the fresh lock, then adds the enforced module to what is there;
  # `bumped` the same one version up; `none` writes nothing (and leaves
  # whatever is there); `unlocked` a lock without the configuration's state;
  # `fail` fails; `failupdate` fails the second pass only. Each call's argv is
  # appended to ${tmp}/argv and its retry budget file to ${tmp}/budget. The
  # canary is replaced too: it records that it ran and answers CANARY_RC.
  _run() {
    local mode="$1" fake="$2"; shift 2
    rm -rf "${tree}" "${outdir}" "${tmp}/argv" "${tmp}/budget" "${tmp}/canary"
    mkdir -p "${tree}/$(dirname "${LOCK}")"
    printf '%s\n' "${committed}" > "${tree}/${LOCK}"
    rc=0
    out="$(
      export PATH="${tmp}/bin:${PATH}" FAKE="${fake}" TMPD="${tmp}" FRESH="${fresh}" ENFORCED="${enforced}"
      REPO_ROOT="${tree}"
      configure_tree() { :; }
      run_canary() { : > "${TMPD}/canary"; return "${CANARY_RC:-0}"; }
      resolve() {
        printf '%s\n' "$*" >> "${TMPD}/argv"
        printf '%s\n' "${HAVEN_BUILD_RETRY_STATE:-}" >> "${TMPD}/budget"
        local lock="${REPO_ROOT}/${LOCK}"
        case "${FAKE}:$1" in
          same:--write-locks|failupdate:--write-locks) printf '%s\n' "${FRESH}" > "${lock}" ;;
          bumped:--write-locks) printf '%s\n' "${FRESH/ex:a:1.0/ex:a:1.1}" > "${lock}" ;;
          same:--update-locks|bumped:--update-locks) sed -i "/^empty=/i ${ENFORCED}" "${lock}" ;;
          none:*) ;;
          unlocked:*) printf '# Gradle header\nempty=releaseRuntimeClasspath\n' > "${lock}" ;;
          fail:*|failupdate:--update-locks) return 1 ;;
        esac
      }
      "${mode}" "$@" 2>&1
    )" || rc=$?
  }
  _passes() { [[ "$(cat "${tmp}/argv" 2>/dev/null)" == "$1" ]]; }
  _lock_is() { [[ "$(cat "${tree}/${LOCK}" 2>/dev/null)" == "$1" ]]; }

  # (1) A lock that is what the tree resolves to passes, is left as it was,
  #     and leaves nothing to adopt.
  ran=$(( ran + 1 ))
  _run check same "${outdir}" -I m.gradle.kts
  local budget_first budget_count
  budget_first="$(head -n 1 "${tmp}/budget" 2>/dev/null)"; budget_count="$(sort -u "${tmp}/budget" 2>/dev/null | wc -l)"
  if (( rc != 0 )) || ! _lock_is "${committed}" || [[ -e "${outdir}" ]] || [[ "${out}" == *"::error::"* ]] \
     || ! _passes "--write-locks -I m.gradle.kts
--update-locks ${NO_MODULE} -I m.gradle.kts" || [[ ! -e "${tmp}/canary" ]]; then
    _fail 1 "a fresh lock must pass, unchanged, with nothing to adopt, after a fresh pass and one under its own lock, each with the caller's args, and the canary run; got rc=${rc}, passes '$(cat "${tmp}/argv" 2>/dev/null)': ${out}"
  fi
  # Both passes charge one budget of the check's own, gone after it: never the
  # per-run file a later build in the job reads.
  if [[ -z "${budget_first}" || "${budget_count}" != 1 || "${budget_first}" == *haven-build-retry-budget* || -e "${budget_first}" ]]; then
    _fail 1 "both passes must share one retry budget file of the check's own, deleted after it; got '$(paste -sd' ' "${tmp}/budget" 2>/dev/null)'"
  fi

  # (2) The mutation canary: a lock one version behind what the tree resolves
  #     to fails, names the artifact and how to adopt it, shows the diff,
  #     leaves the fresh lock to upload and restores the committed one.
  ran=$(( ran + 1 ))
  GITHUB_RUN_ID=4242 _run check bumped "${outdir}"
  if (( rc != 1 )) || ! _lock_is "${committed}" \
     || [[ "$(cat "${outdir}/gradle.lockfile" 2>/dev/null)" != "${bumped}" ]] \
     || [[ "${out}" != *"::error::${LOCK} is not what this tree resolves to afresh"* ]] \
     || [[ "${out}" != *"gh run download 4242 -n ${ARTIFACT} -D haven/android/app"* ]] \
     || [[ "${out}" != *"-ex:a:1.0=releaseRuntimeClasspath"* || "${out}" != *"+ex:a:1.1=releaseRuntimeClasspath"* ]] \
     || [[ "${out}" == *"-${enforced}"* ]]; then
    _fail 2 "a stale lock must fail with the diff and the adoption command, leave the fresh lock in <dir> and restore the committed one; got rc=${rc}: ${out}"
  fi

  # (3) Off CI the error points at the fresh lock on disk.
  ran=$(( ran + 1 ))
  GITHUB_RUN_ID="" _run check bumped "${outdir}"
  if (( rc != 1 )) || [[ "${out}" != *"it is ${outdir}/gradle.lockfile"* ]]; then
    _fail 3 "off CI a stale lock's error must name the fresh lock's path; got rc=${rc}: ${out}"
  fi

  # (4) A resolution that writes nothing fails: the lock is deleted first, so
  #     a run that never reached the configuration cannot leave the committed
  #     lock there to compare equal.
  ran=$(( ran + 1 ))
  _run check none "${outdir}"
  if (( rc != 1 )) || ! _lock_is "${committed}" || [[ -e "${outdir}" ]] || [[ "${out}" != *"wrote no ${LOCKED_CONFIGURATION} lock state"* ]]; then
    _fail 4 "a resolution that writes no lock must fail and restore the committed one; got rc=${rc}: ${out}"
  fi

  # (5) So does one whose lock holds no state for the locked configuration.
  ran=$(( ran + 1 ))
  _run check unlocked "${outdir}"
  if (( rc != 1 )) || ! _lock_is "${committed}" || [[ "${out}" != *"wrote no ${LOCKED_CONFIGURATION} lock state"* ]]; then
    _fail 5 "a lock with no ${LOCKED_CONFIGURATION} state must fail; got rc=${rc}: ${out}"
  fi

  # (6) A failed resolution fails, and the committed lock is put back.
  ran=$(( ran + 1 ))
  _run check fail "${outdir}"
  if (( rc != 1 )) || ! _lock_is "${committed}" || [[ -e "${outdir}" ]]; then
    _fail 6 "a failed resolution must fail and restore the committed lock; got rc=${rc}: ${out}"
  fi

  # (7) A Flutter that is not the pin is refused before anything resolves,
  #     through the real pin check, in both modes.
  ran=$(( ran + 1 ))
  local mode
  for mode in check write; do
    if [[ "${mode}" == check ]]; then FV=0.0.1 _run check bumped "${outdir}"; else FV=0.0.1 _run write bumped; fi
    if (( rc != RC_BROKEN )) || [[ -e "${tmp}/argv" ]] || ! _lock_is "${committed}"; then
      _fail 7 "${mode} with Flutter 0.0.1 must be refused with rc ${RC_BROKEN}, resolving nothing; got rc=${rc}: ${out}"
    fi
  done

  # (8) write re-writes the lock in place.
  ran=$(( ran + 1 ))
  _run write bumped
  if (( rc != 0 )) || ! _lock_is "${bumped}"; then
    _fail 8 "write must leave the freshly resolved lock in place; got rc=${rc}: ${out}"
  fi

  # (9) A write that fails, or writes nothing, keeps the previous lock.
  ran=$(( ran + 1 ))
  local fake
  for fake in fail none; do
    _run write "${fake}"
    if (( rc != 1 )) || ! _lock_is "${committed}"; then
      _fail 9 "a write whose resolution is '${fake}' must fail and keep the previous lock; got rc=${rc}: ${out}"
    fi
  done

  # (10) A second pass that fails fails the whole, the first pass's lock never
  #      standing in for the one the build is held to.
  ran=$(( ran + 1 ))
  for mode in check write; do
    if [[ "${mode}" == check ]]; then _run check failupdate "${outdir}"; else _run write failupdate; fi
    if (( rc != 1 )) || ! _lock_is "${committed}" || [[ -e "${outdir}" ]]; then
      _fail 10 "${mode} whose second pass fails must fail and keep the committed lock; got rc=${rc}: ${out}"
    fi
  done

  # (11) A canary that fails fails the check, however fresh the lock; and a
  #      stale lock is still compared and left to upload beside it.
  ran=$(( ran + 1 ))
  CANARY_RC=1 _run check same "${outdir}"
  if (( rc != 1 )) || ! _lock_is "${committed}" || [[ -e "${outdir}" ]]; then
    _fail 11 "a failed canary must fail a check whose lock is fresh; got rc=${rc}: ${out}"
  fi
  CANARY_RC=1 _run check bumped "${outdir}"
  if (( rc != 1 )) || [[ "$(cat "${outdir}/gradle.lockfile" 2>/dev/null)" != "${bumped}" ]] || [[ "${out}" != *"is not what this tree resolves to afresh"* ]]; then
    _fail 11 "a failed canary must not stop a stale lock being reported and left to upload; got rc=${rc}: ${out}"
  fi

  # (12) The canary's judgement, both ways: what Gradle 9.9.4 printed for each
  #      build (measured on the real canary) passes; the committed build
  #      failing, any drifted build passing, or refused for another reason
  #      fails.
  ran=$(( ran + 1 ))
  local refusal="Haven's dependency lock settings for :app 'releaseRuntimeClasspath' are not the committed ones: "
  local -a good=(0 "BUILD SUCCESSFUL in 4s"
    1 "${refusal}lockMode is LENIENT, not STRICT. Something in the build"
    1 "${refusal}ignoredDependencies is [ex:*, io.flutter:*], not exactly [io.flutter:*]. Something in the build"
    1 "${refusal}dependency locking is not active on it. Something in the build"
    1 "${refusal}the lock is read from /x/app/elsewhere.lockfile, not app/gradle.lockfile. Something in the build")
  judge_canary "${good[@]}" 2>/dev/null || _fail 12 "the measured canary outputs must be judged sound"
  local i bad
  for i in 0 2 4 6 8; do
    bad=("${good[@]}")
    if (( i == 0 )); then bad[0]=1; else bad[i]=0; fi
    judge_canary "${bad[@]}" 2>/dev/null && _fail 12 "a canary whose case $(( i / 2 )) flipped its exit must be judged unsound"
    bad=("${good[@]}")
    (( i == 0 )) && continue
    bad[i+1]="Could not resolve all files for configuration ':app:releaseRuntimeClasspath'."
    judge_canary "${bad[@]}" 2>/dev/null && _fail 12 "a drifted canary build refused for another reason (case $(( i / 2 ))) must be judged unsound"
  done

  # (13) There must be a lock to check.
  ran=$(( ran + 1 ))
  rm -rf "${tree}"; mkdir -p "${tree}"
  rc=0; (REPO_ROOT="${tree}"; check "${outdir}") >/dev/null 2>&1 || rc=$?
  (( rc == RC_BROKEN )) || _fail 13 "a tree with no lock must be refused with rc ${RC_BROKEN}; got rc=${rc}"

  # (14) The real resolution: the retry wrapper's --resolve-lock (the
  #      settings init script's non-lenient :app:havenResolveLock), without a
  #      daemon, with the deps job's budget, then the pass's lock mode and the
  #      caller's Gradle args. The assertion's refusals are the canary's to
  #      prove, on real Gradle; here it must name the settings
  #      build.gradle.kts declares.
  ran=$(( ran + 1 ))
  cat > "${tmp}/wrapper" <<'EOF'
#!/usr/bin/env bash
printf '%s|%s|%s\n' "$*" "${HAVEN_BUILD_RETRY_BUDGET_SECS}" "${HAVEN_BUILD_MAX_ATTEMPTS}" > "${WRAPPER_LOG}"
EOF
  rc=0
  (retry_wrapper() { printf '%s' "${tmp}/wrapper"; }; WRAPPER_LOG="${tmp}/wrapper.log" resolve --write-locks -I mirror.init.gradle.kts) || rc=$?
  if (( rc != 0 )) || [[ "$(cat "${tmp}/wrapper.log" 2>/dev/null)" != "--resolve-lock --no-daemon --write-locks -I mirror.init.gradle.kts|${BUDGET_SECS}|${MAX_ATTEMPTS}" ]]; then
    _fail 14 "the resolution must be the wrapper's --resolve-lock --no-daemon (the lock-settings init script's task), the pass's mode, the caller's args and a ${BUDGET_SECS} s / ${MAX_ATTEMPTS}-attempt budget; got rc=${rc}, '$(cat "${tmp}/wrapper.log" 2>/dev/null)'"
  fi
  if ! grep -qF 'setOf("io.flutter:*")' "${SETTINGS_INIT}" || ! grep -qF 'mode != LockMode.STRICT' "${SETTINGS_INIT}" \
     || ! grep -qF 'ignoredDependencies.add("io.flutter:*")' "${REPO_ROOT}/haven/android/app/build.gradle.kts" \
     || ! grep -qF 'lockMode = LockMode.STRICT' "${REPO_ROOT}/haven/android/app/build.gradle.kts"; then
    _fail 14 "${SETTINGS_INIT} must require what haven/android/app/build.gradle.kts declares: STRICT, exactly io.flutter:* ignored"
  fi

  if (( failures )); then
    echo "${SCRIPT_NAME}: SELF-TEST FAILED" >&2
    return 1
  fi
  if (( ran != SELF_TEST_FIXTURES )); then
    echo "${SCRIPT_NAME}: SELF-TEST FAILED — ran ${ran} fixture(s), expected exactly ${SELF_TEST_FIXTURES}" >&2
    return 1
  fi
  echo "${SCRIPT_NAME}: self-test passed (${ran}/${SELF_TEST_FIXTURES} fixtures: a fresh lock passes untouched with nothing to adopt, after a fresh pass and one under its own lock; a stale one fails with its diff and the command that adopts it from the run's artifact, or off CI its path, leaving the fresh lock to upload and the committed one restored; a resolution that writes nothing or no ${LOCKED_CONFIGURATION} state fails, which only deleting the lock first makes visible, and so does a failed one, each restoring the committed lock; a Flutter that is not the pin is refused before anything resolves; write re-writes in place and keeps the previous lock when it fails; a failed second pass fails both modes; a failed settings canary fails the check without hiding a stale lock, and its judgement refuses the committed build failing and any drifted build passing or refused for another reason; both passes charge one budget of the check's own; a tree with no lock is refused; the resolution is the retry wrapper's --resolve-lock, with no daemon and the deps job's budget, and the assertion requires what build.gradle.kts declares)."
}

case "${1:-}" in
  --self-test) [[ $# -eq 1 ]] || { err "usage: ${SCRIPT_NAME} --self-test"; exit "${RC_BROKEN}"; }; run_self_test ;;
  write) shift; write "$@" ;;
  check) [[ $# -ge 2 ]] || { err "usage: ${SCRIPT_NAME} check <dir> [gradle args...]"; exit "${RC_BROKEN}"; }; shift; check "$@" ;;
  *) err "usage: ${SCRIPT_NAME} write [gradle args...] | check <dir> [gradle args...] | --self-test"; exit "${RC_BROKEN}" ;;
esac
