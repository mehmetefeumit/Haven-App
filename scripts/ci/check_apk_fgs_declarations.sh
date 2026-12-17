#!/usr/bin/env bash
# CI guard: the foreground-service permissions, and which services are typed
# location, that ship are a decision, not a side effect of a dependency bump.
#
# workmanager_android 0.10.x declares FOREGROUND_SERVICE_SHORT_SERVICE and
# types WorkManager's SystemForegroundService `shortService`, for expedited
# and long-running workers. Haven runs neither: its one background worker is
# the periodic catch-up, and its only foreground service is the location
# service. AndroidManifest.xml removes both, so the shipped permission and
# component set stays the one a reviewer approved. Read from what ships — the
# merged manifest, which only the built APK holds:
#   M1  the FOREGROUND_SERVICE* permissions, matched by name, are exactly
#       FOREGROUND_SERVICE and FOREGROUND_SERVICE_LOCATION.
#   M2  the location-typed services are exactly flutter_foreground_task's
#       ForegroundService and geolocator's GeolocatorLocationService, and
#       SystemForegroundService carries no foregroundServiceType.
# and from the source manifest:
#   S1  FOREGROUND_SERVICE_SHORT_SERVICE is removed (tools:node="remove").
#   S2  SystemForegroundService's foregroundServiceType is removed
#       (tools:remove="android:foregroundServiceType").
#
# Modes:
#   check_apk_fgs_declarations.sh                           static: S1, S2
#   check_apk_fgs_declarations.sh --merged-manifest <file>  `aapt2 dump xmltree
#        --file AndroidManifest.xml <release apk>`: M1, M2
#   check_apk_fgs_declarations.sh --self-test               hermetic fixtures
#
# Exit: 0 pass, 1 a violation, 2 usage or an input that proves nothing.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
MANIFEST="${REPO_ROOT}/haven/android/app/src/main/AndroidManifest.xml"

readonly FGS_PERMISSIONS="android.permission.FOREGROUND_SERVICE
android.permission.FOREGROUND_SERVICE_LOCATION"
readonly LOCATION_SERVICES="com.baseflow.geolocator.GeolocatorLocationService
com.pravera.flutter_foreground_task.service.ForegroundService"
readonly SHORT_SERVICE_PERMISSION="android.permission.FOREGROUND_SERVICE_SHORT_SERVICE"
readonly WM_FOREGROUND_SERVICE="androidx.work.impl.foreground.SystemForegroundService"
# ServiceInfo.FOREGROUND_SERVICE_TYPE_LOCATION.
readonly TYPE_LOCATION=8

