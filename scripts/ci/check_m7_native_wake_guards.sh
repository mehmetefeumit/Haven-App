#!/usr/bin/env bash
# CI guard: structural correctness invariants for the M7-C/D native background
# wakes (Android WorkManager + iOS SLC/BGTask).
#
# These are the STATIC, always-true invariants whose violation reintroduces one
# of the exact bugs that sank the 2026-07-02 native-wake draft, or a bug an
# adversarial review caught in M7-C/D / M7-E. Pure source checks (grep/awk +
# xmllint for XML) — no Flutter/Gradle/Xcode — so they run fast and independently,
# and CAN be verified on any box (the emulator/simulator RUNTIME proofs are the
# separate M7-E device/CI lanes; see docs/M7_BACKGROUND_SHARING.md).
#
# Design (hardened over two adversarial review rounds that found false-passes):
#   * COMMENT-AWARE: `code_view` strips /* */ + // for Dart/Swift; `xmllint`
#     handles <!-- --> for XML (manifest/plist). A real call can't be hidden by
#     commenting it out while a doc mention keeps the guard green.
#   * VALUE-AWARE: identity checks (channel names, task id) assert the ASSIGNED
#     VALUE (fixed-string), not that a string merely appears — so swapped/typo'd
#     values are caught.
#   * STRUCTURE-BOUND: gate/teardown checks bind to the `if (...) return` guard
#     and to the enclosing function body, not bare token presence — so a token
#     reintroduced in dead code does not pass.
#
# CHECK 9b — THE DEPENDENCY SURFACE — is the one check documented here rather
# than beside its code, because what it does NOT reach matters as much as what
# it does. Haven ships no analytics, crash-reporting or advertising code — a
# Security-Rule-10 posture, not a setting — and that has to be checkable rather
# than taken on trust.
# Check 9 already refuses a PUSH plugin; 9b is its sibling and shares its idiom.
# It scans every place such a dependency can ARRIVE that this repo owns:
#
#   * `haven/pubspec.yaml` — direct AND dev dependencies. A dev dependency
#     FAILS TOO, deliberately. "It does not ship" is not true here: Flutter
#     registers dev-dependency plugins in GeneratedPluginRegistrant for release
#     builds, which is exactly why haven/android/app/build.gradle.kts carries a
#     `compileOnly(project(":integration_test"))` workaround. A reporting SDK
#     in dev_dependencies is also live on every developer and CI device, and it
#     is indistinguishable from a shipped one to a reader checking the source.
#   * `haven/pubspec.lock` — the TRANSITIVE graph, which the pubspec cannot
#     show. An SDK pulled in by an innocent-looking package arrives here and
#     nowhere else.
#   * `haven-core/` + `haven/rust_builder/` Cargo.toml and Cargo.lock — the
#     Rust core is compiled into the app, so `sentry`/`opentelemetry` there
#     ships exactly as a Dart package does.
#   * every `*.gradle`/`*.gradle.kts` under `haven/android` — Firebase
#     Analytics and Crashlytics arrive as a GRADLE PLUGIN
#     (`com.google.gms.google-services`, `com.google.firebase.crashlytics`) or
#     a Maven coordinate, which a Dart-only pubspec scan would never see.
#   * `AndroidManifest.xml` android:name attributes — AdMob needs a
#     `com.google.android.gms.ads.APPLICATION_ID` meta-data, Sentry an
#     `io.sentry.dsn` one.
#   * `haven/ios/Runner/Info.plist` KEYS, never its free text —
#     `SKAdNetworkItems`, `NSUserTrackingUsageDescription`,
#     `GADApplicationIdentifier`.
#   * `haven/ios/Runner/PrivacyInfo.xcprivacy` — Apple's own machine-readable
#     twin of this claim, pinned in both directions: NSPrivacyTracking false,
#     no tracking domains, no Analytics/Advertising collection purpose. Any ad
#     or attribution SDK forces all three to change.
#   * `haven/ios/Podfile` when present (CocoaPods manifests are generated at
#     build time and are not committed here).
#   * files whose mere PRESENCE is an SDK: google-services.json,
#     GoogleService-Info.plist, agconnect-services.json, sentry.properties.
#
# WHAT 9b CANNOT REACH, stated plainly so a green run is not read as more than
# it is: (a) a HAND-ROLLED report — an http.post of usage data from Dart, Rust,
# Kotlin or Swift — is not a dependency, and no name scan can see one; (b) a
# telemetry SDK vendored INSIDE another plugin's own Android/iOS artifact,
# which lives in the pub cache rather than this repo (only that plugin's pub
# name is visible here); (c) a Gradle coordinate assembled from variables, a
# version catalog or an included build; (d) ANY dependency whose NAME carries
# none of the tokens below.
#
# (d) is the wide one, and it is not merely the "republished under an innocuous
# name" case an earlier draft of this header conceded. It is the ordinary case
# of an SDK the list has not been taught yet: an adversarial review on
# 2026-08-13 added `usage` (Google's own analytics package for Dart),
# `clarity_flutter` (Microsoft Clarity), `openreplay_flutter` and
# `glean_flutter` (Mozilla) as direct pubspec dependencies UNDER THEIR REAL
# NAMES, and this check stayed green on all four. All four are matched now; the
# fifth one is not. So the token list is deliberately TWO layers — what a
# package DOES (`analytics`, `telemetry`, `metrics`, `usage`, `attribution`,
# `session_replay`, `crash`, `apm`, `ads`: the words an SDK's own name usually
# says out loud, and the layer that does not go stale when a vendor is renamed
# or acquired) and WHO ships it (a hand-maintained vendor roster, which lags by
# construction). Even both layers together only raise the cost of adding one of
# the SDKs people actually reach for. A name scan is not, and is not claimed to
# be, a proof that no telemetry is present; it raises the cost of the ordinary
# case, no more.
#
# What 9b does make impossible is the failure mode a name scan usually dies of:
# quietly examining nothing. Every manifest must exist AND yield the positions
# it is read for, each floored where it is read rather than in a shared total —
# pubspec `dependencies:` and `dev_dependencies:` counted and floored SEPARATELY
# (a section renamed away must not be covered by the other section's positions),
# every Cargo manifest and lockfile, EVERY Gradle file at least one line of
# executable build code (a file truncated to nothing still counts toward a file
# TOTAL, so the count of files was never a floor), the AndroidManifest at least
# one component and the Info.plist at least one key. The run prints what it read.
#
# Checks 1-13 are milestone-independent (true whether the feature is inert or
# live). Checks 14a-14i pin the RELEASED state so a regression cannot silently
# RE-INERT a shipped feature (flag flipped back, the boot/update receiver
# removed, the bootstrap reverted to the stub, an arming call-site deleted, or
# the persistent live-sync engine turned back off) without turning this gate
# red. On an intentional M7-E rollback (plan §7) checks 14a/14f/14g/14h/14i are
# reverted together with the code they pin; on an intentional live-sync
# rollback (M11 plan §8) 14b is reverted with the `defaultValue: false` it
# pins. 14d is rollback-independent. Checks 14c, 14e and 14j-14t pin the
# Android boot/update resume (owner-directed 2026-11-26, OD-R2/OD-R3):
# BootResumeReceiver in place of the plugin's RebootReceiver, the resume rule's
# preference keys, the notice's fixed text, and the system-start gate ahead of
# every bit of work in the foreground-service task, and the resume watchdog;
# and the user's Stop (owner-directed 2026-12-11/12) in every run (14p), the
# shutdown proof (14q), the catch-up's refusal (14r), the notice's one way out
# (14s) and the catch-up's re-arm at a task start (14t). `liveSyncEnabled`
# defaults to `true` since M11 Phase B (the persistent live-sync engine is LIVE
# in production) and is pinned by 14b — a `bool.fromEnvironment('HAVEN_LIVE_SYNC',
# defaultValue: true)` const.
#
# Usage:
#   check_m7_native_wake_guards.sh              # check the repo
#   check_m7_native_wake_guards.sh --self-test  # hermetic fixtures, checks 9b, 10, 13 + 14i
#
# Exit codes:
#   0  all checks pass
#   1  an invariant is violated (including "found nothing to scan" — a moved or
#      renamed manifest is a guard failure, never a clean tree)
#   2  the guard itself is broken (bad usage, a failed self-test, a missing
#      tool)

set -uo pipefail
LITERAL_FREE="$(cat "$(dirname "${BASH_SOURCE[0]}")/lib/literal_free.awk")"
readonly LITERAL_FREE

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

WORKER="${REPO_ROOT}/haven/lib/src/services/background_catchup_worker.dart"
IOS_DART="${REPO_ROOT}/haven/lib/src/services/ios_background_catchup.dart"
MGR="${REPO_ROOT}/haven/lib/src/services/background_location_manager.dart"
MANIFEST="${REPO_ROOT}/haven/android/app/src/main/AndroidManifest.xml"
SLC="${REPO_ROOT}/haven/ios/Runner/HavenSLCHandler.swift"
BGT="${REPO_ROOT}/haven/ios/Runner/HavenBGTaskHandler.swift"
APPDELEGATE="${REPO_ROOT}/haven/ios/Runner/AppDelegate.swift"
SCENEDELEGATE="${REPO_ROOT}/haven/ios/Runner/SceneDelegate.swift"
PLIST="${REPO_ROOT}/haven/ios/Runner/Info.plist"
PUBSPEC="${REPO_ROOT}/haven/pubspec.yaml"
IOS_DIR="${REPO_ROOT}/haven/ios/Runner"
LIVE_SYNC="${REPO_ROOT}/haven/lib/src/providers/live_sync_provider.dart"
MAIN="${REPO_ROOT}/haven/lib/main.dart"
BG_SESSION="${REPO_ROOT}/haven/ios/Runner/HavenBackgroundSessionHandler.swift"
LOC_AUTH="${REPO_ROOT}/haven/ios/Runner/HavenLocationAuthHandler.swift"
STREAM_HANDLER="${REPO_ROOT}/haven/ios/Runner/HavenLocationStreamHandler.swift"
IOS_SOURCE="${REPO_ROOT}/haven/lib/src/services/ios_location_source.dart"
KOTLIN_DIR="${REPO_ROOT}/haven/android/app/src/main/kotlin/com/oblivioustech/haven"
WAKE_LOCK_KT="${KOTLIN_DIR}/PublishWakeLock.kt"
HAVEN_APP_KT="${KOTLIN_DIR}/HavenApplication.kt"
WAKE_LOCK_DART="${REPO_ROOT}/haven/lib/src/services/publish_wake_lock.dart"
BOOT_RESUME_KT="${KOTLIN_DIR}/BootResume.kt"
RESUME_RULE_KT="${KOTLIN_DIR}/ResumeRule.kt"
BOOT_RECEIVER_KT="${KOTLIN_DIR}/BootResumeReceiver.kt"
RESUME_NOTICE_KT="${KOTLIN_DIR}/ResumeNotice.kt"
BG_LOCATION_KT="${KOTLIN_DIR}/BackgroundLocation.kt"
RESUME_WATCHDOG_KT="${KOTLIN_DIR}/ResumeWatchdog.kt"
SYSTEM_RESTRICTIONS_KT="${KOTLIN_DIR}/SystemRestrictions.kt"
SHUTDOWN_PROOF_KT="${KOTLIN_DIR}/ShutdownProof.kt"
CATCHUP_GATE_KT="${KOTLIN_DIR}/CatchupStopGate.kt"
MAIN_ACTIVITY_KT="${KOTLIN_DIR}/MainActivity.kt"
RESUME_GATE_DART="${REPO_ROOT}/haven/lib/src/services/background_resume_gate.dart"
TASK_DART="${REPO_ROOT}/haven/lib/src/services/background_location_task.dart"
LOCATION_CONSTS="${REPO_ROOT}/haven/lib/src/constants/location.dart"
LOCALE_PROVIDER="${REPO_ROOT}/haven/lib/src/providers/locale_provider.dart"
PUBSPEC_LOCK="${REPO_ROOT}/haven/pubspec.lock"

FAILED=0
fail() {
  echo "FAIL: $*" >&2
  FAILED=1
}

command -v xmllint >/dev/null 2>&1 || { echo "ERROR: xmllint (libxml2-utils) is required by this guard" >&2; exit 2; }
command -v jq >/dev/null 2>&1 || { echo "ERROR: jq is required by this guard (check 9b reads the locale ARBs)" >&2; exit 2; }

# --- comment-aware matching helpers (Dart/Swift) ---------------------------
# Emit $1 with /* */ block comments and // line comments stripped, ONE output
# line per input line (line numbers preserved). (Does not strip // inside string
# literals — acceptable: none of the guarded tokens contain // or /*.)
code_view() {
  awk '
    {
      line = $0; out = ""; i = 1; n = length(line)
      while (i <= n) {
        if (inblock) {
          e = index(substr(line, i), "*/")
          if (e == 0) { i = n + 1 } else { i += e + 1; inblock = 0 }
        } else {
          two = substr(line, i, 2)
          if (two == "/*") { inblock = 1; i += 2 }
          else if (two == "//") { i = n + 1 }
          else { out = out substr(line, i, 1); i += 1 }
        }
      }
      print out
    }' "$1"
}
# Every helper MATERIALISES the code_view output into a local BEFORE matching
# it, so an early-exiting consumer (grep -q / grep -m1 / head -1 / awk exit)
# cannot SIGPIPE the code_view awk mid-stream and — under `set -o pipefail` —
# flip a genuine match into a false miss (a nondeterministic, load-dependent
# flake: the awk dies with 141, which pipefail surfaces as the pipeline status).
first_code_line()   { local v; v="$(code_view "$2")"; grep -nF -m1 -- "$1" <<<"$v" | cut -d: -f1; }
first_code_line_e() { local v; v="$(code_view "$2")"; grep -nE -m1 -- "$1" <<<"$v" | cut -d: -f1; }
code_has()   { local v; v="$(code_view "$2")"; grep -qF -- "$1" <<<"$v"; }
code_has_e() { local v; v="$(code_view "$2")"; grep -qE -- "$1" <<<"$v"; }
# Value of the FIRST `<lhs> = "<value>"` (Swift) assignment, comment-stripped.
swift_str_value() { local v; v="$(code_view "$2")"; grep -oE "$1"' *= *"[^"]+"' <<<"$v" | grep -oE '"[^"]+"' | tr -d '"' | head -1; }
# Extract the (comment-stripped) body of the function whose signature contains $1.
fn_slice() {
  local v; v="$(code_view "$2")"
  awk -v sig="$1" "${LITERAL_FREE}"'
    index($0, sig) > 0 { inbody = 1 }
    inbody {
      print
      lfree = literal_free($0); o = gsub(/[{]/, "&", lfree); c = gsub(/[}]/, "&", lfree)
      depth += o - c
      if (seen && depth <= 0) exit
      if (o > 0) seen = 1
    }' <<<"$v"
}

# --- check 10: the presence-only logging scan ------------------------------
# One file, comment-stripped. Factored out of a hard-coded six-file loop so
# `--self-test` can drive it against fixtures, and because that loop was
# Swift/Dart-shaped: `LOG_FN` could not match a single Kotlin `Log.d(...)`, so
# every Kotlin line in the background path was scanned by nothing at all while
# this guard reported green.
LOG_FN='(NSLog|os_log|print|debugPrint|debugLog|Log\.[deiwv]\()'
# `\blocation\b` (word-boundaried) so the safe `locations=${result.locations
# Applied}` counter marker does NOT false-positive, while a real `${location}`
# still trips.
SENS='coordinate|latitude|longitude|coord|\blocation\b|geohash|pubkey|npub|nsec|privkey|seckey|secret|exporter|nostr_group|group_id|\blat\b|\blng\b|\blon\b'
# Error internals, in the three shapes the three languages actually write:
#   * Swift  — `\(error)`, `\(err)`, `.localizedDescription`.
#   * ANY    — a bare throwable as the LAST argument of a log call, i.e. the
#              3-argument `Log.e(TAG, "msg", e)`. Android prints the whole
#              stack trace for it, and no interpolation pattern can see it,
#              because the throwable never enters the format string.
#   * Kotlin — `$e` / `${t...}`: a string template renders the whole Throwable,
#              message and all. The redacted class-name idiom
#              (`${t::class.java.simpleName}`, the Kotlin twin of Dart's
#              `${e.runtimeType}`) is deliberately permitted.
# Dart is NOT scanned for `$e` here: `haven/test/lints/
# caught_error_interpolation_test.dart` parses the AST for exactly that, and
# permits the two release-safe sinks (`debugPrint`, `assert`) a grep cannot
# distinguish — it is strictly stronger than a pattern on this line would be.
ERR_ANY='localizedDescription|\\\(error\)|\\\(err\)|,[[:space:]]*(e|err|error|t)[[:space:]]*\)'
ERR_KT='\$\{?(e|err|error|t|throwable)\b'
ERR_KT_REDACTED='\$\{[A-Za-z_]+::class|\$\{[A-Za-z_]+\.javaClass'
presence_only_log_scan() { # <file>
  local f="$1" rc=0
  if [[ ! -f "$f" ]]; then
    fail "check 10: expected file not found: $f (a moved or renamed file is a guard failure, never a clean tree)"
    return 1
  fi

  local code
  code="$(code_view "$f")"
  if [[ -z "${code//[[:space:]]/}" ]]; then
    fail "check 10: $(basename "$f") holds no code to scan — an emptied or fully commented-out file must not read as a clean one"
    return 1
  fi

  local logs intp pub errl
  logs="$(printf '%s\n' "$code" | grep -nE "$LOG_FN")"
  # L2: the sensitive-INTERPOLATION scan runs over the WHOLE file (not just the
  # log-fn line) so a value interpolated on a CONTINUATION line of a multi-line
  # log call is caught. In these privacy-critical wake files any string
  # interpolation of a sensitive value is suspect, so a file-wide scan is the
  # right (stricter) stance — it does not depend on the interpolation sharing a
  # physical line with the log call.
  intp="$(printf '%s\n' "$code" | grep -niE '\\\([^)]*('"$SENS"')|\$\{[^}]*('"$SENS"')|\$('"$SENS"')' | head -1)"
  # %{public}-specifier + error-internals checks stay log-line-scoped (they are
  # about HOW a log call renders, not where a value appears).
  pub="$(printf '%s\n' "$logs" | grep -F '%{public}' | grep -iE "$SENS" | head -1)"
  errl="$(printf '%s\n' "$logs" | grep -E "$ERR_ANY" | head -1)"
  if [[ -z "$errl" && "$f" == *.kt ]]; then
    errl="$(printf '%s\n' "$logs" | grep -E "$ERR_KT" | grep -vE "$ERR_KT_REDACTED" | head -1)"
  fi

  [[ -z "$intp" ]] || { fail "$(basename "$f") interpolates a sensitive value into a string (likely a log leak): $intp"; rc=1; }
  [[ -z "$pub"  ]] || { fail "$(basename "$f") logs a sensitive value via os_log %{public}: $pub"; rc=1; }
  [[ -z "$errl" ]] || { fail "$(basename "$f") logs error internals (whole error / .localizedDescription / a throwable argument): $errl"; rc=1; }

  return "$rc"
}

# ===========================================================================
# CHECK 9b — the analytics / crash-reporting / advertising dependency surface.
# Written as a function over a tree ROOT so `--self-test` can drive it against
# hermetic fixtures; the real run passes $REPO_ROOT. See the header for the
# arrival paths it covers and the four it cannot.
# ===========================================================================

# Dependency-NAME tokens, matched as a substring of a name that stands in a
# DEPENDENCY POSITION — a pubspec/lock/Cargo key — and never as free text.
# "no analytics" in a comment, the `isMonitoringTool` manifest flag and a Dart
# identifier called `crashCount` are all legitimate and must not trip this.
# Names are lower-cased and hyphens folded to underscores first, so `unity-ads`
# and `unity_ads` are one token.
#
# TWO LAYERS, for the reason the header gives: a vendor roster alone let four
# real SDKs through under their real names. Tokens that are also ordinary
# English words (`usage`, `metrics`, `insights`, `apm`, `clarity`, `singular`)
# are anchored to whole underscore-separated words so they match a name's own
# component and not a fragment of a longer one.

# Layer 1 — what the package DOES. An SDK's name usually says it out loud, and
# this layer keeps matching when a vendor is renamed, acquired or forked.
TELEMETRY_NAME_DOES_RE='analytics|telemetry|(^|_)metrics?(_|$)|(^|_)usage(_|$)|(^|_)insights?(_|$)|(^|_)apm(_|$)|attribution|session_replay|sessionreplay|heatmap|error_report|crash|statsd|firebase_performance|firebase_inappmessaging|admob|(^|_)ads(_|$)|audience_network'

# Layer 2 — WHO ships it. Hand-maintained, and therefore always one SDK behind;
# it exists to catch the products people actually reach for, not to be complete.
TELEMETRY_NAME_VENDOR_RE='sentry|bugsnag|rollbar|instabug|raygun|embrace|datadog|newrelic|new_relic|dynatrace|appdynamics|appcenter|app_center|countly|amplitude|mixpanel|posthog|matomo|clevertap|braze|smartlook|fullstory|logrocket|aptabase|mparticle|flurry|appmetrica|umeng|bugly|honeycomb|(^|_)clarity(_|$)|openreplay|(^|_)glean(_|$)|uxcam|hotjar|mouseflow|contentsquare|moengage|webengage|leanplum|swrve|statsig|rudderstack|snowplow|(^|_)singular(_|$)|adbrix|quantcast|bugfender|appsignal|honeybadger|airbrake|sumologic|loggly|applovin|ironsource|facebook_app_events|appsflyer|adjust_sdk|branch_sdk|kochava|tenjin|tapjoy|vungle|chartboost|inmobi|appodeal'

TELEMETRY_NAME_RE="${TELEMETRY_NAME_DOES_RE}|${TELEMETRY_NAME_VENDOR_RE}"

# Gradle plugin ids, Maven coordinates and CocoaPods names. Matched
# case-insensitively against COMMENT-STRIPPED lines of a build file, which is
# the native half a Dart-only scan misses entirely: `firebase_analytics` never
# has to appear in pubspec.yaml for the Firebase Analytics SDK to be linked in.
TELEMETRY_NATIVE_RE='google-services|firebase-analytics|firebase-crashlytics|firebase-perf|firebase-inappmessaging|firebase\.crashlytics|play-services-ads|play-services-measurement|google\.android\.ump|google-mobile-ads|googlemobileads|io\.sentry|sentry-android|sentry-cocoa|com\.bugsnag|com\.newrelic|com\.datadoghq|com\.dynatrace|com\.appdynamics|com\.appsflyer|appsflyerframework|com\.adjust|com\.amplitude|com\.mixpanel|com\.applovin|unity3d\.ads|com\.ironsource|io\.branch|com\.crashlytics|com\.smartlook|io\.embrace|microsoft\.appcenter|microsoft\.clarity|openreplay|mozilla\.telemetry|ch\.acra|io\.uxcam|com\.singular|ly\.count\.android|com\.posthog|com\.segment|com\.instabug|tencent\.bugly|com\.umeng|facebook-android-sdk|firebase/analytics|firebase/crashlytics|firebase/performance'

# android:name attributes an ad/analytics SDK requires to function at all.
TELEMETRY_MANIFEST_RE='google\.android\.gms\.ads|com\.google\.firebase|firebase_|crashlytics|analytics|io\.sentry|appsflyer|com\.adjust|amplitude|applovin|bugsnag|instabug|datadog|newrelic|unity3d\.ads|ironsource|appmetrica'

