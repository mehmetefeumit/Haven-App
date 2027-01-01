#!/usr/bin/env bash
# CI guard: SQLCipher's native logger and its statement tracer are compiled out
# of every shipped binary (Security Rule 15).
#
# SQLCipher logs to logcat (tag `sqlcipher`), os_log or stderr, beneath every
# Haven log filter, and its lines carry page numbers, pointers, error codes and
# database filenames. `-DSQLCIPHER_OMIT_LOG` removes the logger's code and its
# format strings (libsqlite3-sys-0.30.1 sqlcipher/sqlite3.c:106863,109827,
# 109915), so no later `PRAGMA cipher_log` can switch it back on. Its
# `cipher_profile` tracer writes every statement's SQL to the same sinks; it
# sits behind SQLite's own trace guard, so `-DSQLITE_OMIT_TRACE` removes it and
# the pragma then fails (sqlite3.c:109769-109817; 5ae7fdf :113244-113292).
#
# The flags reach the build two ways, and this guard holds both:
#   * the root .cargo/config.toml `[env]`, which cargo finds from the working
#     directory — every cargo run inside this repository;
#   * haven/rust_builder/cargokit.yaml, because cargokit runs cargo from a
#     temporary directory (Xcode's TARGET_TEMP_DIR on iOS) where the root config
#     is not discovered. Proved on a host build from outside the tree: the root
#     config's value did not reach the build script, the `--config` flags did.
#
# SQLITE_OMIT_TRACE also removes `sqlite3_trace_v2`, which MDK's store calls
# through rusqlite at every close, to clear a tracer. Thin LTO cannot drop a
# call that is reached, so haven-core's build script links a definition that
# does nothing (haven-core/native/sqlite3_trace_v2.c): without it a test
# executable does not link and a shared library links but cannot be loaded.
# It is linked whole because nothing in haven-core refers to it: GNU ld then
# leaves such a member out, which fails the link or, in a build that has lost
# the flag, links SQLite's own tracer with no error; whole, that build fails
# on the duplicate symbol. All of it was seen with lld and GNU ld on Linux;
# the NDK's linker and Apple's first meet it in CI, and no lane links with
# MSVC's. Nothing links a static library when it is built, so the artifact
# mode reads its symbols instead. `sqlite3_trace` and `sqlite3_profile` stay
# undefined: nothing calls them.
#
# Both podspecs still build with thin LTO. It was what dropped rusqlite 0.40's
# unreached wrappers from the pods' `-force_load` link (CI run 41108434005) and
# no longer decides that link; the line is held because no Apple link has been
# made without it.
#
# The device lanes provide the stimulus the runtime scanner's S-SQLC rule needs:
# `e2e_combined.dart` makes a wrong-key SQLCipher open inside the app
# (`_lib/sqlcipher_wrong_key.dart`), and the lanes of tooling/e2e/lanes.json
# that drive it, on Android and on iOS, run their captured device logs through
# the log-privacy gate, where one SQLCipher line from Haven's process is a
# finding no allowlist can name. The helper plants its undecryptable pages under
# the live circle store's name (`CIRCLES_DB_FILENAME`): under any other name the
# open never reads them — under a pre-migration one the storage reset deletes
# them first (CI run 41108434005) — and SQLCipher's wrong-key path never runs.
#
# Modes:
#   (no arguments)   the two sources carry the same value, with `force`, and
#                    it holds both flags; the drive target makes the wrong-key open, over the
#                    file the product opens; an iOS lane and an Android row drive that target
#                    with the log-privacy gate on; both podspecs build the Rust library with thin LTO;
#                    haven-core's build script links the no-op tracer whole.
#   <path>...        one built artifact (files and/or directories, searched
#                    whole): the pragma name `cipher_log_level`, which lives
#                    outside the omit guards, must be present somewhere — it
#                    proves the scan read a binary that contains SQLCipher —
#                    and the logger-only and tracer-only literals must be
#                    absent everywhere. Every ELF file must need no
#                    `sqlite3_*` symbol from outside itself, and every static
#                    library that holds SQLCipher must define
#                    `sqlite3_trace_v2` once and neither `sqlite3_trace` nor
#                    `sqlite3_profile`. Symbols are read from ELF files and
#                    `ar` archives only: not from a Mach-O binary, nor from a
#                    universal (fat) archive. build-check.yml, ios-build.yml,
#                    launch-gate-ios.yml and release-build.yml run it on what
#                    they built.
#   --self-test      plants each failure shape.
#
# The wiring mode is pure grep and jq. The artifact mode also needs `nm`
# (binutils' or LLVM's), and the self-test builds its ELF and archive fixtures
# with `cc` and `ar`.
#
# Exit codes:
#   0  clean (or the self-test passed)
#   1  a flag is missing or differs, a pod builds without LTO, the no-op tracer
#      is not linked whole, or an artifact carries the logger or tracer, needs
#      a SQLite symbol it does not hold, or defines the tracer's entry points
#      other than the no-op, once
#   2  a path is missing, an artifact holds no SQLCipher (a vacuous scan), or
#      nm cannot read one of its ELF files