# rows <aapt2 xmltree output> — "P<TAB><permission>" per uses-permission* and
# "S<TAB><service><TAB><foregroundServiceType or empty>" per service. An
# element's own attributes are the A: lines one level deeper than its E: line.
rows() {
  awk '
    function depth(line) { match(line, /^ */); return RLENGTH }
    function attr(line) { if (match(line, /="[^"]*"/)) return substr(line, RSTART + 2, RLENGTH - 3); return "" }
    function flush() {
      if (kind == "P" && name != "") print "P\t" name
      if (kind == "S" && name != "") print "S\t" name "\t" type
      kind = ""; name = ""; type = ""
    }
    /^ *E: / {
      flush()
      edepth = depth($0)
      if ($0 ~ /^ *E: uses-permission/) kind = "P"
      else if ($0 ~ /^ *E: service /) kind = "S"
      next
    }
    kind != "" && depth($0) == edepth + 2 && /A: http:\/\/schemas.android.com\/apk\/res\/android:name\(/ { name = attr($0); next }
    kind == "S" && depth($0) == edepth + 2 && /A: http:\/\/schemas.android.com\/apk\/res\/android:foregroundServiceType\(/ {
      type = $0; sub(/.*\)=/, "", type); next
    }
    END { flush() }
  ' "$1"
}

check_merged_manifest() {
  local tree="$1" all perms services located name type rc=0
  all="$(rows "${tree}")"
  if ! grep -q '^S' <<<"${all}"; then
    echo "VACUOUS no service element: not an aapt2 xmltree of the app manifest" >&2
    return 2
  fi
  perms="$(awk -F'\t' '$1 == "P" && $2 ~ /^android\.permission\.FOREGROUND_SERVICE/ { print $2 }' <<<"${all}" | sort -u)"
  if [[ "${perms}" != "${FGS_PERMISSIONS}" ]]; then
    echo "FAIL M1 the release APK's FOREGROUND_SERVICE* permissions changed:" >&2
    diff <(echo "${FGS_PERMISSIONS}") <(echo "${perms}") | sed -n 's/^[<>] /  &/p' >&2 || true
    echo "  ('<' expected, '>' shipped; a new one is a decision: list it here, or remove it in AndroidManifest.xml)" >&2
    rc=1
  fi
  services="$(awk -F'\t' '$1 == "S" { print $2 "\t" $3 }' <<<"${all}")"
  located=""
  while IFS=$'\t' read -r name type; do
    [[ -n "${type}" ]] || continue
    if [[ "${name}" == "${WM_FOREGROUND_SERVICE}" ]]; then
      echo "FAIL M2 ${WM_FOREGROUND_SERVICE} carries foregroundServiceType ${type}: Haven starts no WorkManager foreground worker" >&2
      rc=1
    fi
    if [[ ! "${type}" =~ ^0x[0-9a-fA-F]+$ ]]; then
      echo "FAIL M2 ${name}: foregroundServiceType '${type}' is not a literal type mask" >&2
      rc=1
    elif (( (16#${type#0x}) & TYPE_LOCATION )); then
      located+="${name}"$'\n'
    fi
  done <<<"${services}"
  located="$(sort -u <<<"${located}" | sed '/^$/d')"
  if [[ "${located}" != "${LOCATION_SERVICES}" ]]; then
    echo "FAIL M2 the release APK's location-typed services changed:" >&2
    diff <(echo "${LOCATION_SERVICES}") <(echo "${located}") | sed -n 's/^[<>] /  &/p' >&2 || true
    echo "  ('<' expected, '>' shipped)" >&2
    rc=1
  fi
  return "${rc}"
}

# check_static <AndroidManifest.xml>
check_static() {
  local manifest="$1" n rc=0
  if ! xmllint --noout "${manifest}" 2>/dev/null; then
    echo "FAIL S1 the manifest is not well-formed XML" >&2
    return 1
  fi
  n="$(xmllint --xpath "count(/manifest/uses-permission[@*[local-name()='name']='${SHORT_SERVICE_PERMISSION}'][@*[local-name()='node']='remove'])" "${manifest}" 2>/dev/null || echo 0)"
  if [[ "${n}" != "1" ]]; then
    echo "FAIL S1 ${SHORT_SERVICE_PERMISSION} is not removed (tools:node=\"remove\")" >&2
    rc=1
  fi
  n="$(xmllint --xpath "count(/manifest/application/service[@*[local-name()='name']='${WM_FOREGROUND_SERVICE}'][@*[local-name()='remove']='android:foregroundServiceType'])" "${manifest}" 2>/dev/null || echo 0)"
  if [[ "${n}" != "1" ]]; then
    echo "FAIL S2 ${WM_FOREGROUND_SERVICE}'s foregroundServiceType is not removed (tools:remove=\"android:foregroundServiceType\")" >&2
    rc=1
  fi
  return "${rc}"
}

self_test() {
  local tmp failures=0 ran=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  _case() { # <name> <want rc> <command...>
    local name="$1" want="$2" got=0
    shift 2
    ran=$((ran + 1))
    "$@" >/dev/null 2>&1 || got=$?
    if [[ "${got}" != "${want}" ]]; then
      echo "self-test FAILED [${name}]: expected exit ${want}, got ${got}" >&2
      failures=$((failures + 1))
    fi
  }

  # Merged manifest, over a REAL aapt2 dump of the last published release.
  local real="${REPO_ROOT}/scripts/ci/fixtures/apk_fgs_declarations/v0.1.19.manifest.txt"
  grep -v '^#' "${real}" >"${tmp}/shipped.txt"
  _case "v0.1.19's manifest passes" 0 check_merged_manifest "${tmp}/shipped.txt"
  # What workmanager_android 0.10.x merges in when the app manifest does not
  # remove it: the permission (an element of the same shape as its
  # neighbour's) and the shortService type (0x800).
  awk '{ print } /"android\.permission\.FOREGROUND_SERVICE_LOCATION"/ { sub(/FOREGROUND_SERVICE_LOCATION/, "FOREGROUND_SERVICE_SHORT_SERVICE"); held = $0 } held != "" && /minSdkVersion/ { print "      E: uses-permission (line=38)"; print held; held = "" }' \
    "${tmp}/shipped.txt" >"${tmp}/short-permission.txt"
  _case "the short-service fixture plants exactly one permission" 0 \
    test "$(grep -c '"android.permission.FOREGROUND_SERVICE_SHORT_SERVICE"' "${tmp}/short-permission.txt")" = 1
  _case "FOREGROUND_SERVICE_SHORT_SERVICE in the merge fails M1" 1 check_merged_manifest "${tmp}/short-permission.txt"
  grep -v '"android\.permission\.FOREGROUND_SERVICE_LOCATION"' "${tmp}/shipped.txt" >"${tmp}/no-location-permission.txt"
  _case "a dropped FOREGROUND_SERVICE_LOCATION fails M1" 1 check_merged_manifest "${tmp}/no-location-permission.txt"
  awk -v s="${WM_FOREGROUND_SERVICE}" '{ print } index($0, "\"" s "\"") { ind = $0; sub(/A: .*/, "", ind); print ind "A: http://schemas.android.com/apk/res/android:foregroundServiceType(0x01010599)=0x00000800" }' \
    "${tmp}/shipped.txt" >"${tmp}/short-type.txt"
  _case "the short-type fixture types SystemForegroundService" 0 grep -qF ':foregroundServiceType(0x01010599)=0x00000800' "${tmp}/short-type.txt"
  _case "a shortService SystemForegroundService fails M2" 1 check_merged_manifest "${tmp}/short-type.txt"
  awk '/"com\.baseflow\.geolocator\.GeolocatorLocationService"/ { g = 1 } g && /foregroundServiceType/ { g = 0; next } { print }' \
    "${tmp}/shipped.txt" >"${tmp}/geo-untyped.txt"
  _case "geolocator's service no longer location-typed fails M2" 1 check_merged_manifest "${tmp}/geo-untyped.txt"
  awk '{ print } /"androidx\.room\.MultiInstanceInvalidationService"/ { ind = $0; sub(/A: .*/, "", ind); print ind "A: http://schemas.android.com/apk/res/android:foregroundServiceType(0x01010599)=0x00000009" }' \
    "${tmp}/shipped.txt" >"${tmp}/extra-location.txt"
  _case "a third location-typed service fails M2" 1 check_merged_manifest "${tmp}/extra-location.txt"
  grep -v 'E: service ' "${tmp}/shipped.txt" >"${tmp}/no-service.txt"
  _case "no service element is vacuous" 2 check_merged_manifest "${tmp}/no-service.txt"

  # Static, over the repository's own manifest and mutations of it.
  cp "${MANIFEST}" "${tmp}/m.xml"
  _case "the repository's manifest passes" 0 check_static "${tmp}/m.xml"
  sed '/android\.permission\.FOREGROUND_SERVICE_SHORT_SERVICE/,/\/>/s/tools:node="remove"/tools:node="merge"/' "${tmp}/m.xml" >"${tmp}/m-short-kept.xml"
  _case "the short-service permission kept fails S1" 1 check_static "${tmp}/m-short-kept.xml"
  sed 's/tools:remove="android:foregroundServiceType"//' "${tmp}/m.xml" >"${tmp}/m-type-kept.xml"
  _case "the shortService type kept fails S2" 1 check_static "${tmp}/m-type-kept.xml"
  printf '<manifest>\n' >"${tmp}/m-broken.xml"
  _case "a malformed manifest fails" 1 check_static "${tmp}/m-broken.xml"

  if ((failures > 0 || ran != 13)); then
    echo "FGS declarations guard: self-test FAILED (${failures} of ${ran}; 13 expected)" >&2
    return 1
  fi
  echo "FGS declarations guard: self-test OK (13 fixtures)."
}

# The static check reads a manifest it could not parse as malformed, so a
# missing xmllint must say so instead of reading as a violation.
need_xmllint() {
  command -v xmllint >/dev/null 2>&1 \
    || { echo "ERROR: xmllint (libxml2-utils) is required by this guard" >&2; exit 2; }
}

case "${1:-}" in
  --self-test) need_xmllint; self_test ;;
  --merged-manifest)
    [[ -f "${2:-}" ]] || { echo "usage: $0 --merged-manifest <aapt2 xmltree output>" >&2; exit 2; }
    check_merged_manifest "$2"
    echo "OK: the release APK declares exactly the listed foreground-service permissions and location services."
    ;;
  "")
    need_xmllint
    check_static "${MANIFEST}"
    echo "OK: the short-service permission and SystemForegroundService's type are removed."
    ;;
  *) echo "usage: $0 [--self-test | --merged-manifest <file>]" >&2; exit 2 ;;
esac