# Info.plist keys that only an analytics, attribution or ad SDK ever needs.
TELEMETRY_PLIST_KEYS=(
  NSUserTrackingUsageDescription
  NSAdvertisingAttributionReportEndpoint
  SKAdNetworkItems
  GADApplicationIdentifier
  GADIsAdManagerApp
  GADDelayAppMeasurementInit
  FirebaseAppDelegateProxyEnabled
  FirebaseAutomaticScreenReportingEnabled
  FirebaseCrashlyticsCollectionEnabled
  FirebaseDataCollectionDefaultEnabled
  AppsFlyerDevKey
  BugsnagAPIKey
  SentryDSN
  InstabugToken
)

# PrivacyInfo.xcprivacy collection purposes. Apple's list separates "this app
# works" from "we measure you"; the second and third are the claim's own words.
TELEMETRY_PRIVACY_PURPOSES=(
  NSPrivacyCollectedDataTypePurposeAnalytics
  NSPrivacyCollectedDataTypePurposeThirdPartyAdvertising
  NSPrivacyCollectedDataTypePurposeDeveloperAdvertising
)

# Files that exist for no reason other than to configure one of these SDKs.
TELEMETRY_MARKER_FILES=(
  haven/android/app/google-services.json
  haven/android/google-services.json
  haven/android/app/agconnect-services.json
  haven/ios/Runner/GoogleService-Info.plist
  haven/ios/GoogleService-Info.plist
  haven/sentry.properties
  haven/android/sentry.properties
  haven/ios/sentry.properties
)

# Gradle/Kotlin-DSL comment view. NOT the shared `code_view`: that one strips
# from any `//` to end of line, which eats the tail of every `https://` URL —
# and a custom Maven repo URL (`uri("https://sentry.io/maven")`) is precisely
# where a coordinate hides. A `//` preceded by `:` is therefore left alone.
gradle_code_view() {
  awk '
    {
      line = $0; out = ""; i = 1; n = length(line)
      while (i <= n) {
        if (inblock) {
          e = index(substr(line, i), "*/")
          if (e == 0) { i = n + 1 } else { i += e + 1; inblock = 0 }
        } else {
          two = substr(line, i, 2)
          prev = (i > 1) ? substr(line, i - 1, 1) : ""
          if (two == "/*") { inblock = 1; i += 2 }
          else if (two == "//" && prev != ":") { i = n + 1 }
          else { out = out substr(line, i, 1); i += 1 }
        }
      }
      print out
    }' "$1"
}

# --- dependency-position extractors ----------------------------------------
# Each prints one "<line>\t[<section>\t]<name>" per position and nothing else.
# The floors in the scan count these lines, so a manifest that was renamed or
# reshaped yields zero and FAILS instead of certifying a clean tree.