set -euo pipefail

REPO_ROOT="${REPO_ROOT_OVERRIDE:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
CARGO_CONFIG="${REPO_ROOT}/.cargo/config.toml"
CARGOKIT_YAML="${REPO_ROOT}/haven/rust_builder/cargokit.yaml"
STIMULUS_TARGET="${REPO_ROOT}/haven/integration_test/e2e/e2e_combined.dart"
STIMULUS_HELPER="${REPO_ROOT}/haven/integration_test/e2e/_lib/sqlcipher_wrong_key.dart"
CIRCLE_MANAGER="${REPO_ROOT}/haven-core/src/circle/manager.rs"
LANES="${REPO_ROOT}/tooling/e2e/lanes.json"
LANE_SH="${REPO_ROOT}/tooling/e2e/ci/lane.sh"
IOS_BATCH_SH="${REPO_ROOT}/tooling/e2e/ci/ios-batch.sh"
PODSPECS=("${REPO_ROOT}/haven/rust_builder/ios/rust_lib_haven.podspec" "${REPO_ROOT}/haven/rust_builder/macos/rust_lib_haven.podspec")
TRACER_BUILD="${REPO_ROOT}/haven-core/build.rs"
# rustfmt's own layout of the two calls, so a commented-out line does not match.
TRACER_BUILD_LINES=('        .file("native/sqlite3_trace_v2.c")' '        .link_lib_modifier("+whole-archive")')
POD_SCRIPT="    :script => 'CARGO_PROFILE_DEV_LTO=thin CARGO_PROFILE_RELEASE_LTO=thin sh \"\$PODS_TARGET_SRCROOT/../cargokit/build_pod.sh\" .. rust_lib_haven',"
FLAGS=('-DSQLCIPHER_OMIT_LOG' '-DSQLITE_OMIT_TRACE')
POSITIVE_CONTROL='cipher_log_level'
# A call-site format (removed with the `sqlcipher_log` macro), the logger
# body's own timestamp format (removed with the function) and the tracer's
# format (removed with `sqlcipher_profile_callback`): three guard sites.
PROBES=('hmac check failed for pgno=' '%s.%03d: ' 'Elapsed time:%.3f ms - %s')

log() {
  printf '\033[1;34m[check_sqlcipher_logger_omitted]\033[0m %s\n' "$*"
}

fail() {
  printf '\033[1;31m[check_sqlcipher_logger_omitted] FAIL:\033[0m %s\n' "$*" >&2
  exit 1
}

