#!/usr/bin/env bash
# EXPERIMENT, never merge. Every line is a fact, nothing is judged here.
set -uo pipefail
U="$1"; ID=com.example.locprobe; MAPS=com.apple.Maps
W="${RUNNER_TEMP}/probe"; mkdir -p "${W}/P.app"
STORE="${HOME}/Library/Developer/CoreSimulator/Devices/${U}/data/Library/Caches/locationd/clients.plist"
cat > "${W}/m.swift" <<'S'
import UIKit
import CoreLocation
@main class D: UIResponder, UIApplicationDelegate, CLLocationManagerDelegate {
  let m = CLLocationManager()
  func application(_ a: UIApplication, didFinishLaunchingWithOptions o: [UIApplication.LaunchOptionsKey: Any]?) -> Bool { m.delegate = self; return true }
  func locationManagerDidChangeAuthorization(_ m: CLLocationManager) {
    FileHandle.standardError.write("STATUS \(m.authorizationStatus.rawValue)\n".data(using: .utf8)!); exit(0)
  }
}
S
cat > "${W}/P.app/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${ID}</string><key>CFBundleExecutable</key><string>P</string><key>CFBundleName</key><string>P</string><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleVersion</key><string>1</string><key>CFBundleShortVersionString</key><string>1</string><key>MinimumOSVersion</key><string>15.0</string><key>LSRequiresIPhoneOS</key><true/><key>UIDeviceFamily</key><array><integer>1</integer></array><key>UILaunchScreen</key><dict/><key>NSLocationWhenInUseUsageDescription</key><string>x</string><key>NSLocationAlwaysAndWhenInUseUsageDescription</key><string>x</string><key>UIApplicationSceneManifest</key><dict><key>UIApplicationSupportsMultipleScenes</key><false/></dict></dict></plist>
P
xcrun -sdk iphonesimulator swiftc -parse-as-library -target arm64-apple-ios15.0-simulator "${W}/m.swift" -o "${W}/P.app/P"; echo "compile rc $?"
codesign -s - "${W}/P.app"; echo "sign rc $?"
t0=$SECONDS
rows() { echo "[$((SECONDS-t0))s] store($1): $(plutil -p "${STORE}" 2>/dev/null | awk '/^  "/{c=$1} /"Authorization" =>|"PromptedSettings"|"AuthorizationUpgradeAvailable"/{print c $0}' | grep -E "${ID}|${MAPS}" | tr -s ' ' | tr '\n' ';')"; }
ask() { local out; xcrun simctl terminate "${U}" "${ID}" >/dev/null 2>&1; out="$(perl -e 'alarm 60; exec @ARGV' xcrun simctl launch --console "${U}" "${ID}" 2>&1 | grep -E 'STATUS|rror' | head -2 | tr '\n' ' ')"; echo "[$((SECONDS-t0))s] app($1): ${out:-no answer}  (0 not determined, 2 denied, 3 always, 4 in use)"; }
p() { xcrun simctl privacy "${U}" "$@"; echo "[$((SECONDS-t0))s] privacy $*: rc $?"; }
watch() { local s; for s in 0 2 5 10 20; do sleep "${s}"; rows "$1 +${s}"; done; }
xcrun simctl help privacy 2>&1 | head -60
xcrun simctl install "${U}" "${W}/P.app"; echo "install rc $?"
rows fresh; ask fresh
echo "== A: reset all, no bundle"
p grant location "${ID}"; p grant location "${MAPS}"; sleep 2; rows granted; ask granted
p reset all; watch "reset all"; ask "after reset all"
echo "== B: reset location <bundle>"
p grant location "${ID}"; p grant location "${MAPS}"; sleep 2; rows granted; ask granted
p reset location "${ID}"; p reset location "${MAPS}"; watch "reset location id"; ask "after reset location id"
echo "== C: reset all <bundle>"
p grant location-always "${ID}"; p grant location "${MAPS}"; sleep 2; rows granted; ask granted
p reset all "${ID}"; p reset all "${MAPS}"; watch "reset all id"; ask "after reset all id"
echo "== D: uninstall and install again, no reset"
p grant location-always "${ID}"; sleep 2; ask granted
xcrun simctl uninstall "${U}" "${ID}"; echo "uninstall rc $?"; watch "uninstalled"
xcrun simctl install "${U}" "${W}/P.app"; rows reinstalled; ask reinstalled
echo "== E: reset location, no bundle"
p grant location-always "${ID}"; p grant location "${MAPS}"; sleep 2; rows granted
p reset location; watch "reset location"; ask "after reset location"
echo "== F: uninstall, then reset <bundle> of an app that is gone (the batch's order)"
p grant location-always "${ID}"; sleep 2
xcrun simctl uninstall "${U}" "${ID}"; p reset all "${ID}"; p reset location "${ID}"; p reset all; watch "gone"
xcrun simctl install "${U}" "${W}/P.app"; rows reinstalled; ask reinstalled