# pubspec keys under dependencies / dev_dependencies / dependency_overrides.
# `#` to end of line is dropped first: the key is always left of any comment,
# so over-eager stripping can hide no dependency, only a comment about one.
pubspec_dep_names() { # <pubspec.yaml>
  awk '
    { line = $0; sub(/#.*/, "", line) }
    line ~ /^[A-Za-z_][A-Za-z0-9_]*:/ { sec = line; sub(/:.*/, "", sec); next }
    (sec == "dependencies" || sec == "dev_dependencies" || sec == "dependency_overrides") \
      && line ~ /^[ \t]+[A-Za-z0-9_]+:/ {
        name = line; sub(/^[ \t]+/, "", name); sub(/:.*/, "", name)
        print NR "\t" sec "\t" name
      }' "$1"
}

# pubspec.lock package blocks: a bare `  <name>:` at exactly two spaces under
# `packages:`. Everything deeper is that package's metadata.
pubspec_lock_names() { # <pubspec.lock>
  awk '
    { line = $0; sub(/#.*/, "", line) }
    line ~ /^[A-Za-z_][A-Za-z0-9_]*:/ { sec = line; sub(/:.*/, "", sec); next }
    sec == "packages" && line ~ /^  [A-Za-z0-9_]+:[ \t]*$/ {
      name = line; sub(/^[ \t]+/, "", name); sub(/:.*/, "", name)
      print NR "\t" name
    }' "$1"
}

# Cargo keys under [dependencies] / [dev-dependencies] / [build-dependencies],
# including their `[target.'cfg(...)'.dependencies]` and `[dependencies.foo]`
# forms.
cargo_dep_names() { # <Cargo.toml>
  awk '
    { line = $0; sub(/#.*/, "", line) }
    line ~ /^[ \t]*\[/ {
      sec = line; sub(/^[ \t]*\[+/, "", sec); sub(/\]+[ \t]*$/, "", sec)
      if (sec ~ /(^|\.)(dependencies|dev-dependencies|build-dependencies)\.[A-Za-z0-9_-]+$/) {
        n = sec; sub(/.*\./, "", n); print NR "\t" n
      }
      next
    }
    sec ~ /(^|\.)(dependencies|dev-dependencies|build-dependencies)$/ \
      && line ~ /^[A-Za-z0-9_-]+[ \t]*=/ {
        name = line; sub(/[ \t]*=.*/, "", name); print NR "\t" name
      }' "$1"
}

# Every resolved crate, direct or transitive — the Rust twin of pubspec.lock.
cargo_lock_names() { # <Cargo.lock>
  awk -F'"' '/^name = "/ { print NR "\t" $2 }' "$1"
}

telemetry_name_hit() { # <name> -> 0 when the name is an analytics/crash/ad SDK
  local n="${1,,}"
  grep -qE "${TELEMETRY_NAME_RE}" <<<"${n//-/_}"
}

# ---------------------------------------------------------------------------
# telemetry_dependency_scan <tree-root>   -> 0 clean, 1 violated or vacuous
# ---------------------------------------------------------------------------
telemetry_dependency_scan() {
  local root="$1" fail=0
  local n_files=0 n_dep=0 n_dep_main=0 n_dep_dev=0 n_lock=0 n_rust=0
  local n_gradle=0 n_gradle_lines=0
  local n_plist=0 n_manifest=0 n_pods=0

  t_fail() { echo "FAIL: 9b: $*" >&2; fail=1; }

  # -- Dart, direct and dev --------------------------------------------------
  local pubspec="${root}/haven/pubspec.yaml"
  if [[ ! -f "${pubspec}" ]]; then
    t_fail "haven/pubspec.yaml is missing. The dependency scan has nothing to \
read, which is a guard failure — if the app moved, move this scan with it."
  else
    n_files=$(( n_files + 1 ))
    local deps ln sec name
    deps="$(pubspec_dep_names "${pubspec}")"
    [[ -n "${deps}" ]] && n_dep="$(grep -c '' <<<"${deps}")"
    # Floored PER SECTION, never on the sum: on one combined count, renaming
    # `dependencies:` alone is covered by the dev_dependencies positions and
    # passes — which is precisely what the message below claims to catch.
    # `dependency_overrides:` is legitimately absent from this pubspec and is
    # scanned when present, so it gets no floor.
    n_dep_main="$(awk -F'\t' '$2 == "dependencies"' <<<"${deps}" | grep -c '[^[:space:]]')"
    n_dep_dev="$(awk -F'\t' '$2 == "dev_dependencies"' <<<"${deps}" | grep -c '[^[:space:]]')"
    local empty_sections=()
    (( n_dep_main > 0 )) || empty_sections+=('dependencies')
    (( n_dep_dev > 0 ))  || empty_sections+=('dev_dependencies')
    if (( ${#empty_sections[@]} > 0 )); then
      t_fail "haven/pubspec.yaml yielded no dependency positions under: \
${empty_sections[*]} (dependencies=${n_dep_main}, dev_dependencies=${n_dep_dev}). \
That heading was renamed or its entries reshaped, so the half of this scan that \
reads it examined nothing and would stay green forever."
    fi
    while IFS=$'\t' read -r ln sec name; do
      [[ -n "${name}" ]] || continue
      telemetry_name_hit "${name}" || continue
      if [[ "${sec}" == "dev_dependencies" ]]; then
        t_fail "haven/pubspec.yaml:${ln} declares '${name}' under \
dev_dependencies. A dev dependency fails this check on purpose: Flutter \
registers dev-dependency plugins in GeneratedPluginRegistrant for RELEASE \
builds (the reason build.gradle.kts carries a compileOnly integration_test \
workaround), it reports from every developer and CI device regardless, and the \
claim invites the reader to check the source — where it is indistinguishable \
from a shipped one."
      else
        t_fail "haven/pubspec.yaml:${ln} declares '${name}' under ${sec}. \
Haven ships no analytics, crash-reporting or advertising code; that is a \
Rule-10 decision, not a dependency to add quietly."
      fi
    done <<<"${deps}"
  fi

  # -- Dart, transitive ------------------------------------------------------
  local lock="${root}/haven/pubspec.lock"
  if [[ ! -f "${lock}" ]]; then
    t_fail "haven/pubspec.lock is missing. It is the only place the TRANSITIVE \
graph is visible — an SDK pulled in by an innocent-looking package appears \
there and in no manifest a human writes."
  else
    n_files=$(( n_files + 1 ))
    local locks
    locks="$(pubspec_lock_names "${lock}")"
    [[ -n "${locks}" ]] && n_lock="$(grep -c '' <<<"${locks}")"
    if (( n_lock == 0 )); then
      t_fail "haven/pubspec.lock yielded no package entries — its packages: \
section changed shape, so the transitive half of this scan examined nothing."
    fi
    while IFS=$'\t' read -r ln name; do
      [[ -n "${name}" ]] || continue
      telemetry_name_hit "${name}" || continue
      t_fail "haven/pubspec.lock:${ln} resolves '${name}', an \
analytics/crash-reporting/advertising package. It is transitive — no manifest \
in this repo names it — but it ships, and the claim is about what ships."
    done <<<"${locks}"
  fi

  # -- Rust: the core is compiled into the app -------------------------------
  local manifest_path
  for manifest_path in haven-core/Cargo.toml haven/rust_builder/Cargo.toml; do
    if [[ ! -f "${root}/${manifest_path}" ]]; then
      t_fail "${manifest_path} is missing — the Rust half of the app is \
unscanned, and a reporting crate there ships exactly as a Dart package does."
      continue
    fi
    n_files=$(( n_files + 1 ))
    local rust_deps
    rust_deps="$(cargo_dep_names "${root}/${manifest_path}")"
    if [[ -z "${rust_deps}" ]]; then
      t_fail "${manifest_path} yielded no dependency positions — its \
[dependencies] tables moved or changed shape."
      continue
    fi
    n_rust=$(( n_rust + $(grep -c '' <<<"${rust_deps}") ))
    while IFS=$'\t' read -r ln name; do
      [[ -n "${name}" ]] || continue
      telemetry_name_hit "${name}" || continue
      t_fail "${manifest_path}:${ln} declares the crate '${name}'. The Rust \
core is linked into the shipped app, so a reporting crate there falsifies the \
claim exactly as a Flutter plugin would."
    done <<<"${rust_deps}"
  done
  for manifest_path in haven-core/Cargo.lock haven/rust_builder/Cargo.lock; do
    if [[ ! -f "${root}/${manifest_path}" ]]; then
      t_fail "${manifest_path} is missing — the transitive Rust graph is \
unscanned."
      continue
    fi
    n_files=$(( n_files + 1 ))
    local rust_locks
    rust_locks="$(cargo_lock_names "${root}/${manifest_path}")"
    if [[ -z "${rust_locks}" ]]; then
      t_fail "${manifest_path} yielded no crate names — the lockfile format \
changed, so this scan examined nothing."
      continue
    fi
    n_rust=$(( n_rust + $(grep -c '' <<<"${rust_locks}") ))
    while IFS=$'\t' read -r ln name; do
      [[ -n "${name}" ]] || continue
      telemetry_name_hit "${name}" || continue
      t_fail "${manifest_path}:${ln} resolves the crate '${name}', a \
telemetry/crash-reporting crate, into the shipped Rust core."
    done <<<"${rust_locks}"
  done

  # -- Android build files: the layer a pubspec scan cannot see ---------------
  local gradle_files=() gf
  while IFS= read -r gf; do
    [[ -n "${gf}" ]] && gradle_files+=("${gf}")
  done < <(find "${root}/haven/android" -type f \( -name '*.gradle' -o -name '*.gradle.kts' \) \
    -not -path '*/build/*' -not -path '*/.gradle/*' 2>/dev/null | sort)
  if (( ${#gradle_files[@]} == 0 )); then
    t_fail "no *.gradle/*.gradle.kts files found under haven/android. Firebase \
Analytics and Crashlytics arrive as a Gradle plugin, not a Dart package, so \
with these files unreadable the scan's native half certifies nothing."
  else
    n_gradle="${#gradle_files[@]}"
    n_files=$(( n_files + n_gradle ))
    for gf in "${gradle_files[@]}"; do
      local view hits n_lines
      view="$(gradle_code_view "${gf}")"
      # The floor is PER FILE, and it is on CODE LINES rather than on the file
      # count: a build file truncated to nothing still counts toward a total of
      # files, so counting files never floored anything. Emptying both of them
      # used to leave this scan green with nothing read at all.
      n_lines="$(grep -c '[^[:space:]]' <<<"${view}")"
      n_gradle_lines=$(( n_gradle_lines + n_lines ))
      if (( n_lines == 0 )); then
        t_fail "${gf#"${root}/"} contains no executable build code. A Gradle \
file emptied (or commented out entirely) is unreadable to this scan, and the \
Gradle layer is the only place a Firebase Analytics or Crashlytics plugin ever \
appears — a Dart-only scan would never see it."
        continue
      fi
      hits="$(grep -inE "${TELEMETRY_NATIVE_RE}|${TELEMETRY_NAME_RE}" <<<"${view}")"
      [[ -z "${hits}" ]] && continue
      t_fail "${gf#"${root}/"} applies an analytics/crash-reporting/ad SDK in \
executable build code: ${hits//$'\n'/ | }. A Gradle plugin or Maven coordinate \
links the SDK in without ever appearing in pubspec.yaml."
    done
  fi

  # -- AndroidManifest components (xmllint: an XML comment is not a component) -
  local android_manifest="${root}/haven/android/app/src/main/AndroidManifest.xml"
  if [[ ! -f "${android_manifest}" ]]; then
    t_fail "haven/android/app/src/main/AndroidManifest.xml is missing — AdMob's \
APPLICATION_ID meta-data and Sentry's io.sentry.dsn would go unseen."
  elif ! xmllint --nonet --noout "${android_manifest}" 2>/dev/null; then
    t_fail "haven/android/app/src/main/AndroidManifest.xml is not well-formed \
XML; this scan cannot read it."
  else
    n_files=$(( n_files + 1 ))
    local names
    names="$(xmllint --nonet --xpath "//*[@*[local-name()='name']]/@*[local-name()='name']" \
      "${android_manifest}" 2>/dev/null | tr ' ' '\n' | grep -c 'name=')"
    n_manifest="${names:-0}"
    if (( n_manifest == 0 )); then
      t_fail "haven/android/app/src/main/AndroidManifest.xml declares no \
android:name attributes — the manifest changed shape and this scan read nothing."
    fi
    local bad
    bad="$(xmllint --nonet --xpath "//*[@*[local-name()='name']]/@*[local-name()='name']" \
      "${android_manifest}" 2>/dev/null | tr ' ' '\n' | grep -iE "${TELEMETRY_MANIFEST_RE}")"
    if [[ -n "${bad}" ]]; then
      t_fail "AndroidManifest.xml registers an analytics/ad component: \
${bad//$'\n'/ | }. AdMob cannot initialise without its APPLICATION_ID \
meta-data and Sentry cannot without its DSN, so this is the manifest half of \
an SDK that is already linked."
    fi
  fi

  # -- iOS Info.plist: KEYS, never free text ---------------------------------
  local ios_plist="${root}/haven/ios/Runner/Info.plist"
  if [[ ! -f "${ios_plist}" ]]; then
    t_fail "haven/ios/Runner/Info.plist is missing — SKAdNetworkItems and \
NSUserTrackingUsageDescription would go unseen."
  elif ! xmllint --nonet --noout "${ios_plist}" 2>/dev/null; then
    t_fail "haven/ios/Runner/Info.plist is not well-formed XML; this scan \
cannot read it."
  else
    n_files=$(( n_files + 1 ))
    n_plist="$(xmllint --nonet --xpath "count(//key)" "${ios_plist}" 2>/dev/null || echo 0)"
    if [[ "${n_plist}" == "0" ]]; then
      t_fail "haven/ios/Runner/Info.plist contains no <key> elements — it \
changed shape and this scan read nothing."
    fi
    local k count
    for k in "${TELEMETRY_PLIST_KEYS[@]}"; do
      count="$(xmllint --nonet --xpath "count(//key[text()='${k}'])" "${ios_plist}" 2>/dev/null || echo 0)"
      [[ "${count}" == "0" ]] && continue
      t_fail "haven/ios/Runner/Info.plist declares ${k}. Nothing but an \
analytics, attribution or advertising SDK needs that key."
    done
  fi

  # -- PrivacyInfo.xcprivacy: Apple's machine-readable twin of the claim ------
  local xcprivacy="${root}/haven/ios/Runner/PrivacyInfo.xcprivacy"
  if [[ ! -f "${xcprivacy}" ]]; then
    t_fail "haven/ios/Runner/PrivacyInfo.xcprivacy is missing. It is where \
Haven tells Apple, machine-readably, that it does not track — deleting it does \
not make the claim true, it makes it uncheckable."
  elif ! xmllint --nonet --noout "${xcprivacy}" 2>/dev/null; then
    t_fail "haven/ios/Runner/PrivacyInfo.xcprivacy is not well-formed XML; \
this scan cannot read it."
  else
    n_files=$(( n_files + 1 ))
    local tracking domains purpose count
    tracking="$(xmllint --nonet --xpath \
      "local-name(//key[text()='NSPrivacyTracking']/following-sibling::*[1])" \
      "${xcprivacy}" 2>/dev/null)"
    if [[ "${tracking}" != "false" ]]; then
      t_fail "PrivacyInfo.xcprivacy declares NSPrivacyTracking = \
'${tracking:-absent}', which must be 'false'. Any ad or attribution SDK forces \
this to true, and the app then tells Apple the opposite of what it tells the \
user."
    fi
    domains="$(xmllint --nonet --xpath \
      "count(//key[text()='NSPrivacyTrackingDomains']/following-sibling::array[1]/string)" \
      "${xcprivacy}" 2>/dev/null || echo 0)"
    if [[ "${domains}" != "0" ]]; then
      t_fail "PrivacyInfo.xcprivacy lists ${domains} NSPrivacyTrackingDomains. \
That array is the list of hosts the app reports to; it must stay empty."
    fi
    for purpose in "${TELEMETRY_PRIVACY_PURPOSES[@]}"; do
      count="$(xmllint --nonet --xpath "count(//string[text()='${purpose}'])" \
        "${xcprivacy}" 2>/dev/null || echo 0)"
      [[ "${count}" == "0" ]] && continue
      t_fail "PrivacyInfo.xcprivacy declares the collection purpose ${purpose}. \
Haven collects location for app functionality only; measuring or advertising \
against it is the thing the claim says does not happen."
    done
    count="$(xmllint --nonet --xpath \
      "count(//key[text()='NSPrivacyCollectedDataTypeTracking']/following-sibling::true)" \
      "${xcprivacy}" 2>/dev/null || echo 0)"
    if [[ "${count}" != "0" ]]; then
      t_fail "PrivacyInfo.xcprivacy marks a collected data type as used for \
TRACKING (NSPrivacyCollectedDataTypeTracking = true)."
    fi
  fi

  # -- CocoaPods, when a Podfile is committed (it is generated at build time) -
  local podfile="${root}/haven/ios/Podfile"
  if [[ -f "${podfile}" ]]; then
    n_files=$(( n_files + 1 ))
    n_pods=1
    local pod_hits
    pod_hits="$(sed 's/#.*$//' "${podfile}" | grep -inE "${TELEMETRY_NATIVE_RE}|${TELEMETRY_NAME_RE}")"
    if [[ -n "${pod_hits}" ]]; then
      t_fail "haven/ios/Podfile installs an analytics/crash-reporting/ad pod: \
${pod_hits//$'\n'/ | }."
    fi
  fi

  # -- files that only exist to configure one of these SDKs ------------------
  local marker
  for marker in "${TELEMETRY_MARKER_FILES[@]}"; do
    [[ -e "${root}/${marker}" ]] || continue
    t_fail "${marker} exists. That file has exactly one purpose — configuring \
an analytics/crash-reporting SDK — so its presence is the SDK, whatever the \
build files say."
  done

  # The anti-vacuity report: a moved manifest must never read as a clean tree,
  # so what was actually examined is printed on every run, pass or fail.
  printf '  9b: dependency surface examined %d file(s) — %d pubspec position(s) (%d dependencies / %d dev_dependencies), %d locked package(s), %d Rust dependency name(s), %d Gradle file(s)/%d code line(s), %d Info.plist key(s), %d manifest component(s), %d Podfile(s).\n' \
    "${n_files}" "${n_dep}" "${n_dep_main}" "${n_dep_dev}" "${n_lock}" \
    "${n_rust}" "${n_gradle}" "${n_gradle_lines}" "${n_plist}" \
    "${n_manifest}" "${n_pods}"

  (( fail == 0 ))
}

# ---------------------------------------------------------------------------
# Self-test for check 9b — hermetic fixtures, no repo state.
#
# Every arrival path gets a fixture that fails for its OWN reason, every
# anti-vacuity floor gets one, and both false-positive directions are pinned:
# prose naming every banned SDK (a pubspec comment, a Gradle comment, an
# Info.plist usage string, a Cargo comment, an XML comment) must stay green,
# because a guard that forbids explaining itself gets the explanation deleted
# instead of the code. Every fixture must also exercise an input of its OWN: a
# case whose mutation is `:` re-runs its predecessor under a new label and
# reports coverage of nothing.
# ---------------------------------------------------------------------------

# An EXACT pin, not a floor. A floor lets fixtures be deleted down to it in
# silence — the failure this repo has already seen once, where MIN_CASES sat ten
# below the real count and ten cases could have gone without a red run. Equality
# turns every deletion into a visible one-line diff here.
EXPECTED_FIXTURES=61

telemetry_self_test() {
  local tmp root fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN
  root="${tmp}/tree"

  # The committed shapes, reduced: a real dependency list (whose names include
  # the ones that must NOT trip — image_cropper, shared_preferences, and the
  # nearest real neighbours of the name tokens: leak_tracker, lazy_static,
  # backtrace, android_logger), the real `isMonitoringTool` meta-data, and a
  # usage description that says the words "analytics" and "crash reports" out
  # loud.
  _seed() {
    mkdir -p "${root}/haven/android/app/src/main" "${root}/haven/ios/Runner" \
      "${root}/haven-core" "${root}/haven/rust_builder"
    cat > "${root}/haven/pubspec.yaml" <<'YAML'
name: haven
description: Private, end-to-end encrypted family location sharing.

dependencies:
  flutter:
    sdk: flutter
  geolocator: ^14.0.0
  image_cropper: ^12.2.1
  shared_preferences: ^2.5.0

dev_dependencies:
  flutter_test:
    sdk: flutter
  very_good_analysis: ^8.0.0
  leak_tracker: ^11.0.0

flutter:
  uses-material-design: true
YAML
    cat > "${root}/haven/pubspec.lock" <<'YAML'
packages:
  archive:
    dependency: transitive
    description:
      name: archive
      url: "https://pub.dev"
    source: hosted
    version: "4.0.0"
  geolocator:
    dependency: "direct main"
    description:
      name: geolocator
      url: "https://pub.dev"
    source: hosted
    version: "14.0.0"
sdks:
  dart: ">=3.10.7 <4.0.0"
YAML
    cat > "${root}/haven-core/Cargo.toml" <<'TOML'
[package]
name = "haven-core"

[dependencies]
nostr = "0.44"
zeroize = { version = "1.8", features = ["zeroize_derive"] }

[dev-dependencies]
proptest = "1.5"
TOML
    cat > "${root}/haven-core/Cargo.lock" <<'TOML'
[[package]]
name = "nostr"
version = "0.44.0"

[[package]]
name = "zeroize"
version = "1.8.1"

[[package]]
name = "backtrace"
version = "0.3.75"

[[package]]
name = "android_logger"
version = "0.15.1"
TOML
    cat > "${root}/haven/rust_builder/Cargo.toml" <<'TOML'
[package]
name = "rust_lib_haven"

[dependencies]
haven-core = { path = "../../haven-core" }
flutter_rust_bridge = "=2.11.1"
TOML
    cat > "${root}/haven/rust_builder/Cargo.lock" <<'TOML'
[[package]]
name = "flutter_rust_bridge"
version = "2.11.1"
TOML
    cat > "${root}/haven/android/app/build.gradle.kts" <<'KTS'
plugins {
    id("com.android.application")
    id("kotlin-android")
    id("dev.flutter.flutter-gradle-plugin")
}

dependencies {
    compileOnly(project(":integration_test"))
}
KTS
    cat > "${root}/haven/android/settings.gradle.kts" <<'KTS'
pluginManagement {
    repositories {
        google()
        mavenCentral()
    }
}
include(":app")
KTS
    cat > "${root}/haven/android/app/src/main/AndroidManifest.xml" <<'XML'
<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <application android:name=".HavenApplication">
        <activity android:name=".MainActivity"/>
        <meta-data android:name="flutterEmbedding" android:value="2"/>
        <meta-data android:name="isMonitoringTool" android:value="true"/>
    </application>
</manifest>
XML
    cat > "${root}/haven/ios/Runner/Info.plist" <<'XML'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>haven</string>
  <key>NSLocationWhenInUseUsageDescription</key>
  <string>Haven shares your location with your circles. It sends no analytics and no crash reports.</string>
</dict></plist>
XML
    cat > "${root}/haven/ios/Runner/PrivacyInfo.xcprivacy" <<'XML'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>NSPrivacyTracking</key><false/>
  <key>NSPrivacyTrackingDomains</key><array/>
  <key>NSPrivacyCollectedDataTypes</key><array><dict>
    <key>NSPrivacyCollectedDataType</key><string>NSPrivacyCollectedDataTypePreciseLocation</string>
    <key>NSPrivacyCollectedDataTypeTracking</key><false/>
    <key>NSPrivacyCollectedDataTypePurposes</key>
    <array><string>NSPrivacyCollectedDataTypePurposeAppFunctionality</string></array>
  </dict></array>
</dict></plist>
XML
  }

  _case() { # _case <label> <want-rc> <mutation, evaluated with $root set>
    local label="$1" want="$2" mutation="$3" got=0
    checked=$(( checked + 1 ))
    rm -rf "${root}"
    _seed
    eval "${mutation}"
    ( telemetry_dependency_scan "${root}" ) >/dev/null 2>&1 || got=$?
    if [[ "${got}" -eq "${want}" ]]; then
      printf '  \033[1;32mPASS\033[0m %s (rc=%d)\n' "${label}" "${got}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%d, got rc=%d)\n' \
        "${label}" "${want}" "${got}" >&2
      fails=1
    fi
  }

  printf '\033[1;34m[check_m7_native_wake_guards]\033[0m self-test: check 9b, the no-telemetry dependency surface\n'

  # (1) Positive control first: a guard hard-coded to fail passes every
  #     negative fixture below and looks perfect.
  _case 'the committed dependency surface passes' 0 ':'

  # -- Dart: direct, dev, transitive ----------------------------------------
  _case 'a direct sentry_flutter dependency FAILS' 1 \
    'sed -i "s/  geolocator: ^14.0.0/  geolocator: ^14.0.0\n  sentry_flutter: ^8.0.0/" "${root}/haven/pubspec.yaml"'
  _case 'a direct firebase_analytics dependency FAILS' 1 \
    'sed -i "s/  geolocator: ^14.0.0/  geolocator: ^14.0.0\n  firebase_analytics: ^11.0.0/" "${root}/haven/pubspec.yaml"'
  _case 'a direct google_mobile_ads dependency FAILS' 1 \
    'sed -i "s/  geolocator: ^14.0.0/  geolocator: ^14.0.0\n  google_mobile_ads: ^5.0.0/" "${root}/haven/pubspec.yaml"'
  # The four an adversarial review added under their REAL names while this check
  # stayed green (2026-08-13). One fixture each: they failed for four different
  # reasons — one is a bare English word, three are vendor names nothing on the
  # old roster resembled — and a single combined fixture would go green again
  # the moment any one of the four tokens was dropped.
  _case "Google's own 'usage' analytics package FAILS" 1 \
    'sed -i "s/  geolocator: ^14.0.0/  geolocator: ^14.0.0\n  usage: ^4.1.1/" "${root}/haven/pubspec.yaml"'
  _case 'clarity_flutter (Microsoft Clarity) FAILS' 1 \
    'sed -i "s/  geolocator: ^14.0.0/  geolocator: ^14.0.0\n  clarity_flutter: ^3.0.0/" "${root}/haven/pubspec.yaml"'
  _case 'openreplay_flutter FAILS' 1 \
    'sed -i "s/  geolocator: ^14.0.0/  geolocator: ^14.0.0\n  openreplay_flutter: ^1.0.0/" "${root}/haven/pubspec.yaml"'
  _case 'glean_flutter (Mozilla telemetry) FAILS' 1 \
    'sed -i "s/  geolocator: ^14.0.0/  geolocator: ^14.0.0\n  glean_flutter: ^1.0.0/" "${root}/haven/pubspec.yaml"'
  # dev_dependencies fail on purpose — see the header for why "it does not
  # ship" is not true in this repo.
  _case 'sentry_flutter under dev_dependencies FAILS' 1 \
    'sed -i "s/  very_good_analysis: ^8.0.0/  very_good_analysis: ^8.0.0\n  sentry_flutter: ^8.0.0/" "${root}/haven/pubspec.yaml"'
  _case 'a dependency_overrides entry FAILS' 1 \
    'printf "\ndependency_overrides:\n  amplitude_flutter: ^4.0.0\n" >> "${root}/haven/pubspec.yaml"'
  _case 'a TRANSITIVE crashlytics package in the lockfile FAILS' 1 \
    'sed -i "s/^  geolocator:/  firebase_crashlytics:\n    dependency: transitive\n    description:\n      name: firebase_crashlytics\n      url: \"https:\/\/pub.dev\"\n    source: hosted\n    version: \"4.0.0\"\n  geolocator:/" "${root}/haven/pubspec.lock"'

  # -- Rust: the core is part of the app ------------------------------------
  _case 'a sentry crate in haven-core FAILS' 1 \
    'sed -i "s/^nostr = \"0.44\"/nostr = \"0.44\"\nsentry = \"0.34\"/" "${root}/haven-core/Cargo.toml"'
  _case 'a telemetry crate in a [dependencies.x] table FAILS' 1 \
    'printf "\n[dependencies.opentelemetry]\nversion = \"0.24\"\n" >> "${root}/haven-core/Cargo.toml"'
  _case 'a transitive crate in Cargo.lock FAILS' 1 \
    'printf "\n[[package]]\nname = \"sentry-core\"\nversion = \"0.34.0\"\n" >> "${root}/haven-core/Cargo.lock"'
  _case 'a telemetry crate in rust_builder FAILS' 1 \
    'sed -i "s/^flutter_rust_bridge = \"=2.11.1\"/flutter_rust_bridge = \"=2.11.1\"\ndatadog-tracing = \"0.1\"/" "${root}/haven/rust_builder/Cargo.toml"'

  # -- Android: the layer a Dart-only scan misses entirely -------------------
  _case 'the google-services Gradle plugin FAILS' 1 \
    'sed -i "s/    id(\"kotlin-android\")/    id(\"kotlin-android\")\n    id(\"com.google.gms.google-services\")/" "${root}/haven/android/app/build.gradle.kts"'
  _case 'the Crashlytics Gradle plugin FAILS' 1 \
    'sed -i "s/    id(\"kotlin-android\")/    id(\"kotlin-android\")\n    id(\"com.google.firebase.crashlytics\")/" "${root}/haven/android/app/build.gradle.kts"'
  _case 'a firebase-analytics Maven coordinate FAILS' 1 \
    'sed -i "s|    compileOnly(project(\":integration_test\"))|    compileOnly(project(\":integration_test\"))\n    implementation(\"com.google.firebase:firebase-analytics:22.0.0\")|" "${root}/haven/android/app/build.gradle.kts"'
  _case 'a play-services-ads coordinate in the ROOT build file FAILS' 1 \
    'printf "\ndependencies {\n    implementation(\"com.google.android.gms:play-services-ads:23.0.0\")\n}\n" >> "${root}/haven/android/settings.gradle.kts"'
  _case 'an AdMob APPLICATION_ID meta-data FAILS' 1 \
    'sed -i "s|<activity android:name=\".MainActivity\"/>|<activity android:name=\".MainActivity\"/><meta-data android:name=\"com.google.android.gms.ads.APPLICATION_ID\" android:value=\"ca-app-pub-0\"/>|" "${root}/haven/android/app/src/main/AndroidManifest.xml"'
  _case 'a google-services.json FAILS on presence alone' 1 \
    'printf "{}" > "${root}/haven/android/app/google-services.json"'
  _case 'a sentry.properties FAILS on presence alone' 1 \
    'printf "defaults.project=haven\n" > "${root}/haven/android/sentry.properties"'

  # -- iOS -------------------------------------------------------------------
  _case 'NSUserTrackingUsageDescription FAILS' 1 \
    'sed -i "s|<key>CFBundleName</key><string>haven</string>|<key>CFBundleName</key><string>haven</string><key>NSUserTrackingUsageDescription</key><string>Improve ads</string>|" "${root}/haven/ios/Runner/Info.plist"'
  _case 'SKAdNetworkItems FAILS' 1 \
    'sed -i "s|<key>CFBundleName</key><string>haven</string>|<key>CFBundleName</key><string>haven</string><key>SKAdNetworkItems</key><array/>|" "${root}/haven/ios/Runner/Info.plist"'
  _case 'GADApplicationIdentifier FAILS' 1 \
    'sed -i "s|<key>CFBundleName</key><string>haven</string>|<key>CFBundleName</key><string>haven</string><key>GADApplicationIdentifier</key><string>ca-app-pub-0</string>|" "${root}/haven/ios/Runner/Info.plist"'
  _case 'NSPrivacyTracking flipped to true FAILS' 1 \
    'sed -i "s|<key>NSPrivacyTracking</key><false/>|<key>NSPrivacyTracking</key><true/>|" "${root}/haven/ios/Runner/PrivacyInfo.xcprivacy"'
  _case 'a declared tracking domain FAILS' 1 \
    'sed -i "s|<key>NSPrivacyTrackingDomains</key><array/>|<key>NSPrivacyTrackingDomains</key><array><string>app-measurement.com</string></array>|" "${root}/haven/ios/Runner/PrivacyInfo.xcprivacy"'
  _case 'an Analytics collection purpose FAILS' 1 \
    'sed -i "s|NSPrivacyCollectedDataTypePurposeAppFunctionality|NSPrivacyCollectedDataTypePurposeAnalytics|" "${root}/haven/ios/Runner/PrivacyInfo.xcprivacy"'
  _case 'a data type marked as used for tracking FAILS' 1 \
    'sed -i "s|<key>NSPrivacyCollectedDataTypeTracking</key><false/>|<key>NSPrivacyCollectedDataTypeTracking</key><true/>|" "${root}/haven/ios/Runner/PrivacyInfo.xcprivacy"'
  _case 'a Podfile installing Sentry FAILS' 1 \
    'printf "target %sRunner%s do\n  pod %sSentry%s, %s8.0%s\nend\n" "'"'"'" "'"'"'" "'"'"'" "'"'"'" "'"'"'" "'"'"'" > "${root}/haven/ios/Podfile"'

  # -- false-positive direction: prose is not a dependency -------------------
  _case 'a pubspec comment naming every banned SDK still passes' 0 \
    'sed -i "s|  geolocator: ^14.0.0|  # Deliberately absent: sentry_flutter, firebase_analytics,\n  # firebase_crashlytics, google_mobile_ads, appsflyer_sdk. See the\n  # no-telemetry claim in app_en.arb.\n  geolocator: ^14.0.0|" "${root}/haven/pubspec.yaml"'
  _case 'a Gradle comment naming the banned plugins still passes' 0 \
    'sed -i "s|    id(\"kotlin-android\")|    // NOT applied, ever: com.google.gms.google-services,\n    // com.google.firebase.crashlytics, com.google.firebase:firebase-analytics.\n    id(\"kotlin-android\")|" "${root}/haven/android/app/build.gradle.kts"'
  _case 'a Cargo comment naming sentry still passes' 0 \
    'sed -i "s|^nostr = \"0.44\"|# No sentry, no opentelemetry: Haven reports no crashes.\nnostr = \"0.44\"|" "${root}/haven-core/Cargo.toml"'
  # The plist half matches KEYS, never free text — so a usage description that
  # names every banned SDK by name is not a hit. (This fixture used to re-run
  # the seed unchanged under its own label, which exercised no input of its own
  # and made the fixture count one higher than the number of distinct inputs.)
  _case 'an Info.plist STRING naming every banned SDK still passes' 0 \
    'sed -i "s|<key>CFBundleName</key><string>haven</string>|<key>CFBundleName</key><string>haven</string><key>NSLocationAlwaysAndWhenInUseUsageDescription</key><string>No Firebase Analytics, no Crashlytics, no AdMob, no Sentry, no AppsFlyer, no session replay.</string>|" "${root}/haven/ios/Runner/Info.plist"'
  _case 'a commented-out banned plist key does not count' 0 \
    'sed -i "s|<key>CFBundleName</key><string>haven</string>|<!-- <key>SKAdNetworkItems</key><array/> --><key>CFBundleName</key><string>haven</string>|" "${root}/haven/ios/Runner/Info.plist"'
  _case 'a commented-out manifest meta-data does not count' 0 \
    'sed -i "s|<activity android:name=\".MainActivity\"/>|<activity android:name=\".MainActivity\"/><!-- <meta-data android:name=\"com.google.android.gms.ads.APPLICATION_ID\" android:value=\"x\"/> -->|" "${root}/haven/android/app/src/main/AndroidManifest.xml"'
  _case 'a Podfile comment naming Sentry still passes' 0 \
    'printf "# No Sentry, no Firebase/Crashlytics pod here.\ntarget %sRunner%s do\nend\n" "'"'"'" "'"'"'" > "${root}/haven/ios/Podfile"'
  # A repository URL is not a comment: the shared code_view would eat the tail
  # of every `https://` line, so a coordinate could hide behind one.
  _case 'a https:// maven URL does not hide a coordinate behind it' 1 \
    'printf "\nrepositories {\n    maven { url = uri(\"https://maven.google.com\") }\n    maven { url = uri(\"https://io.sentry/maven\") }\n}\n" >> "${root}/haven/android/app/build.gradle.kts"'

  # -- anti-vacuity: a scan with nothing to read is a FAILURE ----------------
  _case 'a missing pubspec.yaml FAILS' 1 'rm -f "${root}/haven/pubspec.yaml"'
  _case 'a missing pubspec.lock FAILS' 1 'rm -f "${root}/haven/pubspec.lock"'
  _case 'a pubspec with no dependencies section FAILS' 1 \
    'printf "name: haven\nflutter:\n  uses-material-design: true\n" > "${root}/haven/pubspec.yaml"'
  # Each section floored on its OWN positions: on a combined count, renaming one
  # heading is covered by the other section's entries and passes.
  _case 'renaming dependencies: alone FAILS (dev_dependencies must not cover it)' 1 \
    'sed -i "s/^dependencies:/deps:/" "${root}/haven/pubspec.yaml"'
  _case 'renaming dev_dependencies: alone FAILS (dependencies must not cover it)' 1 \
    'sed -i "s/^dev_dependencies:/dev_deps:/" "${root}/haven/pubspec.yaml"'
  _case 'a lockfile with no packages section FAILS' 1 \
    'printf "sdks:\n  dart: \">=3.10.7 <4.0.0\"\n" > "${root}/haven/pubspec.lock"'
  _case 'a missing Cargo.toml FAILS' 1 'rm -f "${root}/haven-core/Cargo.toml"'
  _case 'a Cargo.toml with no dependency table FAILS' 1 \
    'printf "[package]\nname = \"haven-core\"\n" > "${root}/haven-core/Cargo.toml"'
  _case 'a missing Cargo.lock FAILS' 1 'rm -f "${root}/haven-core/Cargo.lock"'
  _case 'a Cargo.lock naming no crates FAILS' 1 \
    'printf "version = 4\n" > "${root}/haven-core/Cargo.lock"'
  _case 'a renamed android directory (no build files) FAILS' 1 \
    'rm -rf "${root}/haven/android"'
  # Files still present, still counted, nothing left in them to read: the case
  # the file-count floor could not see.
  _case 'EVERY gradle file truncated to zero bytes FAILS' 1 \
    ': > "${root}/haven/android/app/build.gradle.kts"
     : > "${root}/haven/android/settings.gradle.kts"'
  _case 'ONE gradle file truncated to zero bytes FAILS' 1 \
    ': > "${root}/haven/android/app/build.gradle.kts"'
  _case 'a gradle file emptied by commenting out every line FAILS' 1 \
    'sed -i "s|^|// |" "${root}/haven/android/app/build.gradle.kts"'
  _case 'a missing AndroidManifest FAILS' 1 \
    'rm -f "${root}/haven/android/app/src/main/AndroidManifest.xml"'
  _case 'an AndroidManifest declaring no components FAILS' 1 \
    'printf "<manifest/>\n" > "${root}/haven/android/app/src/main/AndroidManifest.xml"'
  _case 'a missing Info.plist FAILS' 1 'rm -f "${root}/haven/ios/Runner/Info.plist"'
  _case 'an Info.plist with no keys FAILS' 1 \
    'printf "<plist version=\"1.0\"><dict/></plist>\n" > "${root}/haven/ios/Runner/Info.plist"'
  _case 'a deleted PrivacyInfo.xcprivacy FAILS' 1 \
    'rm -f "${root}/haven/ios/Runner/PrivacyInfo.xcprivacy"'
  _case 'a dropped NSPrivacyTracking declaration FAILS' 1 \
    'sed -i "s|<key>NSPrivacyTracking</key><false/>||" "${root}/haven/ios/Runner/PrivacyInfo.xcprivacy"'
  _case 'an unparsable Info.plist FAILS' 1 \
    'printf "<plist><dict><key>CFBundleName</key>" > "${root}/haven/ios/Runner/Info.plist"'
  _case 'an unparsable PrivacyInfo.xcprivacy FAILS' 1 \
    'printf "<plist><dict><key>NSPrivacyTracking</key>" > "${root}/haven/ios/Runner/PrivacyInfo.xcprivacy"'
  _case 'an unparsable AndroidManifest FAILS' 1 \
    'printf "<manifest><application" > "${root}/haven/android/app/src/main/AndroidManifest.xml"'

  if (( checked != EXPECTED_FIXTURES )); then
    printf '\033[1;31m[check_m7_native_wake_guards] FAIL:\033[0m the 9b self-test ran %d fixture(s) and EXPECTED_FIXTURES pins %d. A count that is only PRINTED lets fixtures be deleted silently, which is how a sibling guard lost ten cases with a green banner. Adding or removing a fixture is a deliberate act: change it here in the same commit.\n' \
      "${checked}" "${EXPECTED_FIXTURES}" >&2
    fails=1
  fi
  if (( fails )); then
    printf '\033[1;31m[check_m7_native_wake_guards] FAIL:\033[0m self-test failed — this guard cannot be trusted until it is fixed\n' >&2
    exit 2
  fi
  printf '\033[1;34m[check_m7_native_wake_guards]\033[0m OK: check 9b self-test passed (%d fixtures).\n' "${checked}"
}

# ---------------------------------------------------------------------------
# Self-test for check 10 — hermetic fixtures, no repo state.
#
# Its own block because check 10 grew a second language: until 2026-09-03
# `LOG_FN` could not match a Kotlin `Log.d(...)` at all, so a Kotlin file in
# the list would have been scanned by a pattern set that could never fire on
# it. Every pattern below therefore gets a fixture that fires for its OWN
# reason, and both false-positive directions (the redacted class-name idiom,
# a commented-out leak) are pinned too — a guard that forbids the safe idiom
# gets the safe idiom deleted instead of the unsafe one.
# ---------------------------------------------------------------------------

# An EXACT pin, not a floor — see EXPECTED_FIXTURES above for why.
EXPECTED_LOG_FIXTURES=22

log_scan_self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  _log_case() { # _log_case <label> <want-rc> <filename>; file body on stdin
    local label="$1" want="$2" name="$3" got=0
    checked=$(( checked + 1 ))
    cat > "${tmp}/${name}"
    ( presence_only_log_scan "${tmp}/${name}" ) >/dev/null 2>&1 || got=$?
    if [[ "${got}" -eq "${want}" ]]; then
      printf '  \033[1;32mPASS\033[0m %s (rc=%d)\n' "${label}" "${got}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%d, got rc=%d)\n' \
        "${label}" "${want}" "${got}" >&2
      fails=1
    fi
  }

  printf '\033[1;34m[check_m7_native_wake_guards]\033[0m self-test: check 10, the presence-only logging scan\n'

  # (1) Positive control first: a scan hard-coded to fail passes every negative
  #     fixture below and looks perfect.
  _log_case 'a Kotlin file whose logs name only the method passes' 0 'A.kt' <<'KOTLIN'
object PublishWakeLock {
    fun onMethodCall(method: String) {
        Log.d(TAG, "acquire")
        Log.i(TAG, method)
    }
}
KOTLIN

  # -- Kotlin: the language the old LOG_FN could not see at all --------------
  _log_case 'Log.d interpolating a latitude FAILS' 1 'B.kt' <<'KOTLIN'
object Leaky {
    fun report(lat: Double) {
        Log.d(TAG, "lat=$lat")
    }
}
KOTLIN

  _log_case 'Log.e with a Throwable as the last argument FAILS' 1 'C.kt' <<'KOTLIN'
object Leaky {
    fun report(e: Throwable) {
        Log.e(TAG, "acquire failed", e)
    }
}
KOTLIN

  _log_case 'Log.w interpolating the whole Throwable FAILS' 1 'D.kt' <<'KOTLIN'
object Leaky {
    fun report(e: Throwable) {
        Log.w(TAG, "acquire failed: $e")
    }
}
KOTLIN

  _log_case 'Log.i interpolating a group id FAILS' 1 'E.kt' <<'KOTLIN'
object Leaky {
    fun report(group_id: String) {
        Log.i(TAG, "publishing to $group_id")
    }
}
KOTLIN

  _log_case 'Log.v interpolating an exporter secret FAILS' 1 'F.kt' <<'KOTLIN'
object Leaky {
    fun report(exporter: ByteArray) {
        Log.v(TAG, "key=$exporter")
    }
}
KOTLIN

  # Both false-positive directions. The redacted class-name idiom is the Kotlin
  # twin of Dart's `${e.runtimeType}` and is what a caught Throwable is SUPPOSED
  # to be logged as; forbidding it would leave "log nothing" as the only legal
  # option, and the next author would pass the whole throwable instead.
  _log_case 'the redacted class-name idiom passes' 0 'G.kt' <<'KOTLIN'
object Safe {
    fun report(t: Throwable) {
        Log.e(TAG, "init failed: ${t::class.java.simpleName}")
    }
}
KOTLIN

  _log_case 'a commented-out leaking Kotlin log passes' 0 'H.kt' <<'KOTLIN'
object Safe {
    fun report(lat: Double) {
        // Never do this: Log.d(TAG, "lat=$lat")
        Log.d(TAG, "reporting")
    }
}
KOTLIN

  # -- Swift: the half that already worked, re-run through the factored scan --
  _log_case 'a Swift NSLog interpolating a coordinate FAILS' 1 'I.swift' <<'SWIFT'
final class Handler {
    func report(_ location: CLLocation) {
        NSLog("[SLC] fix \(location.coordinate)")
    }
}
SWIFT

  _log_case 'a Swift log of the whole error FAILS' 1 'J.swift' <<'SWIFT'
final class Handler {
    func report(_ error: Error) {
        NSLog("[SLC] failed \(error)")
    }
}
SWIFT

  _log_case 'a Swift os_log %{public} of a pubkey FAILS' 1 'K.swift' <<'SWIFT'
final class Handler {
    func report(_ pubkey: String) {
        os_log("[SLC] %{public}@", pubkey)
    }
}
SWIFT

  _log_case "a Swift file with today's safe logs passes" 0 'L.swift' <<'SWIFT'
final class Handler {
    func report(_ error: Error) {
        NSLog("[SLC] failed \(type(of: error))")
    }
}
SWIFT

  # -- Dart: unchanged, and the boundary is pinned in both directions ---------
  _log_case 'a Dart debugPrint of the runtimeType passes' 0 'M.dart' <<'DART'
void report(Object e) {
  debugPrint('[Catchup] sweep failed: ${e.runtimeType}');
}
DART

  _log_case 'a Dart debugPrint interpolating a coordinate FAILS' 1 'N.dart' <<'DART'
void report(Position p) {
  debugPrint('[Catchup] fix ${p.latitude}');
}
DART

  # NOT this guard's job, deliberately: `caught_error_interpolation_test.dart`
  # parses the AST for a bare `$e` and permits the two release-safe sinks
  # (debugPrint, assert) that a line-based pattern cannot tell apart — one of
  # them is a documented, release-stripped diagnostic in the catch-up worker.
  # A pattern here would report that as a violation and get itself relaxed.
  _log_case 'a bare $e in Dart is left to the AST lint' 0 'O.dart' <<'DART'
void report(Object e) {
  assert(() {
    debugPrint('[Catchup] detail: $e');
    return true;
  }(), 'debug-only diagnostic');
}
DART

  _log_case 'a Dart log passing the error as its last argument FAILS' 1 'P.dart' <<'DART'
void report(Object e) {
  debugLog('[Catchup] sweep failed', e);
}
DART

  # -- anti-vacuity: nothing to scan is a failure, never a clean tree ---------
  # The two files the iOS native location owner added on 2026-09-04, planted
  # under their REAL names. Both are dense location surfaces: the Swift handler
  # holds every CLLocation the device produces, and the Dart source is the other
  # end of the same channel. The point of naming them here is the false-positive
  # direction as much as the leak: the sink map's "lat"/"lon" dictionary KEYS
  # are string literals, so a scan that fired on them would get the map deleted
  # instead of the leak.
  _log_case 'HavenLocationStreamHandler.swift: a planted coordinate log FAILS' 1 \
    'HavenLocationStreamHandler.swift' <<'SWIFT'
final class HavenLocationStreamHandler {
  func didUpdate(_ loc: CLLocation) {
    NSLog("[HavenStream] fix %@", "\(loc.coordinate)")
  }
}
SWIFT

  _log_case 'HavenLocationStreamHandler.swift: the fix map keys alone pass' 0 \
    'HavenLocationStreamHandler.swift' <<'SWIFT'
final class HavenLocationStreamHandler {
  private func fixMap(_ loc: CLLocation, profile: String) -> [String: Any] {
    return ["lat": loc.coordinate.latitude, "lon": loc.coordinate.longitude]
  }
}
SWIFT

  _log_case 'ios_location_source.dart: a planted coordinate log FAILS' 1 \
    'ios_location_source.dart' <<'DART'
void _onNativeEvent(IosFix fix) {
  debugPrint('[IosLocationSource] fix ${fix.latitude}');
}
DART

  _log_case 'an emptied file FAILS' 1 'Q.kt' < /dev/null

  _log_case 'a fully commented-out file FAILS' 1 'R.swift' <<'SWIFT'
// final class Handler {
//     func report() {}
// }
SWIFT

  local missing_rc=0
  checked=$(( checked + 1 ))
  ( presence_only_log_scan "${tmp}/does_not_exist.kt" ) >/dev/null 2>&1 || missing_rc=$?
  if [[ "${missing_rc}" -eq 1 ]]; then
    printf '  \033[1;32mPASS\033[0m a missing file FAILS (rc=1)\n'
  else
    printf '  \033[1;31mFAIL\033[0m a missing file FAILS (want rc=1, got rc=%d)\n' "${missing_rc}" >&2
    fails=1
  fi

  if (( checked != EXPECTED_LOG_FIXTURES )); then
    printf '\033[1;31m[check_m7_native_wake_guards] FAIL:\033[0m the check-10 self-test ran %d fixture(s) and EXPECTED_LOG_FIXTURES pins %d. Adding or removing a fixture is a deliberate act: change it here in the same commit.\n' \
      "${checked}" "${EXPECTED_LOG_FIXTURES}" >&2
    fails=1
  fi
  if (( fails )); then
    printf '\033[1;31m[check_m7_native_wake_guards] FAIL:\033[0m self-test failed — this guard cannot be trusted until it is fixed\n' >&2
    exit 2
  fi
  printf '\033[1;34m[check_m7_native_wake_guards]\033[0m OK: check 10 self-test passed (%d fixtures).\n' "${checked}"
}

# --- checks 13 and 14i, factored so --self-test can drive them -------------
# Each returns 1 on a violation (reported through `fail`, so the main run's
# FAILED latches too) and 0 otherwise.

# 13 (stream handler). The location stream handler holds every coordinate the
# device produces, so it has no network API and no native→Dart trigger but
# one: `notifyLocationLaunch()`'s payload-free `invokeMethod("locationLaunch",
# arguments: nil)`, which tells Dart a location launch began (OD-R1, D4
# owner-directed 2026-11-28) and carries nothing — Dart answers by re-reading
# status(). Exactly once, there, with nil arguments: a second invoke, one
# with a payload, or one anywhere else is a second wake→work trigger outside
# the payload-free runCatchup chokepoint (check 12).
check_stream_handler_no_publish() { # <HavenLocationStreamHandler.swift>
  local sh="$1" view surface admitted notify
  view="$(code_view "$sh")"
  surface="$(grep -nE 'URLSession|URLRequest|NWConnection|NWListener|NWBrowser|CFStream|URLSessionWebSocketTask|invokeMethod\(' <<<"$view" |
    grep -vE '^[0-9]+: *channel\?\.invokeMethod\("locationLaunch", arguments: nil\)$' || true)"
  admitted="$(grep -cE '^ *channel\?\.invokeMethod\("locationLaunch", arguments: nil\)$' <<<"$view" || true)"
  notify="$(fn_slice 'func notifyLocationLaunch()' "$sh")"
  if [[ -n "$surface" ]]; then
    fail "$(basename "$sh") gained a network API or a native→Dart invoke: ${surface} — the location stream handler holds every coordinate the device produces and must have NO publish site. It reaches Dart through the event sink, its channel replies and the one payload-free locationLaunch nudge only; a networking call would publish from native code that no Dart consent gate can see, and any other invokeMethod would be a second wake→work trigger outside the payload-free runCatchup chokepoint (check 12)"
    return 1
  fi
  if [[ "$admitted" != "1" ]] || ! grep -qF 'invokeMethod("locationLaunch", arguments: nil)' <<<"$notify"; then
    fail "check 13: $(basename "$sh") must invoke 'locationLaunch' exactly once, payload-free, inside notifyLocationLaunch() (found ${admitted}) — Dart's start-up may already have read status() when a location launch is recognised, and nothing else tells it; anywhere else the nudge fires on what is not a launch"
    return 1
  fi
  return 0
}

# 13 (scene delegate). The handlers live on AppDelegate: a scene delegate
# lives and dies with its scene and does not exist at all on a scene-less
# location or BGTask launch, so a handler it held or built would be missing
# exactly when a background launch needs it.
check_scene_delegate_holds_no_handler() { # <SceneDelegate.swift>
  local view hits
  view="$(code_view "$1")"
  if ! grep -qE 'class +SceneDelegate\b' <<<"$view"; then
    fail "check 13: $(basename "$1") declares no SceneDelegate class — this absence scan has no subject"
    return 1
  fi
  hits="$(grep -nE '\b(let|var) +[A-Za-z_]*Handler\b|Haven[A-Za-z]*Handler\(' <<<"$view" || true)"
  if [[ -n "$hits" ]]; then
    fail "check 13: $(basename "$1") holds or builds a handler: ${hits} — every handler is AppDelegate's stored property, because a scene delegate does not exist on a scene-less background launch and dies with its scene"
    return 1
  fi
  return 0
}

# 14i. AppDelegate MUST re-arm SLC + BGTask on every backgrounding (A3) —
#      closes the launch-arm-before-mirror-write lag for upgraders and
#      same-session toggle-enablers. Under scenes UIKit sends the background
#      transition to the scene delegate only, so the re-arm is
#      AppDelegate.sceneDidEnterBackground() and SceneDelegate's
#      sceneDidEnterBackground must reach it. Both at their own statement
#      depth. (bg-publish 9c pins the hop too; this guard proves its own
#      promise.)
check_background_rearm() { # <AppDelegate.swift> <SceneDelegate.swift>
  local rc=0 hook hop
  _depth1() { awk "${LITERAL_FREE}"'
    { d = depth; lfree = literal_free($0); depth += gsub(/[{]/, "&", lfree) - gsub(/[}]/, "&", lfree)
      if (d == 1) { t = $0; sub(/^[ \t]+/, "", t); sub(/[ \t]+$/, "", t); print t } }'; }
  hook="$(fn_slice 'func sceneDidEnterBackground()' "$1" | _depth1)"
  grep -qxF 'slcHandler.startMonitoring()' <<<"$hook" ||
    { fail "14i: AppDelegate.sceneDidEnterBackground() is missing or does not re-arm SLC (slcHandler.startMonitoring()) at its own statement depth — the iOS one-launch arming lag (A3) is not closed"; rc=1; }
  grep -qxF 'bgTaskHandler.scheduleNextCatchup()' <<<"$hook" ||
    { fail "14i: AppDelegate.sceneDidEnterBackground() is missing or does not re-arm the BGTask (bgTaskHandler.scheduleNextCatchup()) at its own statement depth — the iOS one-launch arming lag (A3) is not closed"; rc=1; }
  hop="$(fn_slice 'override func sceneDidEnterBackground(' "$2" | _depth1)"
  grep -qxF 'appDelegate.sceneDidEnterBackground()' <<<"$hop" ||
    { fail "14i: SceneDelegate.sceneDidEnterBackground no longer reaches the app delegate's re-arm (appDelegate.sceneDidEnterBackground() at its own statement depth) — UIKit sends the backgrounding to the scene only, so A3 would never run"; rc=1; }
  return "$rc"
}

EXPECTED_NATIVE_FIXTURES=18

native_self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  _native_case() { # <label> <want-rc> <check> <file>=<body>...
    local label="$1" want="$2" fn="$3" got=0 arg
    local -a paths=()
    shift 3
    checked=$(( checked + 1 ))
    for arg in "$@"; do
      printf '%s\n' "${arg#*=}" >"${tmp}/${arg%%=*}"
      paths+=("${tmp}/${arg%%=*}")
    done
    ( "${fn}" "${paths[@]}" ) >/dev/null 2>&1 || got=$?
    if [[ "${got}" -eq "${want}" ]]; then
      printf '  \033[1;32mPASS\033[0m %s (rc=%d)\n' "${label}" "${got}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%d, got rc=%d)\n' \
        "${label}" "${want}" "${got}" >&2
      fails=1
    fi
  }

  printf '\033[1;34m[check_m7_native_wake_guards]\033[0m self-test: checks 13 and 14i, the native scene shape\n'

  local stream='final class HavenLocationStreamHandler: NSObject, FlutterStreamHandler {
  private var channel: FlutterMethodChannel?

  func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: Self.channelName, binaryMessenger: messenger)
    self.channel = channel
    channel.setMethodCallHandler { call, result in result(nil) }
  }

  // Never invokeMethod("locationLaunch", arguments: lastBestFix): no payload.
  func notifyLocationLaunch() {
    channel?.invokeMethod("locationLaunch", arguments: nil)
  }
}'
  local check=check_stream_handler_no_publish f=HavenLocationStreamHandler.swift
  _native_case 'stream handler: today'"'"'s tree passes' 0 "$check" "$f=${stream}"
  _native_case 'stream handler: a fully commented-out file FAILS' 1 "$check" \
    "$f=$(sed 's|^|// |' <<<"${stream}")"
  _native_case 'stream handler: a network API FAILS' 1 "$check" \
    "$f=${stream/  func notifyLocationLaunch() \{/  func upload() { URLSession.shared.dataTask(with: URL(string: \"x\")!).resume() \}
  func notifyLocationLaunch() \{}"
  _native_case 'stream handler: the nudge carries a payload FAILS' 1 "$check" \
    "$f=${stream/    channel?.invokeMethod(\"locationLaunch\", arguments: nil)/    channel?.invokeMethod(\"locationLaunch\", arguments: lastBestFix)}"
  _native_case 'stream handler: a second invoke of another method FAILS' 1 "$check" \
    "$f=${stream/    channel?.invokeMethod(\"locationLaunch\", arguments: nil)/    channel?.invokeMethod(\"locationLaunch\", arguments: nil)
    channel?.invokeMethod(\"publishNow\", arguments: nil)}"
  _native_case 'stream handler: the nudge sent twice FAILS' 1 "$check" \
    "$f=${stream/    channel?.invokeMethod(\"locationLaunch\", arguments: nil)/    channel?.invokeMethod(\"locationLaunch\", arguments: nil)
    channel?.invokeMethod(\"locationLaunch\", arguments: nil)}"
  _native_case 'stream handler: the nudge gone FAILS' 1 "$check" \
    "$f=${stream/    channel?.invokeMethod(\"locationLaunch\", arguments: nil)/    _ = channel}"
  local moved="${stream/    channel?.invokeMethod(\"locationLaunch\", arguments: nil)/    _ = channel}"
  _native_case 'stream handler: the nudge moved out of notifyLocationLaunch FAILS' 1 "$check" \
    "$f=${moved/    channel.setMethodCallHandler \{ call, result in result(nil) \}/    channel.setMethodCallHandler \{ call, result in result(nil) \}
    channel?.invokeMethod(\"locationLaunch\", arguments: nil)}"

  local scene='class SceneDelegate: FlutterSceneDelegate {
  private var privacyBlurView: UIVisualEffectView?

  private var appDelegate: AppDelegate {
    UIApplication.shared.delegate as! AppDelegate
  }

  override func sceneDidEnterBackground(_ scene: UIScene) {
    super.sceneDidEnterBackground(scene)
    appDelegate.sceneDidEnterBackground()
  }
}'
  check=check_scene_delegate_holds_no_handler f=SceneDelegate.swift
  _native_case 'scene delegate: today'"'"'s tree passes' 0 "$check" "$f=${scene}"
  _native_case 'scene delegate: a file with no SceneDelegate class FAILS' 1 "$check" \
    "$f=${scene/class SceneDelegate:/class RunnerSceneDelegate:}"
  _native_case 'scene delegate: a held handler FAILS' 1 "$check" \
    "$f=${scene/  private var privacyBlurView/  private let slcHandler = AppDelegate.sharedSLC
  private var privacyBlurView}"
  _native_case 'scene delegate: a handler built in a callback FAILS' 1 "$check" \
    "$f=${scene/    appDelegate.sceneDidEnterBackground()/    appDelegate.sceneDidEnterBackground()
    HavenBGTaskHandler().scheduleNextCatchup()}"

  local app='@objc class AppDelegate: FlutterAppDelegate {
  func sceneDidEnterBackground() {
    slcHandler.startMonitoring()
    bgTaskHandler.scheduleNextCatchup()
  }
}'
  check=check_background_rearm
  _native_case 're-arm: today'"'"'s tree passes' 0 "$check" "AppDelegate.swift=${app}" "SceneDelegate.swift=${scene}"
  _native_case 're-arm: the scene callback gone FAILS' 1 "$check" "AppDelegate.swift=${app}" \
    "SceneDelegate.swift=${scene/  override func sceneDidEnterBackground(_ scene: UIScene) \{
    super.sceneDidEnterBackground(scene)
    appDelegate.sceneDidEnterBackground()
  \}
/}"
  _native_case 're-arm: the hop nested in a branch FAILS' 1 "$check" "AppDelegate.swift=${app}" \
    "SceneDelegate.swift=${scene/    appDelegate.sceneDidEnterBackground()/    if scene.activationState == .background \{ appDelegate.sceneDidEnterBackground() \}}"
  _native_case 're-arm: the hook without startMonitoring FAILS' 1 "$check" \
    "AppDelegate.swift=${app/    slcHandler.startMonitoring()
/}" "SceneDelegate.swift=${scene}"
  _native_case 're-arm: the hook without scheduleNextCatchup FAILS' 1 "$check" \
    "AppDelegate.swift=${app/    bgTaskHandler.scheduleNextCatchup()
/}" "SceneDelegate.swift=${scene}"
  _native_case 're-arm: only in a dead applicationDidEnterBackground FAILS' 1 "$check" \
    "AppDelegate.swift=${app/  func sceneDidEnterBackground() \{/  override func applicationDidEnterBackground(_ application: UIApplication) \{}" \
    "SceneDelegate.swift=${scene}"

  if (( checked != EXPECTED_NATIVE_FIXTURES )); then
    printf '\033[1;31m[check_m7_native_wake_guards] FAIL:\033[0m the 13/14i self-test ran %d fixture(s) and EXPECTED_NATIVE_FIXTURES pins %d. Adding or removing a fixture is a deliberate act: change it here in the same commit.\n' \
      "${checked}" "${EXPECTED_NATIVE_FIXTURES}" >&2
    fails=1
  fi
  if (( fails )); then
    printf '\033[1;31m[check_m7_native_wake_guards] FAIL:\033[0m self-test failed — this guard cannot be trusted until it is fixed\n' >&2
    exit 2
  fi
  printf '\033[1;34m[check_m7_native_wake_guards]\033[0m OK: checks 13/14i self-test passed (%d fixtures).\n' "${checked}"
}

# --- check 14t, factored so --self-test can drive it -----------------------
# 14t. A start of the sharing task the system-start gate lets run re-arms the
#      catch-up, which a run that read the user's Stop cancelled (owner
#      decision 2026-12-12): once, in onStart, at its own statement depth after
#      the gate's refusal branch (so a refused start arms nothing) and before
#      the bridge (so a failed bring-up still re-arms), behind a catch. The arm
#      only registers: the worker's one Workmanager().initialize is the UI
#      enable path's, since one from the FGS isolate would replace the stored
#      dispatcher (the e2e-background-catchup lane's own among them).
check_catchup_rearm() { # <background_location_task.dart> <background_catchup_worker.dart>
  local rc=0 onstart top gate arm bridge mentions guarded wview inits reg body flag android call
  onstart="$(fn_slice 'Future<void> onStart(DateTime timestamp, TaskStarter starter)' "$1")"
  top="$(awk "${LITERAL_FREE}"'
    { d = depth; lfree = literal_free($0); depth += gsub(/[{]/, "&", lfree) - gsub(/[}]/, "&", lfree)
      if (d == 1) { t = $0; sub(/^[ \t]+/, "", t); sub(/[ \t]+$/, "", t); print NR "\t" t } }' <<<"$onstart")"
  gate="$(grep -nF 'if (await gate.check(starter) != null) {' <<<"$onstart" | head -1 | cut -d: -f1)"
  arm="$(awk -F'\t' '$2 == "unawaited(_armCatchup());" { print $1; exit }' <<<"$top")"
  bridge="$(grep -nF 'await RustLib.init();' <<<"$onstart" | head -1 | cut -d: -f1)"
  mentions="$(grep -cF '_armCatchup()' <<<"$onstart" || true)"
  if [[ -z "$gate" || -z "$arm" || -z "$bridge" || "$mentions" != "1" ]] ||
    (( arm < gate || arm > bridge )); then
    fail "14t: onStart no longer re-arms the catch-up exactly once with 'unawaited(_armCatchup());' at its own statement depth, after the system-start gate's refusal branch and before 'await RustLib.init();' (gate L${gate:-absent}, arm L${arm:-absent}, bridge L${bridge:-absent}, mentions ${mentions}) — a refused start would arm it against the user's choice, or a start would leave a catch-up the user's Stop cancelled cancelled"
    rc=1
  fi
  guarded="$(fn_slice 'Future<void> _armCatchup()' "$1")"
  grep -qF 'await (overrideArmBackgroundCatchup ?? armBackgroundCatchup)();' <<<"$guarded" &&
    grep -qF 'on Object catch' <<<"$guarded" ||
    { fail "14t: _armCatchup no longer calls armBackgroundCatchup behind an 'on Object catch' — a throwing arm would fail the start"; rc=1; }
  wview="$(code_view "$2")"
  inits="$(grep -cF 'Workmanager().initialize' <<<"$wview" || true)"
  reg="$(fn_slice 'Future<void> registerBackgroundCatchup()' "$2")"
  if [[ "$inits" != "1" ]] || ! grep -qF 'Workmanager().initialize' <<<"$reg"; then
    fail "14t: $(basename "$2") calls Workmanager().initialize ${inits} time(s), or outside registerBackgroundCatchup — the task-start arm must never store a dispatcher"
    rc=1
  fi
  body="$(fn_slice 'Future<void> armBackgroundCatchup(' "$2")"
  flag="$(grep -nF 'if (!catchupEnabled) return;' <<<"$body" | head -1 | cut -d: -f1)"
  android="$(grep -nF 'if (!(isAndroid ?? Platform.isAndroid)) return;' <<<"$body" | head -1 | cut -d: -f1)"
  call="$(grep -nF 'await _registerCatchupTask();' <<<"$body" | head -1 | cut -d: -f1)"
  if [[ -z "$flag" || -z "$android" || -z "$call" ]] || (( flag > call || android > call )) ||
    ! grep -qF 'bool catchupEnabled = backgroundCatchupEnabled,' <<<"$body" ||
    grep -qE 'initialize|registerBackgroundCatchup\(' <<<"$body"; then
    fail "14t: armBackgroundCatchup no longer registers through _registerCatchupTask() only, behind the backgroundCatchupEnabled and Android gates, without initializing (flag L${flag:-absent}, android L${android:-absent}, register L${call:-absent})"
    rc=1
  fi
  return "$rc"
}

EXPECTED_REARM_FIXTURES=11

catchup_rearm_self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  _rearm_case() { # <label> <want-rc> <task body> <worker body>
    local got=0
    checked=$(( checked + 1 ))
    printf '%s\n' "$3" >"${tmp}/background_location_task.dart"
    printf '%s\n' "$4" >"${tmp}/background_catchup_worker.dart"
    ( check_catchup_rearm "${tmp}/background_location_task.dart" "${tmp}/background_catchup_worker.dart" ) >/dev/null 2>&1 || got=$?
    if [[ "${got}" -eq "$2" ]]; then
      printf '  \033[1;32mPASS\033[0m %s (rc=%d)\n' "$1" "${got}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%d, got rc=%d)\n' "$1" "$2" "${got}" >&2
      fails=1
    fi
  }

  printf '\033[1;34m[check_m7_native_wake_guards]\033[0m self-test: check 14t, the catch-up re-arm at a task start\n'

  local task='class BackgroundLocationTaskHandler extends TaskHandler {
  @override
  Future<void> onStart(DateTime timestamp, TaskStarter starter) async {
    if (await gate.check(starter) != null) {
      if (!_shutdownSignal.isCompleted) _shutdownSignal.complete();
      return;
    }

    unawaited(_armCatchup());

    await _setIdle(false);
    try {
      await RustLib.init();
    } on Object catch (e) {
      debugPrint("[BackgroundTask] onStart FAILED: ${e.runtimeType}");
    }
  }

  Future<void> _armCatchup() async {
    try {
      await (overrideArmBackgroundCatchup ?? armBackgroundCatchup)();
    } on Object catch (e) {
      debugPrint("[BackgroundTask] catch-up arm failed: ${e.runtimeType}");
    }
  }
}'
  local worker='Future<void> registerBackgroundCatchup() async {
  if (!backgroundCatchupEnabled) return;
  if (!Platform.isAndroid) return;
  await Workmanager().initialize(callbackDispatcher);
  await _registerCatchupTask();
}

Future<void> armBackgroundCatchup({
  bool catchupEnabled = backgroundCatchupEnabled,
  bool? isAndroid,
}) async {
  if (!catchupEnabled) return;
  if (!(isAndroid ?? Platform.isAndroid)) return;
  await _registerCatchupTask();
}'
  local arm_line='    unawaited(_armCatchup());
'
  local no_arm="${task/${arm_line}/}"
  _rearm_case "today's tree passes" 0 "$task" "$worker"
  _rearm_case 'the arm commented out FAILS' 1 "${task/    unawaited(_armCatchup());/    \/\/ unawaited(_armCatchup());}" "$worker"
  _rearm_case 'the arm before the gate FAILS' 1 \
    "${no_arm/    if (await gate.check(starter) != null) \{/    unawaited(_armCatchup());
    if (await gate.check(starter) != null) \{}" "$worker"
  _rearm_case 'the arm inside the refusal branch FAILS' 1 \
    "${no_arm/      return;/      unawaited(_armCatchup());
      return;}" "$worker"
  _rearm_case 'the arm after the bridge FAILS' 1 \
    "${no_arm/    \}
  \}

  Future<void> _armCatchup() async \{/    \}
    unawaited(_armCatchup());
  \}

  Future<void> _armCatchup() async \{}" "$worker"
  _rearm_case 'the arm made twice FAILS' 1 \
    "${task/    await _setIdle(false);/    unawaited(_armCatchup());
    await _setIdle(false);}" "$worker"
  _rearm_case 'the arm without its catch FAILS' 1 \
    "${task%%  Future<void> _armCatchup()*}  Future<void> _armCatchup() async {
    await (overrideArmBackgroundCatchup ?? armBackgroundCatchup)();
  }
}" "$worker"
  _rearm_case 'the arm initializes WorkManager FAILS' 1 "$task" \
    "${worker/  if (!(isAndroid ?? Platform.isAndroid)) return;/  if (!(isAndroid ?? Platform.isAndroid)) return;
  await Workmanager().initialize(callbackDispatcher);}"
  _rearm_case 'the arm calls the enable path FAILS' 1 "$task" \
    "${worker/  if (!(isAndroid ?? Platform.isAndroid)) return;/  if (!(isAndroid ?? Platform.isAndroid)) return;
  await registerBackgroundCatchup();}"
  _rearm_case 'the arm without the flag gate FAILS' 1 "$task" \
    "${worker/  if (!catchupEnabled) return;