if [[ "${1:-}" == "--self-test" ]]; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp}"' EXIT
  rc_of() { set +e; "$@" >/dev/null 2>&1; echo $?; set -e; }
  self() { bash "${BASH_SOURCE[0]}" "$@"; }
  wiring() { REPO_ROOT_OVERRIDE="$1" bash "${BASH_SOURCE[0]}"; }

  value='-DSQLCIPHER_OMIT_LOG -DSQLCIPHER_OMIT_DEFAULT_LOGGING -DSQLITE_OMIT_TRACE'
  write_tree() { # <root> <config value> <cargokit value> <cargokit force>
    mkdir -p "$1/.cargo" "$1/haven/rust_builder" "$1/haven/integration_test/e2e/_lib" "$1/tooling/e2e/ci" \
      "$1/haven-core/src/circle"
    printf 'fn main() {\n    cc::Build::new()\n%s\n        .compile("haven_sqlite3_trace_v2");\n}\n' \
      "$(printf '%s\n' "${TRACER_BUILD_LINES[@]}")" > "$1/haven-core/build.rs"
    printf 'pub const CIRCLES_DB_FILENAME: &str = "circles-v2.db";\n' > "$1/haven-core/src/circle/manager.rs"
    printf "const String _circleStoreFilename = 'circles-v2.db';\n    File('\${stimulus.path}/\$_circleStoreFilename').writeAsBytesSync(\n" \
      > "$1/haven/integration_test/e2e/_lib/sqlcipher_wrong_key.dart"
    printf 'void main() {\n  setUpAll(() async {\n    await provokeSqlcipherWrongKeyOpen();\n  });\n}\n' \
      > "$1/haven/integration_test/e2e/e2e_combined.dart"
    printf '{"ios_batches":[{"lanes":[{"scenario":"integration_test/other_test.dart"}]},{"lanes":[{"scenario":"integration_test/e2e/e2e_combined.dart"}]}],\n"lanes":[{"drive":[{"argv":["run.sh","integration_test/other_test.dart={apk:other_test}"]}]},{"drive":[{"argv":["run.sh","integration_test/e2e/e2e_combined.dart={apk:e2e_combined}"]}]}]}\n' \
      > "$1/tooling/e2e/lanes.json"
    printf '    export HAVEN_LOGSCAN=true\n' > "$1/tooling/e2e/ci/lane.sh"
    printf '  echo HAVEN_LOGSCAN=true\n' > "$1/tooling/e2e/ci/ios-batch.sh"
    for os in ios macos; do
      mkdir -p "$1/haven/rust_builder/${os}"
      printf '  s.script_phase = {\n%s\n  }\n' "${POD_SCRIPT}" > "$1/haven/rust_builder/${os}/rust_lib_haven.podspec"
    done
    printf '[env]\nLIBSQLITE3_FLAGS = { value = "%s", force = true }\n' "$2" > "$1/.cargo/config.toml"
    printf 'cargo:\n' > "$1/haven/rust_builder/cargokit.yaml"
    for configuration in debug profile release; do
      printf '  %s:\n    extra_flags:\n      - --config\n      - env.LIBSQLITE3_FLAGS.value="%s"\n      - --config\n      - env.LIBSQLITE3_FLAGS.force=%s\n' \
        "${configuration}" "$3" "$4" >> "$1/haven/rust_builder/cargokit.yaml"
    done
  }
  write_tree "${tmp}/ok" "${value}" "${value}" true
  [[ "$(rc_of wiring "${tmp}/ok")" == 0 ]] || fail "self-test: matching sources must pass"
  write_tree "${tmp}/drift" "${value}" '-DSQLCIPHER_OMIT_DEFAULT_LOGGING' true
  [[ "$(rc_of wiring "${tmp}/drift")" == 1 ]] || fail "self-test: a cargokit value that differs must exit 1"
  for flag in "${FLAGS[@]}"; do
    without="${value/${flag} /}"
    without="${without/ ${flag}/}"
    write_tree "${tmp}/noflag" "${without}" "${without}" true
    [[ "$(rc_of wiring "${tmp}/noflag")" == 1 ]] || fail "self-test: equal values without ${flag} must exit 1"
  done
  write_tree "${tmp}/noforce" "${value}" "${value}" false
  [[ "$(rc_of wiring "${tmp}/noforce")" == 1 ]] || fail "self-test: cargokit without force must exit 1"
  write_tree "${tmp}/oneconf" "${value}" "${value}" true
  sed -i '/^  profile:/,/force=true/d' "${tmp}/oneconf/haven/rust_builder/cargokit.yaml"
  [[ "$(rc_of wiring "${tmp}/oneconf")" == 1 ]] || fail "self-test: a build configuration without the flag must exit 1"
  write_tree "${tmp}/cfgforce" "${value}" "${value}" true
  sed -i 's/, force = true//' "${tmp}/cfgforce/.cargo/config.toml"
  [[ "$(rc_of wiring "${tmp}/cfgforce")" == 1 ]] || fail "self-test: the root config without force must exit 1"
  write_tree "${tmp}/nocall" "${value}" "${value}" true
  sed -i 's#^    await provokeSqlcipherWrongKeyOpen();#    // await provokeSqlcipherWrongKeyOpen();#' "${tmp}/nocall/haven/integration_test/e2e/e2e_combined.dart"
  [[ "$(rc_of wiring "${tmp}/nocall")" == 1 ]] || fail "self-test: a drive target whose wrong-key open is commented out must exit 1"
  write_tree "${tmp}/oldname" "${value}" "${value}" true
  sed -i "s/'circles-v2.db'/'circles.db'/" "${tmp}/oldname/haven/integration_test/e2e/_lib/sqlcipher_wrong_key.dart"
  [[ "$(rc_of wiring "${tmp}/oldname")" == 1 ]] || fail "self-test: a helper planting under a name the product does not open must exit 1"
  write_tree "${tmp}/literal" "${value}" "${value}" true
  sed -i 's|/\$_circleStoreFilename|/circles.db|' "${tmp}/literal/haven/integration_test/e2e/_lib/sqlcipher_wrong_key.dart"
  [[ "$(rc_of wiring "${tmp}/literal")" == 1 ]] || fail "self-test: a helper writing a file other than the pinned name must exit 1"
  write_tree "${tmp}/noscan" "${value}" "${value}" true
  sed -i 's/HAVEN_LOGSCAN=true/HAVEN_LOGSCAN=false/' "${tmp}/noscan/tooling/e2e/ci/ios-batch.sh"
  [[ "$(rc_of wiring "${tmp}/noscan")" == 1 ]] || fail "self-test: iOS lanes whose drive does not scan its logs must exit 1"
  write_tree "${tmp}/norowscan" "${value}" "${value}" true
  sed -i 's/export/# export/' "${tmp}/norowscan/tooling/e2e/ci/lane.sh"
  [[ "$(rc_of wiring "${tmp}/norowscan")" == 1 ]] || fail "self-test: Android rows whose drive does not scan its logs must exit 1"
  write_tree "${tmp}/nodrive" "${value}" "${value}" true
  sed -i 's|"scenario":"integration_test/e2e/e2e_combined.dart"|"why":"integration_test/e2e/e2e_combined.dart"|' "${tmp}/nodrive/tooling/e2e/lanes.json"
  [[ "$(rc_of wiring "${tmp}/nodrive")" == 1 ]] || fail "self-test: a lane manifest with no iOS lane that drives the stimulus target must exit 1"
  write_tree "${tmp}/norow" "${value}" "${value}" true
  sed -i 's|,{"drive":.*$|]}|' "${tmp}/norow/tooling/e2e/lanes.json"
  [[ "$(rc_of wiring "${tmp}/norow")" == 1 ]] || fail "self-test: a lane manifest with no row that drives the stimulus target must exit 1"
  for os in ios macos; do
    write_tree "${tmp}/nolto" "${value}" "${value}" true
    sed -i 's/CARGO_PROFILE_DEV_LTO=thin CARGO_PROFILE_RELEASE_LTO=thin //' "${tmp}/nolto/haven/rust_builder/${os}/rust_lib_haven.podspec"
    [[ "$(rc_of wiring "${tmp}/nolto")" == 1 ]] || fail "self-test: a ${os} pod built without LTO must exit 1"
    write_tree "${tmp}/devlto" "${value}" "${value}" true
    sed -i 's/ CARGO_PROFILE_RELEASE_LTO=thin//' "${tmp}/devlto/haven/rust_builder/${os}/rust_lib_haven.podspec"
    [[ "$(rc_of wiring "${tmp}/devlto")" == 1 ]] || fail "self-test: a ${os} pod whose release build has no LTO must exit 1"
    write_tree "${tmp}/podcomment" "${value}" "${value}" true
    sed -i 's/^    :script/    # :script/' "${tmp}/podcomment/haven/rust_builder/${os}/rust_lib_haven.podspec"
    [[ "$(rc_of wiring "${tmp}/podcomment")" == 1 ]] || fail "self-test: a ${os} pod whose LTO line is commented out must exit 1"
  done
  write_tree "${tmp}/partial" "${value}" "${value}" true
  sed -i '/whole-archive/d' "${tmp}/partial/haven-core/build.rs"
  [[ "$(rc_of wiring "${tmp}/partial")" == 1 ]] || fail "self-test: a no-op tracer that is not linked whole must exit 1"
  write_tree "${tmp}/partialcomment" "${value}" "${value}" true
  sed -i 's#^        \.link_lib_modifier#        // .link_lib_modifier#' "${tmp}/partialcomment/haven-core/build.rs"
  [[ "$(rc_of wiring "${tmp}/partialcomment")" == 1 ]] || fail "self-test: a no-op tracer whose whole-archive line is commented out must exit 1"
  write_tree "${tmp}/notracer" "${value}" "${value}" true
  sed -i '/sqlite3_trace_v2\.c/d' "${tmp}/notracer/haven-core/build.rs"
  [[ "$(rc_of wiring "${tmp}/notracer")" == 1 ]] || fail "self-test: a build script that does not compile the no-op tracer must exit 1"
  rm "${tmp}/ok/haven/rust_builder/cargokit.yaml"
  [[ "$(rc_of wiring "${tmp}/ok")" == 2 ]] || fail "self-test: a missing source must exit 2"

  mkdir -p "${tmp}/art/clean" "${tmp}/art/dirty"
  printf 'ELF\0%s\0other\0' "${POSITIVE_CONTROL}" > "${tmp}/art/clean/lib.so"
  [[ "$(rc_of self "${tmp}/art/clean/lib.so")" == 0 ]] || fail "self-test: an artifact with only the pragma name must pass"
  [[ "$(rc_of self "${tmp}/art/clean")" == 0 ]] || fail "self-test: a directory is searched whole"
  for probe in "${PROBES[@]}"; do
    printf 'ELF\0%s\0' "${POSITIVE_CONTROL}" > "${tmp}/art/dirty/lib.so"
    printf 'x\0sqlcipher_page_cipher: %s\0' "${probe}" > "${tmp}/art/dirty/other.bin"
    [[ "$(rc_of self "${tmp}/art/dirty")" == 1 ]] || fail "self-test: '${probe}' in any file of the artifact must exit 1"
  done
  printf 'ELF\0no sqlcipher here\0' > "${tmp}/art/vacuous.so"
  [[ "$(rc_of self "${tmp}/art/vacuous.so")" == 2 ]] || fail "self-test: an artifact without the pragma name is vacuous (exit 2)"
  [[ "$(rc_of self "${tmp}/art/absent.so")" == 2 ]] || fail "self-test: a missing artifact must exit 2"

  # Real objects, because the symbol checks read what nm reads.
  sym="${tmp}/sym"
  mkdir -p "${sym}"
  printf 'const char *const pragma = "%s";\nint sqlite3_open(void) { return 0; }\n' "${POSITIVE_CONTROL}" > "${sym}/sqlcipher.c"
  printf 'int sqlite3_trace_v2(void);\nint close_store(void) { return sqlite3_trace_v2(); }\n' > "${sym}/store.c"
  printf 'int sqlite3_trace_v2(void) { return 0; }\n' > "${sym}/noop.c"
  printf 'int sqlite3_trace_v2(void) { return 1; }\n' > "${sym}/second.c"
  printf 'static int sqlite3_trace_v2(void) { return 0; }\nint close_local(void) { return sqlite3_trace_v2(); }\n' > "${sym}/local.c"
  printf 'int _sqlite3_trace_v2(void) { return 0; }\n' > "${sym}/macho.c"
  printf 'int sqlite3_trace(void) { return 0; }\n' > "${sym}/trace.c"
  printf 'int sqlite3_profile(void) { return 0; }\n' > "${sym}/profile.c"
  for unit in sqlcipher store noop second local macho trace profile; do
    cc -c -fPIC -o "${sym}/${unit}.o" "${sym}/${unit}.c"
  done
  shared() { (cd "${sym}" && cc -shared -o "$1.so" "${@:2}"); } # <name> <object>...
  archive() { (cd "${sym}" && ar rcs "$1.a" "${@:2}"); }
  shared loads sqlcipher.o store.o noop.o
  [[ "$(rc_of self "${sym}/loads.so")" == 0 ]] || fail "self-test: a shared object that holds every sqlite3 symbol it calls must pass"
  shared needs sqlcipher.o store.o
  [[ "$(rc_of self "${sym}/needs.so")" == 1 ]] || fail "self-test: a shared object that needs sqlite3_trace_v2 from outside must exit 1"
  printf '\177ELF%s' "${POSITIVE_CONTROL}" > "${sym}/garbled.so"
  [[ "$(rc_of self "${sym}/garbled.so")" == 2 ]] || fail "self-test: an ELF file nm cannot read must exit 2"
  archive once sqlcipher.o store.o noop.o
  [[ "$(rc_of self "${sym}/once.a")" == 0 ]] || fail "self-test: a static library that defines sqlite3_trace_v2 once must pass"
  archive none sqlcipher.o store.o
  [[ "$(rc_of self "${sym}/none.a")" == 1 ]] || fail "self-test: a static library without the no-op tracer must exit 1"
  archive twice sqlcipher.o store.o noop.o second.o
  [[ "$(rc_of self "${sym}/twice.a")" == 1 ]] || fail "self-test: a static library that defines sqlite3_trace_v2 twice must exit 1"
  archive local sqlcipher.o local.o
  [[ "$(rc_of self "${sym}/local.a")" == 1 ]] || fail "self-test: a definition no other member can link to is none (exit 1)"
  for entry in trace profile; do
    archive "with_${entry}" sqlcipher.o store.o noop.o "${entry}.o"
    [[ "$(rc_of self "${sym}/with_${entry}.a")" == 1 ]] || fail "self-test: a static library that defines sqlite3_${entry} must exit 1"
  done
  archive macho sqlcipher.o macho.o
  [[ "$(rc_of self "${sym}/macho.a")" == 0 ]] || fail "self-test: the one definition, spelled as Mach-O spells it, must pass"
  archive other store.o
  [[ "$(rc_of self "${sym}/other.a" "${sym}/loads.so")" == 0 ]] || fail "self-test: a static library that holds no SQLCipher is not asked for the tracer"
  printf '!<arch>\n%s' "${POSITIVE_CONTROL}" > "${sym}/garbled.a"
  [[ "$(rc_of self "${sym}/garbled.a")" == 1 ]] || fail "self-test: an archive nm cannot read defines nothing (exit 1)"

  log "OK: self-test passed — wiring drift, each missing flag or force, a missing or misdirected stimulus or lane scan, a pod built without LTO, a no-op tracer not linked whole, each probe, a shared object that needs a sqlite3 symbol, and a static library with no, two or SQLite's own tracer definitions fail; a vacuous, missing or unreadable artifact is a misconfiguration."
  exit 0
