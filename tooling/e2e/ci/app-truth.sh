#!/usr/bin/env bash
# EXPERIMENT, never merge. Every line is a fact, nothing is judged here.
set -uo pipefail
U="$1"; ID=com.example.locprobe; MAPS=com.apple.Maps
W="${RUNNER_TEMP}/probe"; mkdir -p "${W}/P.app"
STORE="${HOME}/Library/Developer/CoreSimulator/Devices/${U}/data/Library/Caches/locationd/clients.plist"
cat > "${W}/m.swift" <<'S'
import Foundation
import CoreLocation
final class D: NSObject, CLLocationManagerDelegate {
  func locationManagerDidChangeAuthorization(_ m: CLLocationManager) {
    FileHandle.standardError.write("STATUS \(m.authorizationStatus.rawValue)\n".data(using: .utf8)!); exit(0)
  }
}
@main struct M { static func main() {
  let d = D(), m = CLLocationManager(); m.delegate = d
  RunLoop.main.run(until: Date().addingTimeInterval(10))
  FileHandle.standardError.write("STATUS none-in-10s, property \(m.authorizationStatus.rawValue)\n".data(using: .utf8)!)
} }
S
cat > "${W}/P.app/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${ID}</string><key>CFBundleExecutable</key><string>P</string><key>CFBundleName</key><string>P</string><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleVersion</key><string>1</string><key>CFBundleShortVersionString</key><string>1</string><key>MinimumOSVersion</key><string>15.0</string><key>LSRequiresIPhoneOS</key><true/><key>UIDeviceFamily</key><array><integer>1</integer></array><key>UILaunchScreen</key><dict/><key>NSLocationWhenInUseUsageDescription</key><string>x</string><key>NSLocationAlwaysAndWhenInUseUsageDescription</key><string>x</string><key>UIApplicationSceneManifest</key><dict><key>UIApplicationSupportsMultipleScenes</key><false/></dict></dict></plist>
P
xcrun -sdk iphonesimulator swiftc -parse-as-library -target arm64-apple-ios15.0-simulator "${W}/m.swift" -o "${W}/P.app/P"; echo "compile rc $?"
codesign -s - "${W}/P.app"; echo "sign rc $?"
t0=$SECONDS
rows() { echo "[$((SECONDS-t0))s] store($1): $(plutil -p "${STORE}" 2>/dev/null | awk '/^  "/{c=$1} /"Authorization" =>|"PromptedSettings"|"AuthorizationUpgradeAvailable"/{print c $0}' | grep -E "${ID}|${MAPS}" | tr -s ' ' | tr '\n' ';')"; }
ask() { local out; xcrun simctl terminate "${U}" "${ID}" >/dev/null 2>&1; out="$(perl -e 'alarm 60; exec @ARGV' xcrun simctl launch --console "${U}" "${ID}" 2>&1 | head -4 | tr '\n' ' ')"; echo "[$((SECONDS-t0))s] app($1): ${out:-no answer}  (0 not determined, 2 denied, 3 always, 4 in use)"; }
p() { xcrun simctl privacy "${U}" "$@"; echo "[$((SECONDS-t0))s] privacy $*: rc $?"; }
watch() { local s; for s in 0 2 5 10 20; do sleep "${s}"; rows "$1 +${s}"; done; }
xcrun simctl help privacy 2>&1 | head -60
xcrun simctl install "${U}" "${W}/P.app"; echo "install rc $?"
rows fresh; ask fresh
echo "== without a bundle id"
p grant location "${ID}"; sleep 2; rows granted; ask granted
p reset all; sleep 3; rows "reset all"; ask "after reset all"
echo "== with a bundle id"
p grant location-always "${ID}"; sleep 2; rows granted; ask granted
p reset location "${ID}"; sleep 3; rows "reset id"; ask "after reset location id"
echo "== uninstall and install again"
p grant location-always "${ID}"; sleep 2; ask granted
xcrun simctl uninstall "${U}" "${ID}"; xcrun simctl install "${U}" "${W}/P.app"; rows reinstalled; ask reinstalled