/}"
  _rearm_case 'the arm without the Android gate FAILS' 1 "$task" \
    "${worker/  if (!(isAndroid ?? Platform.isAndroid)) return;
/}"

  if (( checked != EXPECTED_REARM_FIXTURES )); then
    printf '\033[1;31m[check_m7_native_wake_guards] FAIL:\033[0m the 14t self-test ran %d fixture(s) and EXPECTED_REARM_FIXTURES pins %d. Adding or removing a fixture is a deliberate act: change it here in the same commit.\n' \
      "${checked}" "${EXPECTED_REARM_FIXTURES}" >&2
    fails=1
  fi
  if (( fails )); then
    printf '\033[1;31m[check_m7_native_wake_guards] FAIL:\033[0m self-test failed — this guard cannot be trusted until it is fixed\n' >&2
    exit 2
  fi
  printf '\033[1;34m[check_m7_native_wake_guards]\033[0m OK: check 14t self-test passed (%d fixtures).\n' "${checked}"
}

# --- checks 14p-14s, factored so --self-test can drive them ----------------
# Each takes the Kotlin source directory (the files under their own names),
# 14r also the app manifest and the Dart worker; each returns 1 on a failure.
# The JVM tests (BootResumeTest, UserStopTest) hold the rules; these pin the
# wiring they cannot reach.
_kt_count() { # <fixed string> <dir> [-E]: code occurrences across every .kt file in <dir> (-E: <ERE>)
  local f v n=0 c mode="${3:--F}"
  for f in "$2"/*.kt; do
    [[ -f "$f" ]] || continue
    v="$(code_view "$f")"
    c="$(grep -o "$mode" -- "$1" <<<"$v" | wc -l)"
    n=$(( n + c ))
  done
  echo "$n"
}
_line_of() { grep -nF -- "$1" <<<"$2" | head -1 | cut -d: -f1; }

# 14p. The watchdog restarts sharing by the boot path's own rule, is armed at
#      every start of the sharing task after the start records itself with
#      UPDATE (KEEP leaves a job a kill lost mid-schedule unregistered for
#      good, REPLACE pushes the next run back), and waits on no constraint.
#      Every run enforces the stop verdict before it reads anything else
#      (owner-directed 2026-12-11/12): decideResume answers
#      NOTHING for a Stop first and never START for "cannot tell"; the watchdog
#      DISARMs on a latched verdict and never posts the "cannot tell" notice;
#      BootResume hands both the verdict it read, never a constant.
check_resume_watchdog_rule() { # <kotlin dir>
  local d="$1" rc=0 watch task decide action resume enforce first starts \
    stop_l observe_l decide_l record_l arm_l policy
  watch="$(fn_slice 'override suspend fun doWork()' "$d/ResumeWatchdog.kt")"
  grep -qF 'if (!BootResume.watch(applicationContext)) {' <<<"$watch" &&
    grep -qF 'cancelUniqueWork(UNIQUE_NAME)' <<<"$watch" ||
    { fail "14p: ResumeWatchdog.doWork no longer applies BootResume.watch and cancels itself when it says so"; rc=1; }
  code_has 'ExistingPeriodicWorkPolicy.UPDATE' "$d/ResumeWatchdog.kt" ||
    { fail "14p: ResumeWatchdog is not enqueued with UPDATE — a task start would not register again a job WorkManager lost to a kill mid-schedule"; rc=1; }
  policy="$(code_view "$d/ResumeWatchdog.kt" | grep -oE 'ExistingPeriodicWorkPolicy\.[A-Za-z_]+' |
    grep -vxF 'ExistingPeriodicWorkPolicy.UPDATE' | head -1)" || true
  [[ -z "$policy" ]] ||
    { fail "14p: ResumeWatchdog names ${policy} — KEEP leaves a job WorkManager lost to a kill mid-schedule unregistered through every task start, REPLACE and CANCEL_AND_REENQUEUE push its next run back"; rc=1; }
  code_has 'setConstraints' "$d/ResumeWatchdog.kt" &&
    { fail "14p: ResumeWatchdog sets a constraint — a restart owed now would wait on it"; rc=1; }
  task="$(fn_slice 'override fun onTaskStart(' "$d/BackgroundLocation.kt")"
  record_l="$(_line_of 'ResumeState.recordTaskStart(' "$task")"
  arm_l="$(_line_of 'ResumeWatchdog.arm(ctx)' "$task")"
  if [[ -z "$record_l" || -z "$arm_l" ]] || (( record_l > arm_l )) ||
    ! grep -qF 'val now = System.currentTimeMillis()' <<<"$task"; then
    fail "14p: onTaskStart no longer records the start (ResumeState.recordTaskStart at 'val now = System.currentTimeMillis()') before it arms ResumeWatchdog"
    rc=1
  fi
  local arg
  for arg in 'Process.myPid(),' 'now,' 'BootResume.bootCount(ctx),' 'UserStop.exitKeys(ctx),' 'BootResume.currentCauses(ctx),'; do
    grep -qxF "$arg" <<<"$(sed -E 's/^[[:space:]]+//; s/[[:space:]]+$//' <<<"$task")" ||
      { fail "14p: onTaskStart's recordTaskStart no longer passes '$arg' — the start would be recorded without what the verdict and the notice latch read"; rc=1; }
  done
  decide="$(fn_slice 'fun decideResume(' "$d/ResumeRule.kt")"
  first="$(grep -F -- '->' <<<"$decide" | head -1)"
  grep -qE '^[[:space:]]*userStopped[[:space:]]*->[[:space:]]*ResumeDecision\.NOTHING[[:space:]]*$' <<<"$first" ||
    { fail "14p: decideResume's first arm no longer answers NOTHING for userStopped — a resume could override the user's Stop: ${first:-absent}"; rc=1; }
  starts="$(grep -F 'ResumeDecision.START' <<<"$decide")"
  if [[ "$(grep -c . <<<"$starts")" != "1" ]] ||
    ! grep -qE '^[[:space:]]*else[[:space:]]*->[[:space:]]*ResumeDecision\.START[[:space:]]*$' <<<"$starts" ||
    ! grep -qE '^[[:space:]]*stopUnknown[[:space:]]*->[[:space:]]*ResumeDecision\.NOTIFY[[:space:]]*$' <<<"$decide"; then
    fail "14p: decideResume no longer answers NOTIFY for stopUnknown and START only in its last arm — Haven could start sharing where it cannot tell whether the user stopped it"
    rc=1
  fi
  action="$(fn_slice 'fun resumeAction(' "$d/ResumeRule.kt")"
  grep -qE '^[[:space:]]*watchdog && \(.*\bstopLatched\b.*\)[[:space:]]*->[[:space:]]*ResumeAction\.DISARM' <<<"$action" ||
    { fail "14p: resumeAction no longer DISARMs the watchdog on a latched stop verdict — it would keep running against the user's Stop"; rc=1; }
  grep -qE '^[[:space:]]*decision == ResumeDecision\.NOTIFY && !\(watchdog && stopUnknown\)[[:space:]]*->[[:space:]]*ResumeAction\.NOTIFY[[:space:]]*$' <<<"$action" ||
    { fail "14p: resumeAction lets the watchdog post the 'cannot tell' notice — it may run while a boot start is still coming up"; rc=1; }
  resume="$(fn_slice 'private fun resume(context: Context, watchdog: Boolean)' "$d/BootResume.kt")"
  stop_l="$(grep -vE '^[[:space:]]*$' <<<"$resume" | sed -n 2p)"
  grep -qE '^[[:space:]]*val stop = UserStop\.enforce\(context\)[[:space:]]*$' <<<"$stop_l" ||
    { fail "14p: BootResume.resume no longer enforces the stop verdict first: ${stop_l:-absent}"; rc=1; }
  observe_l="$(_line_of 'ResumeState.observe(ResumeState.open(context), held)' "$resume")"
  decide_l="$(_line_of 'decideResume(' "$resume")"
  if [[ -z "$observe_l" || -z "$decide_l" ]] || (( observe_l > decide_l )) ||
    ! grep -qF 'val stopUnknown = stop.verdict == StopVerdict.UNKNOWN' <<<"$resume" ||
    ! grep -qF 'userStopped = stop.verdict == StopVerdict.STOPPED,' <<<"$resume" ||
    ! grep -qF 'stopUnknown = stopUnknown,' <<<"$resume" ||
    ! grep -qF 'resumeAction(decision, watchdog, sharingOn, serviceStopped, stop.latched, stopUnknown)' <<<"$resume" ||
    ! grep -qF 'ResumeAction.NOTIFY -> postNotice(context, owedCauses(stopUnknown, held))' <<<"$resume"; then
    fail "14p: BootResume.resume no longer observes the grant causes before it decides and hands the verdict it read to decideResume, resumeAction and the notice it owes"
    rc=1
  fi
  enforce="$(fn_slice 'fun enforce(context: Context): StopRead' "$d/BootResume.kt")"
  grep -qF 'ResumeState.enforce(' <<<"$enforce" &&
    grep -qF 'WorkManager.getInstance(context).cancelUniqueWork(it)' <<<"$enforce" ||
    { fail "14p: UserStop.enforce no longer persists the verdict and cancels the work ResumeState.enforce names"; rc=1; }
  return "$rc"
}

# 14q. The shutdown proof (owner-directed 2026-12-12): a not-exported receiver
#      of ACTION_SHUTDOWN at SYSTEM_HIGH_PRIORITY - 1, registered at every task
#      start after the start records itself and unregistered at its end, that
#      writes alive_at_shutdown only for the start its own process recorded,
#      and nothing else writes it; every bring-up of the service uses the
#      proofs up before the task could record itself, so a Stop in between is
#      never taken for the old task's proof.
check_shutdown_proof() { # <kotlin dir>
  local d="$1" rc=0 reg recv task destroy engine start record_l proof_l arm_l fgs_l clear_l cancel_l
  reg="$(fn_slice 'fun register(context: Context, startedAtMs: Long)' "$d/ShutdownProof.kt")"
  if ! grep -qF 'ContextCompat.registerReceiver(context, proof, filter, ContextCompat.RECEIVER_NOT_EXPORTED)' <<<"$reg" ||
    ! grep -qF 'IntentFilter(Intent.ACTION_SHUTDOWN)' <<<"$reg" ||
    ! grep -qF 'priority = IntentFilter.SYSTEM_HIGH_PRIORITY - 1' <<<"$reg" ||
    [[ "$(grep -vE '^[[:space:]]*$' <<<"$reg" | sed -n 2p | tr -d '[:space:]')" != 'unregister(context)' ]]; then
    fail "14q: ShutdownProof.register no longer replaces its receiver with a not-exported ACTION_SHUTDOWN one at SYSTEM_HIGH_PRIORITY - 1"
    rc=1
  fi
  recv="$(fn_slice 'override fun onReceive(context: Context, intent: Intent)' "$d/ShutdownProof.kt")"
  grep -qF 'if (intent.action != Intent.ACTION_SHUTDOWN) return' <<<"$recv" &&
    grep -qF 'val own = proofIsOwn(' <<<"$recv" &&
    grep -qF 'startedAtMs,' <<<"$recv" &&
    grep -qF 'if (own) ResumeState.setAliveAtShutdown(state)' <<<"$recv" ||
    { fail "14q: ShutdownProof's receiver no longer writes the proof only at ACTION_SHUTDOWN and only for the start its process recorded (proofIsOwn)"; rc=1; }
  [[ "$(_kt_count 'setAliveAtShutdown(' "$d")" == "2" ]] ||
    { fail "14q: setAliveAtShutdown has a caller besides ShutdownProof's receiver — the proof would say a task outlived its boot when nothing saw it"; rc=1; }
  task="$(fn_slice 'override fun onTaskStart(' "$d/BackgroundLocation.kt")"
  record_l="$(_line_of 'ResumeState.recordTaskStart(' "$task")"
  proof_l="$(_line_of 'ShutdownProof.register(ctx, now)' "$task")"
  arm_l="$(_line_of 'ResumeWatchdog.arm(ctx)' "$task")"
  if [[ -z "$record_l" || -z "$proof_l" || -z "$arm_l" ]] || (( record_l > proof_l || proof_l > arm_l )); then
    fail "14q: onTaskStart no longer registers ShutdownProof for the start it recorded (after recordTaskStart, before ResumeWatchdog.arm)"
    rc=1
  fi
  destroy="$(fn_slice 'override fun onTaskDestroy()' "$d/BackgroundLocation.kt")"
  grep -qF 'ShutdownProof.unregister(it)' <<<"$destroy" ||
    { fail "14q: onTaskDestroy no longer unregisters ShutdownProof — a stopped task's receiver would outlive it"; rc=1; }
  engine="$(fn_slice 'override fun onEngineCreate(' "$d/BackgroundLocation.kt")"
  grep -vE '^[[:space:]]*$' <<<"$engine" | sed -n 2p |
    grep -qxE '[[:space:]]*context\?\.let \{ ResumeState\.clearProofs\(ResumeState\.open\(it\)\) \}[[:space:]]*' ||
    { fail "14q: onEngineCreate no longer uses the shutdown proofs up first — a Stop of a service that has not recorded its task would read as the old task's survival"; rc=1; }
  start="$(fn_slice 'private fun start(context: Context)' "$d/BootResume.kt")"
  fgs_l="$(_line_of 'ContextCompat.startForegroundService(' "$start")"
  clear_l="$(_line_of 'ResumeState.clearProofs(ResumeState.open(context))' "$start")"
  cancel_l="$(_line_of 'ResumeNotice.cancel(context)' "$start")"
  if [[ -z "$fgs_l" || -z "$clear_l" || -z "$cancel_l" ]] || (( fgs_l > clear_l || clear_l > cancel_l )); then
    fail "14q: BootResume.start no longer uses the proofs up once the start is made (after startForegroundService, before the notice's cancel)"
    rc=1
  fi
  return "$rc"
}

# 14r. The background catch-up is declined after the user's Stop and wherever
#      Haven cannot tell (owner-directed 2026-12-12), before any engine starts:
#      WorkManager's default initializer is removed, HavenApplication's
#      Configuration.Provider installs CatchupStopGate, nothing initializes
#      WorkManager otherwise, the gate names the plugin's worker class and the
#      Dart unique name, refuses by the documented throw (after queueing the
#      enforcement, with no message to log), and the verdict reads the real SDK,
#      every exit record, and the settings copy's Android 11-13 range. An
#      update's force stop is told from a Stop only by an == match of its whole
#      text and its reason, from Android 14, over every record UserStop reads,
#      and the description is read there alone and never kept (Rule 15).
check_catchup_gate() { # <kotlin dir> <AndroidManifest.xml> <background_catchup_worker.dart>
  local d="$1" rc=0 removed want got create decline enforce_l throw_l read stopread status rule kill verdict exits decl
  removed="$(xmllint --nonet --xpath "count(/manifest/application/provider[@*[local-name()='name']='androidx.startup.InitializationProvider'][@*[local-name()='node']='merge']/meta-data[@*[local-name()='name']='androidx.work.WorkManagerInitializer'][@*[local-name()='node']='remove'])" "$2" 2>/dev/null || echo 0)"
  [[ "$removed" == "1" ]] ||
    { fail "14r: androidx.work.WorkManagerInitializer is not tools:node=\"remove\" under the merged InitializationProvider — WorkManager would start with the default factory and run the catch-up after the user's Stop"; rc=1; }
  code_has 'class HavenApplication : Application(), Configuration.Provider {' "$d/HavenApplication.kt" &&
    code_has 'Configuration.Builder().setWorkerFactory(CatchupStopGate()).build()' "$d/HavenApplication.kt" ||
    { fail "14r: HavenApplication no longer provides WorkManager's configuration with CatchupStopGate as its worker factory"; rc=1; }
  [[ "$(_kt_count 'WorkManager.initialize(' "$d")" == "0" ]] ||
    { fail "14r: WorkManager.initialize is called — a configuration without CatchupStopGate could win"; rc=1; }
  want="$(code_view "$3" | grep -oE "const String kBackgroundCatchupTaskName *= *'[^']+'" | head -1 | sed -E "s/.*= *'//; s/'$//")"
  got="$(code_view "$d/CatchupStopGate.kt" | grep -oE 'const val UNIQUE_NAME *= *"[^"]+"' | head -1 | sed -E 's/.*= *"//; s/"$//')"
  [[ -n "$want" && "$got" == "$want" ]] ||
    { fail "14r: CatchupStopGate.UNIQUE_NAME is '${got:-absent}', must be Dart's kBackgroundCatchupTaskName '${want:-absent}' — a latched Stop would cancel nothing"; rc=1; }
  code_has 'import dev.fluttercommunity.workmanager.BackgroundWorker' "$d/CatchupStopGate.kt" &&
    code_has 'val WORKER_CLASS: String = BackgroundWorker::class.java.name' "$d/CatchupStopGate.kt" ||
    { fail "14r: CatchupStopGate.WORKER_CLASS is no longer the plugin's BackgroundWorker class literal — a rename would let the catch-up through"; rc=1; }
  create="$(fn_slice 'override fun createWorker(' "$d/CatchupStopGate.kt")"
  grep -qF 'declineAfterStop(workerClassName, { UserStop.read(appContext) }) {' <<<"$create" &&
    grep -qF 'Handler(Looper.getMainLooper()).post { UserStop.enforce(appContext) }' <<<"$create" &&
    grep -qxE '[[:space:]]*return null[[:space:]]*' <<<"$create" ||
    { fail "14r: CatchupStopGate.createWorker no longer applies declineAfterStop with UserStop.read, enforcing on the main looper, before deferring to the default factory"; rc=1; }
  decline="$(fn_slice 'fun declineAfterStop(' "$d/CatchupStopGate.kt")"
  enforce_l="$(grep -nxE '[[:space:]]*enforce\(\)[[:space:]]*' <<<"$decline" | head -1 | cut -d: -f1)"
  throw_l="$(_line_of 'throw CatchupDeclined()' "$decline")"
  if [[ -z "$enforce_l" || -z "$throw_l" ]] || (( enforce_l > throw_l )) ||
    ! grep -qF 'if (workerClassName != CatchupStopGate.WORKER_CLASS || read().verdict == StopVerdict.NONE) return' <<<"$decline"; then
    fail "14r: declineAfterStop no longer reads only for the plugin's worker and throws only after queueing the enforcement"
    rc=1
  fi
  code_has 'class CatchupDeclined : IllegalStateException()' "$d/CatchupStopGate.kt" ||
    { fail "14r: CatchupDeclined carries a message — WorkManager logs the throwable it is refused with"; rc=1; }
  read="$(fn_slice 'fun read(context: Context): StopRead' "$d/BootResume.kt")"
  stopread="$(fn_slice 'fun stopRead(' "$d/ResumeRule.kt")"
  grep -qxE '[[:space:]]*sdk = Build\.VERSION\.SDK_INT,[[:space:]]*' <<<"$read" &&
    grep -qF 'ResumeState.stopRead(' <<<"$read" &&
    grep -qxE '[[:space:]]*sdk = sdk,[[:space:]]*' <<<"$stopread" &&
    grep -qF 'stopVerdict(' <<<"$stopread" ||
    { fail "14r: UserStop.read no longer hands the device's real Build.VERSION.SDK_INT to stopVerdict — the Android 11-13 update rule would apply to the wrong devices"; rc=1; }
  code_has 'getHistoricalProcessExitReasons(context.packageName, 0, 0)' "$d/BootResume.kt" ||
    { fail "14r: UserStop no longer reads every exit record of the package (pid 0, max 0) — a Stop followed by a later exit would be missed"; rc=1; }
  rule="$(code_view "$d/ResumeRule.kt")"
  # An expression body: no brace ends it, the blank line after it does.
  kill="$(sed -n '/^fun isUpdateKill(/,/^[[:space:]]*$/p' <<<"$rule" | grep -v '^[[:space:]]*$' || true)"
  grep -qxF 'fun isUpdateKill(reason: Int, description: String?, packageName: String): Boolean =' <<<"$kill" &&
    grep -qxE '[[:space:]]*reason == ApplicationExitInfo\.REASON_USER_REQUESTED &&[[:space:]]*' <<<"$kill" &&
    grep -qxE '[[:space:]]*description == "\[FORCE STOP\] stop \$packageName due to pkg removed"[[:space:]]*' <<<"$kill" &&
    [[ "$(wc -l <<<"$kill")" == "3" ]] ||
    { fail "14r: isUpdateKill is no longer REASON_USER_REQUESTED and an == match of the replace broadcast's whole force-stop text, and nothing else — a looser match could take a user's Stop for an update"; rc=1; }
  verdict="$(fn_slice 'fun stopVerdict(' "$d/ResumeRule.kt")"
  grep -qxE '[[:space:]]*const val UPDATE_KILL_SDK = Build\.VERSION_CODES\.UPSIDE_DOWN_CAKE[[:space:]]*' <<<"$rule" &&
    grep -qF 'val updates = fresh.filter { sdk >= UPDATE_KILL_SDK && it.updateKill }' <<<"$verdict" &&
    [[ "$(_kt_count '\.updateKill\b' "$d" -E)" == "1" ]] ||
    { fail "14r: stopVerdict no longer excuses an update's force stop from Android 14 only (UPDATE_KILL_SDK = UPSIDE_DOWN_CAKE) — below it an update would resume where the settings copy says sharing stays stopped"; rc=1; }
  exits="$(fn_slice 'private fun exits(context: Context): List<ExitRecord>?' "$d/BootResume.kt")"
  grep -qxE '[[:space:]]*val updateKill = isUpdateKill\(it\.reason, it\.description, context\.packageName\)[[:space:]]*' <<<"$exits" &&
    grep -qxE '[[:space:]]*ExitRecord\(it\.pid, it\.timestamp, it\.reason, updateKill\)[[:space:]]*' <<<"$exits" ||
    { fail "14r: UserStop.exits no longer classifies every record by isUpdateKill over its own reason and description and Haven's package — an update's force stop would read as the user's Stop"; rc=1; }
  decl="$(grep -E '^data class ExitRecord\(' <<<"$rule" || true)"
  [[ -n "$decl" ]] && ! grep -qE ':[[:space:]]*String' <<<"$decl" &&
    [[ "$(_kt_count '.description' "$d")" == "1" ]] && grep -qF 'it.description' <<<"$exits" ||
    { fail "14r: an exit record's description is kept, or read outside UserStop.exits' isUpdateKill — it names the package and a caller (Security Rule 15)"; rc=1; }
  status="$(code_view "$d/BackgroundLocation.kt")"
  grep -A1 -F '"resumesAfterUpdate" to' <<<"$status" |
    grep -qF '(Build.VERSION.SDK_INT !in Build.VERSION_CODES.R..Build.VERSION_CODES.TIRAMISU)' ||
    { fail "14r: status's resumesAfterUpdate is no longer false exactly on Android 11-13 — the settings copy would promise that an update resumes sharing where stopVerdict starts nothing"; rc=1; }
  return "$rc"
}

# 14s. The resume notice has one way out: ResumeNotice.post's only caller is
#      BootResume.postNotice, inside ResumeState.claimNotice, which records the
#      causes it covered so each is notified once (owner-directed 2026-12-12);
#      a refused start owes START_REFUSED, the Dart gate's refusal the causes
#      it can name, and the UI forgets a cause the user fixed.
check_notice_claim() { # <kotlin dir>
  local d="$1" rc=0 post start refused catch_l owed_l
  post="$(fn_slice 'private fun postNotice(context: Context, owed: Int)' "$d/BootResume.kt")"
  if [[ "$(_kt_count 'ResumeNotice.post(' "$d")" != "1" || "$(_kt_count 'claimNotice(' "$d")" != "2" ]] ||
    ! grep -qF 'ResumeState.claimNotice(ResumeState.open(context), owed) { ResumeNotice.post(context) }' <<<"$post"; then
    fail "14s: ResumeNotice.post is reached other than through BootResume.postNotice's ResumeState.claimNotice — a notice could be posted twice for one cause, or without being recorded"
    rc=1
  fi
  start="$(fn_slice 'private fun start(context: Context)' "$d/BootResume.kt")"
  catch_l="$(_line_of '} catch (_: Exception) {' "$start")"
  owed_l="$(_line_of 'postNotice(context, ResumeCause.START_REFUSED)' "$start")"
  [[ -n "$catch_l" && -n "$owed_l" ]] && (( catch_l < owed_l )) ||
    { fail "14s: BootResume.start's refused start no longer owes the START_REFUSED notice"; rc=1; }
  refused="$(fn_slice 'fun postRefusedStartNotice(context: Context)' "$d/BootResume.kt")"
  grep -qF 'postNotice(context, refusedStartCauses(currentCauses(context)))' <<<"$refused" &&
    code_has 'BootResume.postRefusedStartNotice(ctx)' "$d/BackgroundLocation.kt" ||
    { fail "14s: the Dart gate's postResumeNotice no longer reaches BootResume.postRefusedStartNotice with the causes native can name"; rc=1; }
  fn_slice 'override fun onResume()' "$d/MainActivity.kt" |
    grep -qF 'ResumeState.observe(ResumeState.open(this), BootResume.currentCauses(this))' ||
    { fail "14s: MainActivity.onResume no longer forgets a notified cause the user fixed — its return would never notify again"; rc=1; }
  return "$rc"
}

EXPECTED_STOP_FIXTURES=60

resume_stop_self_test() {
  local tmp fails=0 checked=0
  tmp="$(mktemp -d)"
  # shellcheck disable=SC2064
  trap "rm -rf '${tmp}'" RETURN

  local rule='fun decideResume(
    userStopped: Boolean,
    stopUnknown: Boolean,
): ResumeDecision = when {
    userStopped -> ResumeDecision.NOTHING
    uiVisible || serviceRunning || serviceStopped || !sharingOn -> ResumeDecision.NOTHING
    stopUnknown -> ResumeDecision.NOTIFY
    resumeCauses(disclosureCurrent, locationGranted, backgroundRequired, backgroundGranted) != 0 ->
        ResumeDecision.NOTIFY
    else -> ResumeDecision.START
}

fun resumeAction(
    decision: ResumeDecision,
): ResumeAction = when {
    watchdog && (!sharingOn || serviceStopped || stopLatched) -> ResumeAction.DISARM
    decision == ResumeDecision.START -> ResumeAction.START
    decision == ResumeDecision.NOTIFY && !(watchdog && stopUnknown) -> ResumeAction.NOTIFY
    else -> ResumeAction.NOTHING
}

const val UPDATE_KILL_SDK = Build.VERSION_CODES.UPSIDE_DOWN_CAKE

fun isUpdateKill(reason: Int, description: String?, packageName: String): Boolean =
    reason == ApplicationExitInfo.REASON_USER_REQUESTED &&
        description == "[FORCE STOP] stop $packageName due to pkg removed"

data class ExitRecord(val pid: Int, val timestampMs: Long, val reason: Int, val updateKill: Boolean = false)

fun stopVerdict(
    sdk: Int,
): StopRead {
    val updates = fresh.filter { sdk >= UPDATE_KILL_SDK && it.updateKill }
    return answer(StopVerdict.NONE, latched = false)
}

object ResumeState {
    fun stopRead(
        prefs: SharedPreferences,
        sdk: Int,
    ): StopRead = stopVerdict(
        userStopped = userStopped(prefs),
        sdk = sdk,
    )

    fun setAliveAtShutdown(prefs: SharedPreferences) {
        prefs.edit().putBoolean(ALIVE_AT_SHUTDOWN, true).commit()
    }

    fun claimNotice(prefs: SharedPreferences, owed: Int, post: () -> Boolean): Boolean {
        return true
    }
}'
  local boot='object BootResume {
    private fun resume(context: Context, watchdog: Boolean): Boolean {
        val stop = UserStop.enforce(context)
        val prefs = HavenPrefs.open(context)
        ResumeState.observe(ResumeState.open(context), held)
        val stopUnknown = stop.verdict == StopVerdict.UNKNOWN
        val decision = decideResume(
            userStopped = stop.verdict == StopVerdict.STOPPED,
            stopUnknown = stopUnknown,
        )
        when (resumeAction(decision, watchdog, sharingOn, serviceStopped, stop.latched, stopUnknown)) {
            ResumeAction.START -> start(context)
            ResumeAction.NOTIFY -> postNotice(context, owedCauses(stopUnknown, held))
            ResumeAction.NOTHING -> Unit
            ResumeAction.DISARM -> return false
        }
        return true
    }

    fun postRefusedStartNotice(context: Context) {
        postNotice(context, refusedStartCauses(currentCauses(context)))
    }

    private fun postNotice(context: Context, owed: Int) {
        ResumeState.claimNotice(ResumeState.open(context), owed) { ResumeNotice.post(context) }
    }

    private fun start(context: Context) {
        try {
            ContextCompat.startForegroundService(
                context,
                Intent(context, ForegroundService::class.java),
            )
            ResumeState.clearProofs(ResumeState.open(context))
            ResumeNotice.cancel(context)
        } catch (_: Exception) {
            postNotice(context, ResumeCause.START_REFUSED)
        }
    }
}

object UserStop {
    fun read(context: Context): StopRead = ResumeState.stopRead(
        ResumeState.open(context),
        sdk = Build.VERSION.SDK_INT,
    )

    private fun exits(context: Context): List<ExitRecord>? {
        return context.getSystemService(ActivityManager::class.java)
            ?.getHistoricalProcessExitReasons(context.packageName, 0, 0)
            ?.map {
                val updateKill = isUpdateKill(it.reason, it.description, context.packageName)
                ExitRecord(it.pid, it.timestamp, it.reason, updateKill)
            }
    }

    fun enforce(context: Context): StopRead {
        val stop = read(context)
        ResumeState.enforce(ResumeState.open(context), stop, BootResume.bootCount(context)) {
            WorkManager.getInstance(context).cancelUniqueWork(it)
        }
        return stop
    }
}'
  local engine='private fun status(context: Context): Map<String, Any?> = mapOf(
    "resumesAfterUpdate" to
        (Build.VERSION.SDK_INT !in Build.VERSION_CODES.R..Build.VERSION_CODES.TIRAMISU),
)

object ServiceEngine {
    override fun onEngineCreate(flutterEngine: FlutterEngine?) {
        context?.let { ResumeState.clearProofs(ResumeState.open(it)) }
        val messenger = flutterEngine?.dartExecutor?.binaryMessenger ?: return
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "postResumeNotice" -> {
                BootResume.postRefusedStartNotice(ctx)
                result.success(null)
            }
        }
    }

    override fun onTaskStart(starter: FlutterForegroundTaskStarter) {
        val ctx = context ?: return
        val now = System.currentTimeMillis()
        ResumeState.recordTaskStart(
            ResumeState.open(ctx),
            Process.myPid(),
            now,
            BootResume.bootCount(ctx),
            UserStop.exitKeys(ctx),
            BootResume.currentCauses(ctx),
        )
        ShutdownProof.register(ctx, now)
        ResumeWatchdog.arm(ctx)
    }

    override fun onTaskDestroy() {
        context?.let { ShutdownProof.unregister(it) }
    }
}'
  local watchdog='class ResumeWatchdog(context: Context, params: WorkerParameters) :
    CoroutineWorker(context, params) {
    override suspend fun doWork(): Result = withContext(Dispatchers.Main) {
        if (!BootResume.watch(applicationContext)) {
            WorkManager.getInstance(applicationContext).cancelUniqueWork(UNIQUE_NAME)
        }
        Result.success()
    }

    fun arm(context: Context) {
        WorkManager.getInstance(context).enqueueUniquePeriodicWork(UNIQUE_NAME, ExistingPeriodicWorkPolicy.UPDATE, request)
    }
}'
  local proof='object ShutdownProof {
    fun register(context: Context, startedAtMs: Long) {
        unregister(context)
        val proof = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                if (intent.action != Intent.ACTION_SHUTDOWN) return
                val state = ResumeState.open(context)
                val own = proofIsOwn(
                    ResumeState.sharingPid(state),
                    ResumeState.sharingStartedAt(state),
                    Process.myPid(),
                    startedAtMs,
                )
                if (own) ResumeState.setAliveAtShutdown(state)
            }
        }
        val filter = IntentFilter(Intent.ACTION_SHUTDOWN).apply {
            priority = IntentFilter.SYSTEM_HIGH_PRIORITY - 1
        }
        ContextCompat.registerReceiver(context, proof, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
        receiver = proof
    }
}'
  local gate='import dev.fluttercommunity.workmanager.BackgroundWorker

class CatchupStopGate : WorkerFactory() {
    override fun createWorker(
        appContext: Context,
        workerClassName: String,
        workerParameters: WorkerParameters,
    ): ListenableWorker? {
        declineAfterStop(workerClassName, { UserStop.read(appContext) }) {
            Handler(Looper.getMainLooper()).post { UserStop.enforce(appContext) }
        }
        return null
    }

    companion object {
        const val UNIQUE_NAME = "haven.background_catchup"

        val WORKER_CLASS: String = BackgroundWorker::class.java.name
    }
}

fun declineAfterStop(workerClassName: String, read: () -> StopRead, enforce: () -> Unit) {
    if (workerClassName != CatchupStopGate.WORKER_CLASS || read().verdict == StopVerdict.NONE) return
    enforce()
    throw CatchupDeclined()
}

class CatchupDeclined : IllegalStateException()'
  local app='class HavenApplication : Application(), Configuration.Provider {
    override val workManagerConfiguration: Configuration
        get() = Configuration.Builder().setWorkerFactory(CatchupStopGate()).build()
}'
  local activity='class MainActivity : FlutterActivity() {
    override fun onResume() {
        super.onResume()
        ResumeNotice.cancel(this)
        ResumeState.observe(ResumeState.open(this), BootResume.currentCauses(this))
    }
}'
  local manifest='<manifest xmlns:android="http://schemas.android.com/apk/res/android" xmlns:tools="http://schemas.android.com/tools">
  <application>
    <provider android:name="androidx.startup.InitializationProvider" tools:node="merge">
      <meta-data android:name="androidx.emoji2.text.EmojiCompatInitializer" tools:node="remove" />
      <meta-data android:name="androidx.work.WorkManagerInitializer" tools:node="remove" />
    </provider>
  </application>
</manifest>'
  local worker="const String kBackgroundCatchupTaskName = 'haven.background_catchup';"

  _stop_case() { # <label> <want-rc> <check> [<file>=<body>]...: today's fixtures, each named file replaced
    local label="$1" want="$2" fn="$3" got=0 arg dir
    shift 3
    checked=$(( checked + 1 ))
    dir="${tmp}/case${checked}"
    mkdir -p "$dir"
    printf '%s\n' "$rule" >"$dir/ResumeRule.kt"
    printf '%s\n' "$boot" >"$dir/BootResume.kt"
    printf '%s\n' "$engine" >"$dir/BackgroundLocation.kt"
    printf '%s\n' "$watchdog" >"$dir/ResumeWatchdog.kt"
    printf '%s\n' "$proof" >"$dir/ShutdownProof.kt"
    printf '%s\n' "$gate" >"$dir/CatchupStopGate.kt"
    printf '%s\n' "$app" >"$dir/HavenApplication.kt"
    printf '%s\n' "$activity" >"$dir/MainActivity.kt"
    printf '%s\n' "$manifest" >"$dir/AndroidManifest.xml"
    printf '%s\n' "$worker" >"$dir/background_catchup_worker.dart"
    for arg in "$@"; do printf '%s\n' "${arg#*=}" >"$dir/${arg%%=*}"; done
    ( "$fn" "$dir" "$dir/AndroidManifest.xml" "$dir/background_catchup_worker.dart" ) >/dev/null 2>&1 || got=$?
    if [[ "${got}" -eq "${want}" ]]; then
      printf '  \033[1;32mPASS\033[0m %s (rc=%d)\n' "${label}" "${got}"
    else
      printf '  \033[1;31mFAIL\033[0m %s (want rc=%d, got rc=%d)\n' "${label}" "${want}" "${got}" >&2
      fails=1
    fi
  }

  printf '\033[1;34m[check_m7_native_wake_guards]\033[0m self-test: checks 14p-14s, the user'"'"'s Stop and the resume notice\n'

  local c
  for c in check_resume_watchdog_rule check_shutdown_proof check_catchup_gate check_notice_claim; do
    _stop_case "${c}: today's tree passes" 0 "$c"
  done

  c=check_resume_watchdog_rule
  _stop_case '14p: a constraint on the watchdog FAILS' 1 "$c" \
    "ResumeWatchdog.kt=${watchdog/ExistingPeriodicWorkPolicy.UPDATE, request/ExistingPeriodicWorkPolicy.UPDATE, request.setConstraints(c)}"
  _stop_case '14p: the watchdog armed with KEEP FAILS' 1 "$c" \
    "ResumeWatchdog.kt=${watchdog/ExistingPeriodicWorkPolicy.UPDATE/ExistingPeriodicWorkPolicy.KEEP}"
  _stop_case '14p: the watchdog armed with REPLACE FAILS' 1 "$c" \
    "ResumeWatchdog.kt=${watchdog/ExistingPeriodicWorkPolicy.UPDATE/ExistingPeriodicWorkPolicy.REPLACE}"
  _stop_case '14p: the watchdog armed with CANCEL_AND_REENQUEUE FAILS' 1 "$c" \
    "ResumeWatchdog.kt=${watchdog/ExistingPeriodicWorkPolicy.UPDATE/ExistingPeriodicWorkPolicy.CANCEL_AND_REENQUEUE}"
  _stop_case '14p: the watchdog enqueued as no unique work FAILS' 1 "$c" \
    "ResumeWatchdog.kt=${watchdog/enqueueUniquePeriodicWork(UNIQUE_NAME, ExistingPeriodicWorkPolicy.UPDATE, request)/enqueue(request)}"
  _stop_case '14p: UPDATE only in a comment, KEEP in the code FAILS' 1 "$c" \
    "ResumeWatchdog.kt=${watchdog/ExistingPeriodicWorkPolicy.UPDATE, request/ExistingPeriodicWorkPolicy.KEEP, request) \/\/ ExistingPeriodicWorkPolicy.UPDATE}"
  _stop_case '14p: a second enqueue with KEEP beside UPDATE FAILS' 1 "$c" \
    "ResumeWatchdog.kt=${watchdog/ExistingPeriodicWorkPolicy.UPDATE, request)/ExistingPeriodicWorkPolicy.UPDATE, request)
        WorkManager.getInstance(context).enqueueUniquePeriodicWork(UNIQUE_NAME, ExistingPeriodicWorkPolicy.KEEP, request)}"
  _stop_case '14p: the arm before the record FAILS' 1 "$c" \
    "BackgroundLocation.kt=${engine/        val now = System.currentTimeMillis()/        ResumeWatchdog.arm(ctx)
        val now = System.currentTimeMillis()}"
  _stop_case '14p: a task start without its known exits FAILS' 1 "$c" \
    "BackgroundLocation.kt=${engine/            UserStop.exitKeys(ctx),/            null,}"
  _stop_case '14p: a task start forgetting every notified cause FAILS' 1 "$c" \
    "BackgroundLocation.kt=${engine/            BootResume.currentCauses(ctx),/            0,}"
  _stop_case '14p: a Stop not answered first FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/    userStopped -> ResumeDecision.NOTHING
/}"
  _stop_case '14p: cannot-tell falls through to the grants FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/    stopUnknown -> ResumeDecision.NOTIFY
/}"
  _stop_case '14p: a second START arm FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/    stopUnknown -> ResumeDecision.NOTIFY/    stopUnknown -> ResumeDecision.START}"
  _stop_case '14p: the watchdog kept on a latched verdict FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/ || stopLatched) -> ResumeAction.DISARM/) -> ResumeAction.DISARM}"
  _stop_case '14p: the watchdog posts cannot-tell FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/ && !(watchdog && stopUnknown) -> ResumeAction.NOTIFY/ -> ResumeAction.NOTIFY}"
  _stop_case '14p: a run that reads before it enforces FAILS' 1 "$c" \
    "BootResume.kt=${boot/        val stop = UserStop.enforce(context)
        val prefs = HavenPrefs.open(context)/        val prefs = HavenPrefs.open(context)
        val stop = UserStop.enforce(context)}"
  _stop_case '14p: the grant causes never observed FAILS' 1 "$c" \
    "BootResume.kt=${boot/        ResumeState.observe(ResumeState.open(context), held)
/}"
  _stop_case '14p: a constant latch handed to resumeAction FAILS' 1 "$c" \
    "BootResume.kt=${boot/serviceStopped, stop.latched, stopUnknown)/serviceStopped, false, stopUnknown)}"
  _stop_case '14p: enforce cancels nothing FAILS' 1 "$c" \
    "BootResume.kt=${boot/            WorkManager.getInstance(context).cancelUniqueWork(it)/            Unit}"

  c=check_shutdown_proof
  _stop_case '14q: an exported receiver FAILS' 1 "$c" \
    "ShutdownProof.kt=${proof/ContextCompat.RECEIVER_NOT_EXPORTED/ContextCompat.RECEIVER_EXPORTED}"
  _stop_case '14q: the default priority FAILS' 1 "$c" \
    "ShutdownProof.kt=${proof/            priority = IntentFilter.SYSTEM_HIGH_PRIORITY - 1/            priority = 0}"
  _stop_case '14q: a proof for any start FAILS' 1 "$c" \
    "ShutdownProof.kt=${proof/                if (own) ResumeState.setAliveAtShutdown(state)/                ResumeState.setAliveAtShutdown(state)}"
  _stop_case '14q: a second writer of the proof FAILS' 1 "$c" \
    "BootResume.kt=${boot/            ResumeNotice.cancel(context)/            ResumeNotice.cancel(context)
            ResumeState.setAliveAtShutdown(ResumeState.open(context))}"
  _stop_case '14q: the receiver never registered FAILS' 1 "$c" \
    "BackgroundLocation.kt=${engine/        ShutdownProof.register(ctx, now)
/}"
  _stop_case '14q: the receiver outliving its task FAILS' 1 "$c" \
    "BackgroundLocation.kt=${engine/        context?.let \{ ShutdownProof.unregister(it) \}/        Unit}"
  _stop_case '14q: a bring-up keeping the proofs FAILS' 1 "$c" \
    "BackgroundLocation.kt=${engine/        context?.let \{ ResumeState.clearProofs(ResumeState.open(it)) \}
/}"
  _stop_case '14q: the proofs used up before the start is made FAILS' 1 "$c" \
    "BootResume.kt=${boot/        try \{
            ContextCompat/        try \{
            ResumeState.clearProofs(ResumeState.open(context))
            ContextCompat}"

  c=check_catchup_gate
  _stop_case '14r: the default WorkManager initializer kept FAILS' 1 "$c" \
    "AndroidManifest.xml=${manifest/      <meta-data android:name=\"androidx.work.WorkManagerInitializer\" tools:node=\"remove\" \/>
/}"
  _stop_case '14r: the initializer merged, not removed FAILS' 1 "$c" \
    "AndroidManifest.xml=${manifest/WorkManagerInitializer\" tools:node=\"remove\"/WorkManagerInitializer\" tools:node=\"merge\"}"
  _stop_case '14r: no worker factory FAILS' 1 "$c" \
    "HavenApplication.kt=${app/.setWorkerFactory(CatchupStopGate())/}"
  _stop_case '14r: WorkManager initialized by hand FAILS' 1 "$c" \
    "MainActivity.kt=${activity/        super.onResume()/        super.onResume()
        WorkManager.initialize(this, Configuration.Builder().build())}"
  _stop_case '14r: a unique name that drifted from Dart FAILS' 1 "$c" \
    "background_catchup_worker.dart=${worker/haven.background_catchup/haven.catchup}"
  _stop_case '14r: the worker class as a string FAILS' 1 "$c" \
    "CatchupStopGate.kt=${gate/BackgroundWorker::class.java.name/\"dev.fluttercommunity.workmanager.BackgroundWorker\"}"
  _stop_case '14r: createWorker without the gate FAILS' 1 "$c" \
    "CatchupStopGate.kt=${gate/        declineAfterStop(workerClassName, \{ UserStop.read(appContext) \}) \{
            Handler(Looper.getMainLooper()).post \{ UserStop.enforce(appContext) \}
        \}
/}"
  _stop_case '14r: a decline that enforces nothing FAILS' 1 "$c" \
    "CatchupStopGate.kt=${gate/    enforce()
    throw/    throw}"
  _stop_case '14r: a refusal with a message FAILS' 1 "$c" \
    "CatchupStopGate.kt=${gate/IllegalStateException()/IllegalStateException(\"declined\")}"
  _stop_case '14r: a constant SDK FAILS' 1 "$c" \
    "BootResume.kt=${boot/        sdk = Build.VERSION.SDK_INT,/        sdk = 34,}"
  _stop_case '14r: only the newest exit record FAILS' 1 "$c" \
    "BootResume.kt=${boot/getHistoricalProcessExitReasons(context.packageName, 0, 0)/getHistoricalProcessExitReasons(context.packageName, 0, 1)}"
  _stop_case '14r: an update promised to resume on every SDK FAILS' 1 "$c" \
    "BackgroundLocation.kt=${engine/(Build.VERSION.SDK_INT !in Build.VERSION_CODES.R..Build.VERSION_CODES.TIRAMISU)/true}"
  _stop_case '14r: the Android 11-13 range moved FAILS' 1 "$c" \
    "BackgroundLocation.kt=${engine/Build.VERSION_CODES.R..Build.VERSION_CODES.TIRAMISU/Build.VERSION_CODES.R..Build.VERSION_CODES.S}"
  _stop_case '14r: an update kill matched by contains FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/description == \"\[FORCE STOP\] stop \$packageName due to pkg removed\"/description?.contains(\"due to pkg removed\") == true}"
  _stop_case '14r: an update kill matched by prefix FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/description == \"\[FORCE STOP\] stop \$packageName due to pkg removed\"/description?.startsWith(\"[FORCE STOP] stop \$packageName\") == true}"
  _stop_case '14r: an update kill matched by a regex FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/description == \"\[FORCE STOP\] stop \$packageName due to pkg removed\"/description?.matches(Regex(\".*pkg removed\")) == true}"
  _stop_case '14r: an update kill of any reason FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/    reason == ApplicationExitInfo.REASON_USER_REQUESTED &&
/}"
  _stop_case '14r: an update kill with a second way in FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/due to pkg removed\"/due to pkg removed\" ||
        description == null}"
  _stop_case '14r: an update kill excused below Android 14 FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/UPDATE_KILL_SDK = Build.VERSION_CODES.UPSIDE_DOWN_CAKE/UPDATE_KILL_SDK = Build.VERSION_CODES.R}"
  _stop_case '14r: the update kill read on every SDK FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/fresh.filter \{ sdk >= UPDATE_KILL_SDK && it.updateKill \}/fresh.filter \{ it.updateKill \}}"
  _stop_case '14r: the records left unclassified FAILS' 1 "$c" \
    "BootResume.kt=${boot/ExitRecord(it.pid, it.timestamp, it.reason, updateKill)/ExitRecord(it.pid, it.timestamp, it.reason)}"
  _stop_case '14r: the text of another package FAILS' 1 "$c" \
    "BootResume.kt=${boot/isUpdateKill(it.reason, it.description, context.packageName)/isUpdateKill(it.reason, it.description, \"com.example\")}"
  _stop_case '14r: the description kept in a record FAILS' 1 "$c" \
    "ResumeRule.kt=${rule/val updateKill: Boolean = false)/val updateKill: Boolean = false, val description: String? = null)}"
  _stop_case '14r: the description read elsewhere FAILS' 1 "$c" \
    "BackgroundLocation.kt=${engine/        val now = System.currentTimeMillis()/        val now = System.currentTimeMillis()
        val text = exit.description}"

  c=check_notice_claim
  _stop_case '14s: a second post FAILS' 1 "$c" \
    "ResumeWatchdog.kt=${watchdog/        Result.success()/        ResumeNotice.post(applicationContext)
        Result.success()}"
  _stop_case '14s: a post outside the claim FAILS' 1 "$c" \
    "BootResume.kt=${boot/        ResumeState.claimNotice(ResumeState.open(context), owed) \{ ResumeNotice.post(context) \}/        ResumeNotice.post(context)}"
  _stop_case '14s: a refused start owing another cause FAILS' 1 "$c" \
    "BootResume.kt=${boot/            postNotice(context, ResumeCause.START_REFUSED)/            postNotice(context, currentCauses(context))}"
  _stop_case '14s: the Dart refusal routed past the claim FAILS' 1 "$c" \
    "BackgroundLocation.kt=${engine/                BootResume.postRefusedStartNotice(ctx)/                ResumeNotice.show(ctx)}"
  _stop_case '14s: a fixed cause never forgotten FAILS' 1 "$c" \
    "MainActivity.kt=${activity/        ResumeState.observe(ResumeState.open(this), BootResume.currentCauses(this))
/}"

  if (( checked != EXPECTED_STOP_FIXTURES )); then
    printf '\033[1;31m[check_m7_native_wake_guards] FAIL:\033[0m the 14p-14s self-test ran %d fixture(s) and EXPECTED_STOP_FIXTURES pins %d. Adding or removing a fixture is a deliberate act: change it here in the same commit.\n' \
      "${checked}" "${EXPECTED_STOP_FIXTURES}" >&2
    fails=1
  fi
  if (( fails )); then
    printf '\033[1;31m[check_m7_native_wake_guards] FAIL:\033[0m self-test failed — this guard cannot be trusted until it is fixed\n' >&2
    exit 2
  fi
  printf '\033[1;34m[check_m7_native_wake_guards]\033[0m OK: checks 14p-14s self-test passed (%d fixtures).\n' "${checked}"
}

# --- dispatch (before any repo read, so --self-test stays hermetic) --------
if [[ "${1:-}" == "--self-test" ]]; then
  telemetry_self_test
  log_scan_self_test
  native_self_test
  catchup_rearm_self_test
  resume_stop_self_test
  exit 0
fi
if (( $# != 0 )); then
  echo "ERROR: usage: $(basename "${BASH_SOURCE[0]}") [--self-test]" >&2
  exit 2
fi

for f in "$WORKER" "$IOS_DART" "$MGR" "$MANIFEST" "$SLC" "$BGT" "$APPDELEGATE" "$SCENEDELEGATE" "$PLIST" "$PUBSPEC" "$LIVE_SYNC" "$MAIN"; do
  [[ -f "$f" ]] || { echo "FAIL: expected M7 file not found: $f" >&2; exit 1; }
done

# ---------------------------------------------------------------------------
# 1. Android callbackDispatcher: WidgetsFlutterBinding + DartPluginRegistrant
#    initialised (in that order) BEFORE the WorkManager task body, in EXECUTABLE
#    code. Missing registrant => MissingPluginException → silent no-op (bug #1).
# ---------------------------------------------------------------------------
wfb="$(first_code_line 'WidgetsFlutterBinding.ensureInitialized()' "$WORKER")"
dpr="$(first_code_line 'DartPluginRegistrant.ensureInitialized()' "$WORKER")"
# A call, never the helper's own `void executeWakeTask(` definition line.
exec_task="$(first_code_line_e '^[[:space:]]*executeWakeTask\(' "$WORKER")"
if [[ -z "$wfb" || -z "$dpr" || -z "$exec_task" ]]; then
  fail "callbackDispatcher missing (in code) WidgetsFlutterBinding (${wfb:-absent}) / DartPluginRegistrant (${dpr:-absent}) / executeWakeTask (${exec_task:-absent}) (reverted-draft bug #1)"
elif ! { [[ "$wfb" -le "$dpr" ]] && [[ "$dpr" -le "$exec_task" ]]; }; then
  fail "callbackDispatcher order wrong: WidgetsFlutterBinding(L$wfb) -> DartPluginRegistrant(L$dpr) -> executeWakeTask(L$exec_task) must be non-decreasing (bug #1)"
fi

# ---------------------------------------------------------------------------
# 2. RebootReceiver (and any descendant) MUST NOT carry tools:node="replace"
#    (strips the plugin's BOOT_COMPLETED intent-filter — bug #2). Uses xmllint so
#    XML comments cannot hide it and child self-closing tags cannot end the scope
#    early. RestartReceiver legitimately keeps it (not matched — scoped by name).
# ---------------------------------------------------------------------------
reboot_count="$(xmllint --nonet --xpath "count(//receiver[contains(@*[local-name()='name'],'RebootReceiver')])" "$MANIFEST" 2>/dev/null)"
if [[ -z "$reboot_count" || "$reboot_count" == "0" ]]; then
  fail "RebootReceiver element not found in $MANIFEST (manifest structure changed?)"
else
  reboot_node_attrs="$(xmllint --nonet --xpath "//receiver[contains(@*[local-name()='name'],'RebootReceiver')]/descendant-or-self::*/@*[local-name()='node']" "$MANIFEST" 2>/dev/null)"
  if grep -q 'replace' <<<"$reboot_node_attrs"; then
    fail "RebootReceiver (or a descendant) carries tools:node=\"replace\" — strips the plugin's BOOT_COMPLETED intent-filter (reverted-draft bug #2)."
  fi
fi

# ---------------------------------------------------------------------------
# 3. No [weak channel] / [unowned channel] capture in the Swift handlers
#    (deallocates before the async closure runs → dead wake / crash — bug #3).
# ---------------------------------------------------------------------------
for f in "$SLC" "$BGT"; do
  if code_has_e '(weak|unowned)[ \t]+channel' "$f"; then
    fail "$(basename "$f") captures the channel [weak/unowned] (reverted-draft bug #3): $(code_view "$f" | grep -nE '(weak|unowned)[ \t]+channel' | head -1)"
  fi
done

# ---------------------------------------------------------------------------
# 4. The channel MUST be a STRONG stored `var channel: FlutterMethodChannel`
#    property, never weak/unowned (regardless of modifier order).
# ---------------------------------------------------------------------------
for f in "$SLC" "$BGT"; do
  decl="$(code_view "$f" | grep -nE 'var +channel *: *FlutterMethodChannel' | head -1)"
  if [[ -z "$decl" ]]; then
    fail "$(basename "$f") has no stored 'var channel: FlutterMethodChannel' property"
  elif grep -qE '(weak|unowned)' <<<"$decl"; then
    fail "$(basename "$f") declares the channel weak/unowned — must be strongly retained: $decl"
  fi
done

# ---------------------------------------------------------------------------
# 5. BGTask identifier parity: HavenBGTaskHandler.taskIdentifier (the refresh
#    task) and .processingTaskIdentifier (the processing task, 2026-12-11) are
#    EXACTLY the Info.plist BGTaskSchedulerPermittedIdentifiers entries, and
#    UIBackgroundModes names `fetch` and `processing`, the modes they need
#    (xmllint = XML-comment safe; whole-line fixed-string compare = no
#    regex-metachar or substring leniency). A permitted identifier with no
#    handler, or a registered one not permitted, breaks Apple's contract.
# ---------------------------------------------------------------------------
plist_ids="$(xmllint --nonet --xpath "//key[text()='BGTaskSchedulerPermittedIdentifiers']/following-sibling::array[1]/string/text()" "$PLIST" 2>/dev/null)"
swift_ids=""
for decl in 'static let taskIdentifier' 'static let processingTaskIdentifier'; do
  swift_id="$(swift_str_value "$decl" "$BGT")"
  if [[ -z "$swift_id" ]]; then
    fail "could not extract HavenBGTaskHandler.${decl#static let } from $BGT"
  else
    swift_ids+="${swift_id}"$'\n'
    grep -qxF -- "$swift_id" <<<"$plist_ids" ||
      fail "BGTask identifier \"$swift_id\" (Swift) is NOT in Info.plist BGTaskSchedulerPermittedIdentifiers (comment-safe check) — a launch crash on device"
  fi
done
[[ "$(sort <<<"$plist_ids")" == "$(sed '/^$/d' <<<"$swift_ids" | sort)" ]] ||
  fail "Info.plist BGTaskSchedulerPermittedIdentifiers ($(tr '\n' ' ' <<<"$plist_ids")) is not exactly the two HavenBGTaskHandler identifiers — every permitted identifier needs a registered handler"
plist_modes="$(xmllint --nonet --xpath "//key[text()='UIBackgroundModes']/following-sibling::array[1]/string/text()" "$PLIST" 2>/dev/null)"
for mode in fetch processing; do
  grep -qxF -- "$mode" <<<"$plist_modes" ||
    fail "Info.plist UIBackgroundModes lacks '${mode}' — the $([[ "$mode" == fetch ]] && echo 'refresh' || echo 'processing') task never runs (found: $(tr '\n' ' ' <<<"${plist_modes:-none}"))"
done

# ---------------------------------------------------------------------------
# 6. SLC + BGTask teardown channels bound (by VALUE) to their OWN distinct
#    channel — a value swap (each on the WRONG channel → both uncancellable on
#    disable) is caught. The old shared name must appear nowhere.
# ---------------------------------------------------------------------------
if grep -rqs "ios_background_scheduler_teardown" "${REPO_ROOT}/haven/ios" "${REPO_ROOT}/haven/lib"; then
  fail "the collided teardown channel name 'ios_background_scheduler_teardown' still appears — SLC and BGTask must use separate channels"
fi
code_has_e 'teardownChannelName *= *"haven\.app/ios_slc_teardown"' "$SLC" ||
  fail "HavenSLCHandler.teardownChannelName is not bound to \"haven.app/ios_slc_teardown\""
code_has_e 'teardownChannelName *= *"haven\.app/ios_bgtask_teardown"' "$BGT" ||
  fail "HavenBGTaskHandler.teardownChannelName is not bound to \"haven.app/ios_bgtask_teardown\""
code_has_e 'teardownChannelName *= *"haven\.app/ios_bgtask_teardown"' "$SLC" &&
  fail "HavenSLCHandler is bound to the BGTask teardown channel (swapped)"
code_has_e 'teardownChannelName *= *"haven\.app/ios_slc_teardown"' "$BGT" &&
  fail "HavenBGTaskHandler is bound to the SLC teardown channel (swapped)"

# ---------------------------------------------------------------------------
# 7. WorkManager registration double-gated by an actual `if (...) return|{`
#    guard — !backgroundCatchupEnabled (inert) AND !Platform.isAndroid (keeps
#    workmanager_apple inert on iOS) — BEFORE the first Workmanager().initialize().
#    Binds to the guard structure, so a bare condition in dead code won't pass.
# ---------------------------------------------------------------------------
init_line="$(first_code_line 'Workmanager().initialize' "$WORKER")"
flag_gate="$(first_code_line_e 'if[^;{]*!backgroundCatchupEnabled\)[^;]*(return|\{)' "$WORKER")"
android_gate="$(first_code_line_e 'if[^;{]*!Platform\.isAndroid\)[^;]*(return|\{)' "$WORKER")"
if [[ -z "$init_line" ]]; then
  fail "no Workmanager().initialize() found in code in $WORKER"
else
  { [[ -n "$flag_gate" ]] && [[ "$flag_gate" -lt "$init_line" ]]; } ||
    fail "Workmanager().initialize()(L${init_line}) is not preceded by an 'if (!backgroundCatchupEnabled) return;' guard (L${flag_gate:-absent})"
  { [[ -n "$android_gate" ]] && [[ "$android_gate" -lt "$init_line" ]]; } ||
    fail "Workmanager().initialize()(L${init_line}) is not preceded by an 'if (!Platform.isAndroid) return;' guard (L${android_gate:-absent})"
fi

# ---------------------------------------------------------------------------
# 8. iOS handler: an `if (!backgroundCatchupEnabled) return|{` guard precedes the
#    runCatchup FFI call; the Android worker re-checks kBackgroundSharingKey.
# ---------------------------------------------------------------------------
[[ -n "$(first_code_line 'getBool(kBackgroundSharingKey)' "$WORKER")" ]] ||
  fail "Android worker does not re-check intent via getBool(kBackgroundSharingKey) in executable code"
ios_gate="$(first_code_line_e 'if[^;{]*!backgroundCatchupEnabled\)[^;]*(return|\{)' "$IOS_DART")"
ios_call="$(first_code_line 'runCatchup(isBackgroundWake: true)' "$IOS_DART")"
if [[ -z "$ios_call" ]]; then
  fail "iOS handler does not call runCatchup(isBackgroundWake: true) in executable code"
elif [[ -z "$ios_gate" || "$ios_gate" -ge "$ios_call" ]]; then
  fail "iOS handler's 'if (!backgroundCatchupEnabled) return' guard (L${ios_gate:-absent}) does not precede the runCatchup FFI call (L$ios_call)"
fi

# ---------------------------------------------------------------------------
# 9. NO push / FCM / APNs / notification-server creep (the M7 architecture
#    rejects push — a coordinator learning wake-timing is a privacy regression).
#    Broad plugin-name matching (not a fixed allowlist) + the whole ios/Runner
#    tree (incl. *.entitlements) + Podfile for remote-push tokens.
# ---------------------------------------------------------------------------
if grep -qiE '^[[:space:]]+[a-z0-9_]*(firebase_messaging|onesignal|apns|pushy|pusher_beams|airship|urbanairship|notifee)[a-z0-9_]*:' "$PUBSPEC"; then
  fail "a push/FCM/APNs dependency was added to pubspec.yaml — the M7 architecture forbids push (privacy regression)"
fi
push_targets=("$IOS_DIR")
[[ -f "${REPO_ROOT}/haven/ios/Podfile" ]] && push_targets+=("${REPO_ROOT}/haven/ios/Podfile")
if grep -rqsiE 'remote-notification|aps-environment|registerForRemoteNotifications|didReceiveRemoteNotification' "${push_targets[@]}"; then
  fail "a remote/push-notification token (remote-notification / aps-environment / registerForRemoteNotifications / didReceiveRemoteNotification) appears under haven/ios — push background delivery is forbidden by the M7 architecture"
fi

# ---------------------------------------------------------------------------
# 9b. NO analytics / crash-reporting / advertising dependency surface — the
#     sibling of check 9. Scans the Dart, Rust, Gradle, AndroidManifest and iOS
#     plist layers; see the header for the arrival paths covered, the four it
#     cannot reach, and why a dev_dependency fails.
# ---------------------------------------------------------------------------
telemetry_dependency_scan "$REPO_ROOT" || FAILED=1

# ---------------------------------------------------------------------------
# 10. No secret/location/error-internal logging in the native wake files (a log
#     that interpolates a sensitive value, logs it via an os_log %{public}
#     specifier, or logs an error's whole value / .localizedDescription).
#     Conservative: current logs use \(type(of: error)) / %@ .code — not
#     flagged. The scan itself lives in `presence_only_log_scan` (above), driven
#     by fixtures in `--self-test`; this loop only names the files it runs on.
#
#     THE LIST IS THE CHECK. A native file that is not named here is not
#     scanned, and nothing else in CI looks at native logging at all — which is
#     how the four files added on 2026-09-03 (both iOS handlers, the Kotlin wake
#     lock and its Dart client) sat outside a green guard. A new Swift/Kotlin
#     file in the background path belongs in this list in the commit that adds
#     it. The two added by the iOS native location owner are the densest
#     location surfaces in the app: HavenLocationStreamHandler.swift holds every
#     CLLocation the device produces, and ios_location_source.dart is the Dart
#     side of the same channel. Their fixtures are planted below (a `\(loc` in
#     Swift, a `${fix` in Dart), because the sink map's "lat"/"lon" dictionary
#     KEYS are string literals, not interpolation, and must not false-positive.
# ---------------------------------------------------------------------------
for f in "$SLC" "$BGT" "$WORKER" "$IOS_DART" "$APPDELEGATE" "$MGR" \
  "$BG_SESSION" "$LOC_AUTH" "$WAKE_LOCK_KT" "$HAVEN_APP_KT" "$WAKE_LOCK_DART" \
  "$STREAM_HANDLER" "$IOS_SOURCE" "$BOOT_RESUME_KT" "$RESUME_RULE_KT" \
  "$BOOT_RECEIVER_KT" "$RESUME_NOTICE_KT" "$BG_LOCATION_KT" "$RESUME_GATE_DART" \
  "$SHUTDOWN_PROOF_KT" "$CATCHUP_GATE_KT"; do
  presence_only_log_scan "$f" || FAILED=1
done

# ---------------------------------------------------------------------------
# 11. Cancel-on-disable kill switch, bound to the ENCLOSING FUNCTIONS (not
#     file-scoped): disableBackgroundScheduling() must call both native teardowns,
#     and cancelNativeSchedulers() must issue both stopSLC + cancelAllBGTasks.
# ---------------------------------------------------------------------------
mgr_body="$(fn_slice 'disableBackgroundScheduling' "$MGR")"
grep -qF -- 'cancelBackgroundCatchup(' <<<"$mgr_body" ||
  fail "disableBackgroundScheduling() does not call cancelBackgroundCatchup() (Android task not cancelled on opt-out)"
grep -qF -- 'cancelNativeSchedulers(' <<<"$mgr_body" ||
  fail "disableBackgroundScheduling() does not call cancelNativeSchedulers() (iOS SLC/BGTask not cancelled on opt-out)"
ios_teardown_body="$(fn_slice 'cancelNativeSchedulers' "$IOS_DART")"
grep -qF -- "invokeMethod<void>('stopSLC')" <<<"$ios_teardown_body" ||
  fail "cancelNativeSchedulers() does not invoke 'stopSLC' (SLC monitoring not stopped on opt-out)"
grep -qF -- "invokeMethod<void>('cancelAllBGTasks')" <<<"$ios_teardown_body" ||
  fail "cancelNativeSchedulers() does not invoke 'cancelAllBGTasks' (pending BGTask not cancelled on opt-out)"

# ---------------------------------------------------------------------------
# 12. Main catch-up trigger channel parity (SLC/BGT Swift + Dart identical) and
#     the trigger MUST be payload-free (arguments: nil) so no location/pubkey can
#     be smuggled through the native->Dart signal.
# ---------------------------------------------------------------------------
slc_ch="$(swift_str_value 'static let channelName' "$SLC")"
bgt_ch="$(swift_str_value 'static let channelName' "$BGT")"
dart_ch="$(code_view "$IOS_DART" | grep -oE "_kCatchupChannelName = '[^']+'" | grep -oE "'[^']+'" | tr -d "'" | head -1)"
if [[ -z "$slc_ch" || "$slc_ch" != "$bgt_ch" || "$slc_ch" != "$dart_ch" ]]; then
  fail "iOS catch-up channel mismatch: SLC='${slc_ch:-?}' BGT='${bgt_ch:-?}' Dart='${dart_ch:-?}' — all must be identical or the wake is silently dead"
fi
for f in "$SLC" "$BGT"; do
  code_has_e 'invokeMethod\("runCatchup", *arguments: *nil' "$f" ||
    fail "$(basename "$f") runCatchup invoke must pass arguments: nil (payload-free trigger — no location/pubkey smuggling)"
done

# ---------------------------------------------------------------------------
# 13. AppDelegate MUST retain the handlers as STORED PROPERTIES (a local would
#     deallocate when didFinishLaunching returns → BGTask [weak self] sees nil
#     → every task marked failed; for the location stream handler, the
#     CLLocationManager and the live event sink would go with it and the iOS
#     position stream would simply end mid-session).
#
#     SceneDelegate holds and builds none: it does not exist on a scene-less
#     background launch and dies with its scene.
#
#     And the location stream handler, the one native file that HOLDS every
#     coordinate the device produces, must contain NO PUBLISH SITE. Its only
#     two ways to reach the network are a networking API of its own or a
#     native→Dart trigger, so both are banned by name: it talks to Dart through
#     the event sink, its channel replies and ONE payload-free nudge,
#     `invokeMethod("locationLaunch", arguments: nil)` in notifyLocationLaunch()
#     (D4, 2026-11-28), which carries nothing and starts nothing itself. The
#     stream handler has no publish site; a location relaunch publishes only
#     through Dart's burst plane (OD-R1, 2026-11-26) — and the SLC and BGTask
#     handlers stay receive-only, their ONE sanctioned trigger
#     (`invokeMethod("runCatchup", arguments: nil)`) pinned payload-free by
#     check 12.
# ---------------------------------------------------------------------------
code_has_e 'private +(lazy +)?(let|var) +bgTaskHandler' "$APPDELEGATE" ||
  fail "AppDelegate does not retain bgTaskHandler as a stored property"
code_has_e 'private +(lazy +)?(let|var) +slcHandler' "$APPDELEGATE" ||
  fail "AppDelegate does not retain slcHandler as a stored property"
code_has_e 'private +(lazy +)?(let|var) +locationStreamHandler' "$APPDELEGATE" ||
  fail "AppDelegate does not retain locationStreamHandler as a stored property — a local would deallocate when didFinishLaunching returns, taking the CLLocationManager and the live event sink with it, and the iOS position stream would end mid-session with no error anywhere"

if [[ ! -f "$STREAM_HANDLER" ]]; then
  fail "check 13: expected file not found: $STREAM_HANDLER"
else
  check_stream_handler_no_publish "$STREAM_HANDLER" || FAILED=1
fi
check_scene_delegate_holds_no_handler "$SCENEDELEGATE" || FAILED=1

# ===========================================================================
# RELEASED-STATE PINS (M7-E + M11 LIVE) — checks 14a-14i, and the Android
# boot/update resume pins 14j-14o after them. A regression that
# re-inerts a shipped feature (M7-E background wakes, or M11's live-sync engine)
# turns these red. See the header for the rollback story.
# ===========================================================================

# 14a. backgroundCatchupEnabled MUST be `true` (LIVE). Bound to the const
#      declaration so a mere reference elsewhere cannot satisfy it, and the
#      `= false` form must be absent (catches a half-edit / stray shadow).
code_has_e 'const bool backgroundCatchupEnabled *= *true' "$LIVE_SYNC" ||
  fail "14a: backgroundCatchupEnabled is not declared '= true' in $(basename "$LIVE_SYNC") — the feature is inert (M7-E requires it LIVE)"
code_has_e 'const bool backgroundCatchupEnabled *= *false' "$LIVE_SYNC" &&
  fail "14a: backgroundCatchupEnabled is declared '= false' — the M7-E feature is inert"

# 14b. liveSyncEnabled MUST default to `true` (LIVE — M11 Phase B flipped it, so
#      a production release build, which passes no --dart-define, resolves the
#      persistent live-sync engine ON). It is a compile-time
#      `bool.fromEnvironment('HAVEN_LIVE_SYNC', defaultValue: true)` const, so
#      the invariant is the declaration's `defaultValue: true`, not a bare
#      `= true`. This pins the RELEASED state (mirroring 14a for
#      backgroundCatchupEnabled): a silent re-inert — flipping `defaultValue`
#      back to `false`, or a bare `= false` — turns this red. The `-A3` window
#      ties the default to THIS const's declaration (not some other future
#      `bool.fromEnvironment`). On an INTENTIONAL live-sync rollback (M11 plan
#      §8) this check is reverted together with the `defaultValue: false` it
#      pins — it correctly fails first.
live_sync_decl="$(code_view "$LIVE_SYNC" | grep -A3 -E 'const liveSyncEnabled *= *bool\.fromEnvironment' || true)"
grep -qE 'defaultValue: *true' <<<"$live_sync_decl" ||
  fail "14b: liveSyncEnabled does not default to true — M11 Phase B ships the persistent live-sync engine ON; a re-inert to defaultValue:false (or a bare '= false') is a released-state regression (an intentional plan-§8 rollback reverts this check with it)"
grep -qE 'defaultValue: *false' <<<"$live_sync_decl" &&
  fail "14b: liveSyncEnabled defaultValue is 'false' — the M11-shipped live-sync engine was re-inerted outside a plan-§8 rollback (which must revert this guard too)"
code_has_e 'const liveSyncEnabled *= *false' "$LIVE_SYNC" &&
  fail "14b: liveSyncEnabled is a bare '= false' — the M11-shipped live-sync engine was re-inerted"

# 14c. The plugin's RebootReceiver is REMOVED from the merged manifest, and
#      BootResumeReceiver takes its place: not exported (only the system sends
#      these broadcasts), and filtering exactly BOOT_COMPLETED and
#      MY_PACKAGE_REPLACED — no unprotected QUICKBOOT_POWERON any app could
#      send, no LOCKED_BOOT_COMPLETED before the user's storage is unlocked.
#      The plugin's receiver started on options an OLD build stored, so the
#      first update shipping a fix could not take part, and it could not see a
#      permission revoked while Haven was not running. xmllint = comment safe.
reboot_node="$(xmllint --nonet --xpath "string(//receiver[@*[local-name()='name']='com.pravera.flutter_foreground_task.service.RebootReceiver']/@*[local-name()='node'])" "$MANIFEST" 2>/dev/null)"
[[ "$reboot_node" == "remove" ]] ||
  fail "14c: the plugin RebootReceiver is not tools:node=\"remove\" (got '${reboot_node:-absent}') — it would start the service on options an old build stored, outside the resume rule"
boot_exported="$(xmllint --nonet --xpath "string(//receiver[@*[local-name()='name']='.BootResumeReceiver']/@*[local-name()='exported'])" "$MANIFEST" 2>/dev/null)"
[[ "$boot_exported" == "false" ]] ||
  fail "14c: .BootResumeReceiver android:exported is '${boot_exported:-absent}', must be 'false' (only the system sends boot and package-replaced broadcasts)"
boot_actions="$(xmllint --nonet --xpath "//receiver[@*[local-name()='name']='.BootResumeReceiver']/intent-filter/action/@*[local-name()='name']" "$MANIFEST" 2>/dev/null | grep -oE '"[^"]+"' | tr -d '"' | sort | tr '\n' ' ')"
[[ "$boot_actions" == "android.intent.action.BOOT_COMPLETED android.intent.action.MY_PACKAGE_REPLACED " ]] ||
  fail "14c: .BootResumeReceiver must filter exactly BOOT_COMPLETED and MY_PACKAGE_REPLACED (got '${boot_actions:-none}')"

# 14d. RestartReceiver MUST STAY enabled="false" (Haven manages the FGS
#      lifecycle explicitly; the plugin's ANR/kill auto-restart is suppressed).
#      This receiver legitimately keeps tools:node="replace" (unlike Reboot).
restart_enabled="$(xmllint --nonet --xpath "string(//receiver[contains(@*[local-name()='name'],'RestartReceiver')]/@*[local-name()='enabled'])" "$MANIFEST" 2>/dev/null)"
[[ "$restart_enabled" == "false" ]] ||
  fail "14d: RestartReceiver android:enabled is '${restart_enabled:-absent}', must stay 'false' (Haven owns the FGS lifecycle)"
restart_node="$(xmllint --nonet --xpath "//receiver[contains(@*[local-name()='name'],'RestartReceiver')]/descendant-or-self::*/@*[local-name()='node']" "$MANIFEST" 2>/dev/null)"
grep -q 'replace' <<<"$restart_node" ||
  fail "14d: RestartReceiver lost tools:node=\"replace\" — the plugin's auto-restart-on-ANR/kill behaviour would return"

# 14e. The plugin's boot/update options are ABSENT. They steer only its
#      RebootReceiver (removed, 14c); back in place they read as a second start
#      path outside the resume rule.
for opt in autoRunOnBoot autoRunOnMyPackageReplaced; do
  code_has "$opt" "$MGR" &&
    fail "14e: $opt is set in $(basename "$MGR") — BootResumeReceiver owns the boot and update start under the resume rule"
done

# 14f. The worker runs the REAL bootstrap, not the comment stub. Pin the three
#      load-bearing bootstrap calls (in executable code) + the receive-only
#      chokepoint. The old stub (`_runCatchupViaProviders`) was pure comments,
#      so requiring these in code proves it was replaced.
code_has 'RustLib.init()' "$WORKER" ||
  fail "14f: worker does not call RustLib.init() in code — the bootstrap is still the inert stub"
code_has 'CircleManagerFfi.newInstance' "$WORKER" ||
  fail "14f: worker does not open a CircleManagerFfi in code — the bootstrap is still the inert stub"
code_has_e 'runCatchup\(isBackgroundWake: true' "$WORKER" ||
  fail "14f: worker does not call runCatchup(isBackgroundWake: true) in code — the receive-only chokepoint is missing"

# 14g. The pending-MLS-wipe read (M10.1 gate) MUST precede the sweep call in the
#      worker — a wake must decline BEFORE it can open/create MLS state a logout
#      is destroying. Structure-bound ordering (comment-stripped line numbers).
wipe_read="$(first_code_line 'kPendingMlsWipeKey' "$WORKER")"
sweep_call="$(first_code_line_e 'runCatchup\(isBackgroundWake: true' "$WORKER")"
if [[ -z "$wipe_read" ]]; then
  fail "14g: worker never reads kPendingMlsWipeKey — the M10.1 pending-wipe gate is missing"
elif [[ -z "$sweep_call" ]]; then
  fail "14g: worker never calls runCatchup(isBackgroundWake: true) — cannot verify gate ordering"
elif [[ "$wipe_read" -ge "$sweep_call" ]]; then
  fail "14g: the kPendingMlsWipeKey gate (L$wipe_read) does not precede the sweep (L$sweep_call) — a wake could touch MLS state mid-wipe"
fi

# 14h. main() MUST still write the iOS flag mirror AND register the iOS catch-up
#      handler in EXECUTABLE code (A8). The D7 sim test calls these functions
#      itself, so only a source pin here catches a deleted call-site (on which
#      the iOS arming + rollback re-inert both depend).
code_has 'writeCatchupEnabledMirror()' "$MAIN" ||
  fail "14h: main.dart no longer calls writeCatchupEnabledMirror() — iOS never learns the flag value (arming + rollback re-inert both break)"
code_has 'registerIosBackgroundCatchupHandler(' "$MAIN" ||
  fail "14h: main.dart no longer calls registerIosBackgroundCatchupHandler() — the iOS runCatchup channel is unhandled"

# 14i. AppDelegate MUST re-arm SLC + BGTask on every backgrounding (A3),
#      reached from SceneDelegate.sceneDidEnterBackground — see
#      check_background_rearm above.
check_background_rearm "$APPDELEGATE" "$SCENEDELEGATE" || FAILED=1
# …and didFinishLaunching schedules it on EVERY launch, a location relaunch
# included (OD-R1, 2026-11-26): a relaunched process that iOS suspends again
# keeps the BGTask floor. At the body's own depth, so nothing conditional
# (the former relaunch/else split above all) encloses it.
launch_depth="$(fn_slice 'didFinishLaunchingWithOptions' "$APPDELEGATE" | awk "${LITERAL_FREE}"'
  index($0, "bgTaskHandler.scheduleNextCatchup()") > 0 && !found { print depth; found = 1 }
  { lfree = literal_free($0); depth += gsub(/[{]/, "&", lfree) - gsub(/[}]/, "&", lfree) }')"
if [[ "$launch_depth" != "1" ]]; then
  fail "14i: didFinishLaunching does not schedule the BGTask unconditionally (bgTaskHandler.scheduleNextCatchup() at brace depth ${launch_depth:-none}, want 1) — a location relaunch that iOS suspends again would lose its catch-up floor"
fi

# 14j. No android:stopWithTask anywhere: with it the service would stop when
#      Haven is swiped away, and the plugin would return START_NOT_STICKY.
stop_with_task="$(xmllint --nonet --xpath "count(//@*[local-name()='stopWithTask'])" "$MANIFEST" 2>/dev/null)"
[[ "$stop_with_task" == "0" ]] ||
  fail "14j: the manifest sets android:stopWithTask — sharing would stop when Haven is swiped away"
code_has 'stopWithTask' "$MGR" &&
  fail "14j: $(basename "$MGR") sets stopWithTask — sharing would stop when Haven is swiped away"

# 14k. The Kotlin resume rule reads the SAME preferences the Dart side writes
#      and the FGS gate reads: each literal in ResumeRule.kt is 'flutter.' plus
#      its Dart constant, and the version is Dart's Android one. A drift reads a
#      key nobody writes, which fails closed into a notice for everyone, or
#      reads a stale version, which would resume without current consent.
dart_const() { # <name> <file>: the value of `const <type> <name> = <literal>;`
  local v; v="$(code_view "$2" | tr '\n' ' ')"
  grep -oE "const (String|int) $1 *= *('[^']*'|[0-9]+)" <<<"$v" | head -1 | sed -E "s/.*= *//; s/'//g"
}
kt_const() { # <name>: the value of `const val <name> = <literal>` in ResumeRule.kt
  local v; v="$(code_view "$RESUME_RULE_KT")"
  grep -oE "const val $1 *= *(\"[^\"]*\"|[0-9]+L)" <<<"$v" | head -1 | sed -E 's/.*= *//; s/"//g'
}
if [[ ! -f "$RESUME_RULE_KT" ]]; then
  fail "14k: expected file not found: $RESUME_RULE_KT"
else
  while read -r kt dart file; do
    want="flutter.$(dart_const "$dart" "$file")"
    got="$(kt_const "$kt")"
    [[ "$want" != "flutter." && "$got" == "$want" ]] ||
      fail "14k: ResumeRule.kt $kt is '${got:-absent}', must be '$want' (Dart $dart)"
  done <<EOF14K
SHARING kBackgroundSharingKey $LOCATION_CONSTS
DISCLOSURE_FOREGROUND kLocationDisclosureAcceptedKey $LOCATION_CONSTS
DISCLOSURE_BACKGROUND kLocationDisclosureBackgroundAcceptedKey $LOCATION_CONSTS
DISCLOSURE_BACKGROUND_VERSION kLocationDisclosureBackgroundVersionKey $LOCATION_CONSTS
LOCALE kLocaleKey $LOCALE_PROVIDER
EOF14K
  want_version="$(dart_const kAndroidBackgroundDisclosureVersion "$LOCATION_CONSTS")L"
  got_version="$(kt_const BACKGROUND_DISCLOSURE_VERSION)"
  [[ "$want_version" != "L" && "$got_version" == "$want_version" ]] ||
    fail "14k: ResumeRule.kt BACKGROUND_DISCLOSURE_VERSION is '${got_version:-absent}', must be '$want_version' (Dart kAndroidBackgroundDisclosureVersion)"
  for key in kBackgroundSharingKey kLocationDisclosureAcceptedKey \
    kLocationDisclosureBackgroundAcceptedKey kLocationDisclosureBackgroundVersionKey; do
    code_has "$key" "$RESUME_GATE_DART" ||
      fail "14k: $(basename "$RESUME_GATE_DART") no longer reads $key — the FGS gate and the boot receiver must apply the same rule"
  done
fi

# 14l. The resume path logs nothing (Rule 15) and the notice shows fixed text:
#      every title/text the builder sets is a R.string resource, never a value
#      assembled at runtime.
for f in "$BOOT_RESUME_KT" "$RESUME_RULE_KT" "$BOOT_RECEIVER_KT" "$RESUME_NOTICE_KT" "$BG_LOCATION_KT" \
  "$RESUME_WATCHDOG_KT" "$SYSTEM_RESTRICTIONS_KT" "$SHUTDOWN_PROOF_KT" "$CATCHUP_GATE_KT" "$MAIN_ACTIVITY_KT"; do
  if [[ ! -f "$f" ]]; then
    fail "14l: expected file not found: $f"
    continue
  fi
  code_has_e '\bLog\.|println\(|\bprint\(' "$f" &&
    fail "14l: $(basename "$f") logs — the resume path logs nothing (Rule 15)"
done
if [[ -f "$RESUME_NOTICE_KT" ]]; then
  notice_text="$(code_view "$RESUME_NOTICE_KT" | grep -E 'setContentTitle\(|setContentText\(|bigText\(|NotificationChannel\(' -A2 || true)"
  for call in setContentTitle setContentText bigText; do
    line="$(grep -E "$call\(" -A1 <<<"$notice_text" | tr -d '\n')"
    grep -qE "$call\( *(text\.)?getString\(R\.string\.android_resume_notice_[a-z_]+\)" <<<"$line" ||
      fail "14l: ResumeNotice.kt $call does not take a R.string.android_resume_notice_* resource directly: ${line:-absent}"
    grep -qE '\$|" *\+|\+ *"' <<<"$line" &&
      fail "14l: ResumeNotice.kt $call assembles its text at runtime: $line"
  done
fi

# 14m. flutter_foreground_task stays at the version BootResume.kt was written
#      against. It calls the plugin's ForegroundServiceStatus,
#      NotificationContent and ForegroundService directly, and depends on its
#      REBOOT start, its stored-options reload and its START_STICKY mapping, so a
#      bump re-reads those (as an MDK bump re-reads sdk_client.rs) and moves
#      this pin in the same commit.
fft_version="$(awk '/^  flutter_foreground_task:/{f=1} f && /^    version:/{gsub(/"/,"",$2); print $2; exit}' "$PUBSPEC_LOCK")"
[[ "$fft_version" == "11.0.3" ]] ||
  fail "14m: flutter_foreground_task resolves to '${fft_version:-absent}', not 11.0.3 — re-read the plugin classes BootResume.kt calls, then move this pin"

# 14n. The system-start gate is the first thing the task's onStart awaits:
#      a boot, update or sticky start is judged before the idle flag, Rust,
#      the keyring or the session.
onstart_body="$(fn_slice 'Future<void> onStart(DateTime timestamp, TaskStarter starter)' "$TASK_DART")"
if [[ -z "$onstart_body" ]]; then
  fail "14n: no onStart in $(basename "$TASK_DART")"
else
  first_await="$(grep -nE '\bawait\b' <<<"$onstart_body" | head -1)"
  grep -qF 'await gate.check(starter)' <<<"$first_await" ||
    fail "14n: onStart's first await is not the system-start gate: ${first_await:-none}"
fi

# 14o. A stop Haven makes is recorded even when no service runs: the boot
#      receiver reads the plugin's API_STOP as "Haven stopped sharing", and the
#      plugin writes it only when it stops a RUNNING service, so a stop of a
#      service that already died would leave a notice owed to whoever is (or
#      is no longer) signed in at the next boot.
mark_kt="$(fn_slice 'fun markStopped(context: Context)' "$BOOT_RESUME_KT")"
if ! grep -qF 'if (ForegroundService.isRunningServiceState.value) return' <<<"$mark_kt" ||
  ! grep -qF 'ForegroundServiceStatus.setData(context, ForegroundServiceAction.API_STOP)' <<<"$mark_kt"; then
  fail "14o: BootResume.markStopped no longer writes API_STOP for a service that is not running (and only then)"
fi
code_has '"markStopped" -> {' "$BG_LOCATION_KT" && code_has 'BootResume.markStopped(activity)' "$BG_LOCATION_KT" ||
  fail "14o: BackgroundLocation.kt no longer answers markStopped with BootResume.markStopped"
stop_dart="$(fn_slice 'static Future<void> _stopService() async {' "$MGR")"
grep -A1 -F 'if (!isRunning) {' <<<"$stop_dart" | grep -qF 'await _markStopped();' ||
  fail "14o: $(basename "$MGR") _stopService no longer records the stop when no service is running"

# 14p-14s. The user's Stop in every run, the shutdown proof, the catch-up's
#      refusal and the resume notice's one way out (the functions above).
check_resume_watchdog_rule "$KOTLIN_DIR" || true
check_shutdown_proof "$KOTLIN_DIR" || true
check_catchup_gate "$KOTLIN_DIR" "$MANIFEST" "$WORKER" || true
check_notice_claim "$KOTLIN_DIR" || true

# 14t. A start of the sharing task re-arms the catch-up after the gate lets it
#      run, and never initializes WorkManager (the function above).
check_catchup_rearm "$TASK_DART" "$WORKER" || true

# ---------------------------------------------------------------------------
if [[ "$FAILED" -ne 0 ]]; then
  echo "M7 native-wake guard FAILED — see failures above." >&2
  exit 1
fi
echo "OK: M7 native-wake structural invariants hold (13 checks + the 9b dependency-surface scan + 9 released-state pins + 11 Android resume pins)."