fi

if [[ $# -gt 0 ]]; then
  for path in "$@"; do
    [[ -e "${path}" ]] || { echo "ERROR: ${path} not found" >&2; exit 2; }
  done
  if ! LC_ALL=C grep -rqaF -- "${POSITIVE_CONTROL}" "$@"; then
    echo "ERROR: '${POSITIVE_CONTROL}' is in none of: $* — this artifact holds no SQLCipher, so its scan proves nothing" >&2
    exit 2
  fi
  for probe in "${PROBES[@]}"; do
    hits="$(LC_ALL=C grep -rlaF -- "${probe}" "$@" || true)"
    [[ -z "${hits}" ]] || fail "SQLCipher's logger or tracer is compiled into: ${hits} ('${probe}') — ${FLAGS[*]} did not reach this build"
  done
  while IFS= read -r -d '' file; do
    magic=''
    LC_ALL=C IFS= read -r -n 7 -d '' magic < "${file}" || true
    case "${magic}" in
      $'\x7fELF'*)
        undefined="$(nm -D --undefined-only "${file}" 2>/dev/null)" \
          || { echo "ERROR: nm cannot read ${file}, so its symbols prove nothing" >&2; exit 2; }
        needed="$(grep -oE ' sqlite3_[A-Za-z0-9_]+' <<<"${undefined}" | tr -d ' ' | tr '\n' ' ' || true)"
        [[ -z "${needed}" ]] \
          || fail "${file} needs ${needed}from outside itself, so it cannot be loaded — SQLCipher is bundled, and haven-core's build script defines the one symbol ${FLAGS[1]} removes that is still called"
        ;;
      '!<arch>')
        LC_ALL=C grep -qaF -- "${POSITIVE_CONTROL}" "${file}" || continue
        # Mach-O spells a C symbol with a leading underscore. An archive nm
        # cannot read lists nothing, and so fails the count.
        defined="$(nm -A -g --defined-only "${file}" 2>/dev/null | sed -E 's/^.* _?//' || true)"
        times="$(grep -cxF 'sqlite3_trace_v2' <<<"${defined}" || true)"
        [[ "${times}" == 1 ]] \
          || fail "${file} defines sqlite3_trace_v2 ${times} times, not once — none is a build without haven-core's no-op (or an archive nm cannot read), two is that no-op beside SQLite's own tracer"
        # One definition could be SQLite's, in a build without the no-op; these two come only with it.
        if grep -qxE 'sqlite3_(trace|profile)' <<<"${defined}"; then
          fail "${file} defines sqlite3_trace or sqlite3_profile, so SQLite's tracer is compiled in — ${FLAGS[1]} did not reach this build"
        fi
        ;;
    esac
  done < <(find "$@" -type f -print0)
  log "OK: SQLCipher's logger and tracer are absent from $*; no ELF file needs a sqlite3 symbol from outside itself, and a static library holding SQLCipher defines sqlite3_trace_v2 once."
  exit 0
fi

for source in "${CARGO_CONFIG}" "${CARGOKIT_YAML}" "${STIMULUS_TARGET}" "${STIMULUS_HELPER}" "${CIRCLE_MANAGER}" "${LANES}" "${LANE_SH}" "${IOS_BATCH_SH}" "${PODSPECS[@]}" "${TRACER_BUILD}"; do
  [[ -f "${source}" ]] || { echo "ERROR: ${source} not found" >&2; exit 2; }
done
config_value="$(sed -nE 's/^LIBSQLITE3_FLAGS = \{ value = "([^"]*)", force = true \}$/\1/p' "${CARGO_CONFIG}")"
[[ -n "${config_value}" ]] \
  || fail ".cargo/config.toml has no forced LIBSQLITE3_FLAGS"
for flag in "${FLAGS[@]}"; do
  [[ " ${config_value} " == *" ${flag} "* ]] \
    || fail ".cargo/config.toml's LIBSQLITE3_FLAGS lacks ${flag}"
done
for configuration in debug profile release; do
  block="$(sed -n "/^  ${configuration}:\$/,/^  [a-z]*:\$/p" "${CARGOKIT_YAML}")"
  grep -qxF "      - env.LIBSQLITE3_FLAGS.value=\"${config_value}\"" <<<"${block}" \
    || fail "cargokit.yaml's ${configuration} build does not pass the root config's LIBSQLITE3_FLAGS"
  grep -qxF '      - env.LIBSQLITE3_FLAGS.force=true' <<<"${block}" \
    || fail "cargokit.yaml's ${configuration} build does not force LIBSQLITE3_FLAGS"
done
grep -qxE '[[:space:]]+await provokeSqlcipherWrongKeyOpen\(\);' "${STIMULUS_TARGET}" \
  || fail "e2e_combined.dart no longer makes the wrong-key SQLCipher open, so S-SQLC scans a log that never exercised SQLCipher's failure path"
store_name="$(sed -nE 's/^pub const CIRCLES_DB_FILENAME: &str = "([^"]+)";$/\1/p' "${CIRCLE_MANAGER}")"
[[ -n "${store_name}" ]] || fail "haven-core/src/circle/manager.rs no longer defines CIRCLES_DB_FILENAME as a literal"
grep -qxF "const String _circleStoreFilename = '${store_name}';" "${STIMULUS_HELPER}" \
  || fail "sqlcipher_wrong_key.dart does not plant its pages under '${store_name}', the file the product opens, so the open never decrypts them"
grep -qxE "[[:space:]]+File\\('\\\$\\{stimulus\\.path\\}/\\\$_circleStoreFilename'\\)\\.writeAsBytesSync\\(" "${STIMULUS_HELPER}" \
  || fail "sqlcipher_wrong_key.dart no longer writes its pages to the pinned circle store name"
jq -e 'any(.ios_batches[].lanes[]; .scenario == "integration_test/e2e/e2e_combined.dart")' "${LANES}" >/dev/null \
  || fail "no iOS lane of tooling/e2e/lanes.json drives e2e_combined.dart, the target that makes the wrong-key open"
grep -qxE '[[:space:]]*echo HAVEN_LOGSCAN=true' "${IOS_BATCH_SH}" \
  || fail "ios-batch.sh does not run a lane's captured logs through the log-privacy gate"
jq -e 'any(.lanes[].drive[].argv[]; startswith("integration_test/e2e/e2e_combined.dart="))' "${LANES}" >/dev/null \
  || fail "no row of tooling/e2e/lanes.json drives e2e_combined.dart, the target that makes the wrong-key open"
grep -qxE '[[:space:]]*export HAVEN_LOGSCAN=true' "${LANE_SH}" \
  || fail "lane.sh does not run a row's captured logs through the log-privacy gate"
for podspec in "${PODSPECS[@]}"; do
  grep -qxF -- "${POD_SCRIPT}" "${podspec}" \
    || fail "${podspec#"${REPO_ROOT}/"} does not build the Rust library with thin LTO in both cargo profiles, the only profile the pods' -force_load link has been made with"
done
for line in "${TRACER_BUILD_LINES[@]}"; do
  grep -qxF -- "${line}" "${TRACER_BUILD}" \
    || fail "haven-core/build.rs does not compile native/sqlite3_trace_v2.c and link it whole (+whole-archive): without the no-op nothing that closes a store links, and unless it is whole GNU ld leaves it out, so a build that loses ${FLAGS[1]} links SQLite's own tracer with no error"
done
log "OK: .cargo/config.toml and cargokit.yaml both force '${config_value}'; e2e_combined.dart makes the wrong-key open over '${store_name}' and an iOS lane and an Android row scan it; both pods build with thin LTO; haven-core links the no-op tracer whole."
