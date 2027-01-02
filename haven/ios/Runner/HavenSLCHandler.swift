import CoreLocation
import Flutter
import os

/// The unified-log destination for this file's DEBUG diagnostics.
///
/// `os_log` under a Haven subsystem, never `NSLog`: the runtime log scanner
/// decides whose line a `log show` record is from the record's own emitter —
/// its subsystem, else the emitting library, else the process
/// (`tooling/logscan/policy.toml`'s `owned_emitters`). An `NSLog` record
/// reaches `_os_log_impl` from inside Foundation and carries no subsystem at
/// all, and `Foundation` is the library on 36 673 lines of one real capture,
/// vendor plugins included, so it can never be owned. A subsystem Haven names
/// makes these lines Haven's by construction rather than by inference. A
/// file-level constant so the call sites can name it bare, which is what
/// `scripts/ci/check_native_log_allowlist.sh` admits as a logged argument.
///
/// No `type:` at the call sites: that is OS_LOG_TYPE_DEFAULT, which logd
/// PERSISTS. `.debug` and `.info` live in a wrapping memory buffer that
/// `log collect` finds only if it runs soon enough — the eviction that cost CI
/// run 35280144455's two long lanes their Rust plant.
private let HAVEN_SLC_LOG = OSLog(subsystem: "haven_ios", category: "slc")

/// Owns a CLLocationManager for Significant-Location-Change (SLC) monitoring
/// and triggers a Dart catch-up via a MethodChannel on SLC relaunches.
///
/// ## Purpose
///
/// SLC monitoring keeps the app alive (or relaunches it) in the background
/// when the device moves ~500 m. Haven uses this to trigger a receive-only
/// catch-up sweep so peers' location updates are decrypted without requiring
/// a full foreground session.
///
/// ## LIVE since M7-E (gated per call)
///
/// `startMonitoring()` is a no-op unless BOTH:
///   1. The user has enabled background sharing (`haven.background_sharing`
///      in UserDefaults/SharedPreferences), AND
///   2. `backgroundCatchupEnabled` is mirrored as true in UserDefaults
///      (`flutter.background_catchup_enabled`).
///
/// Since M7-E the Dart side writes `true` to
/// `flutter.background_catchup_enabled` at startup (see
/// `lib/src/services/ios_background_catchup.dart`), so monitoring arms once
/// the user enables background sharing. A rolled-back build rewrites `false`
/// on its first launch, re-inerting this path with no Swift change. Arming is
/// (re-)attempted at launch and on every `sceneDidEnterBackground`
/// (SceneDelegate → AppDelegate, A3 — closes the launch-arm-before-mirror-write
/// lag).
///
/// ## Relaunch region (paired with SLC, same gates)
///
/// SLC is driven by cell-tower transitions, so where towers are sparse
/// (rural areas, a single-tower town, indoors on Wi-Fi only) a terminated app
/// can go a long way before the OS decides anything "significant" happened.
/// Region monitoring is a second, independent relaunch source with the same
/// termination survival: one circular region (200 m for a user whose relaunch
/// resumes sharing, 500 m otherwise) centred on the last delivered fix,
/// re-centred on every SLC delivery, so leaving the
/// neighbourhood relaunches Haven even when SLC stays quiet. Exit only —
/// entry would fire immediately on re-arm and buy nothing.
///
/// It is armed and torn down strictly with SLC (same `isEnabled()` predicate,
/// same Always requirement, released by `stopMonitoring()`), adds no
/// UserDefaults key, and reaches Dart through the SAME `runCatchup` channel,
/// so this handler stays receive-only and the consent chokepoint is
/// unchanged. A relaunch publishes only through Dart's burst plane, never from
/// here. No coordinate is ever logged (Security Rule 6): the region's centre
/// is passed to CoreLocation and never to a log line.
///
/// ## Visits (Apple's third relaunch service, same gates plus the consent)
///
/// Visit monitoring relaunches a terminated app when iOS has a visit to
/// deliver — an arrival at or a departure from a place — which covers the
/// stop at the end of a journey SLC and the region may have missed. It is
/// started with SLC only for a user `resumeConsented()` holds for, and
/// stopped for everyone else at the same call: for them a relaunch is
/// receive-only, and a visit would only add sweeps (relay contact) they did
/// not agree to (Rule 10), as with the smaller region. Released by
/// `stopMonitoring()`. A visit reaches Dart through the same `runCatchup`
/// channel and re-centres the region; the visit itself — its coordinate and
/// its times — is never read.
///
/// All three wakes share one catch-up floor per process (`catchupDue()`): the
/// smaller circle would otherwise multiply background relay contact while
/// driving. The region always re-centres; only the sweep is throttled, and
/// the first wake of a process always sweeps.
///
/// Ceiling, stated honestly: like SLC, this cannot be proven on the Simulator
/// — see the owner checklist in `docs/M7_BACKGROUND_SHARING.md` §6.
///
/// ## Strong channel capture
///
/// The `FlutterMethodChannel` is held as a strong stored property. There is
/// NO `[weak channel]` capture in any `DispatchQueue.main.async` closure —
/// the reverted draft used weak captures which allowed the channel to
/// deallocate before use, silently killing both wake paths.
///
/// ## Main()-race mitigation
///
/// On SLC relaunch the Dart engine starts asynchronously. This handler does
/// NOT fire immediately on launch — it fires from the CLLocationManager
/// delegate after the engine is fully running. The 23-second background task
/// window (via `beginBackgroundTask`) gives the engine time to start and
/// register the channel handler. If the method call returns
/// `FlutterMethodNotImplemented` (Dart handler not yet registered), the
/// handler cancels its background task and reschedules by calling
/// `scheduleNextCatchup()` on the BGTask handler, which submits a
/// BGAppRefreshTask as a fallback wake. See `HavenBGTaskHandler` doc.
///
/// ## On-device validation required (cannot be asserted in flutter test)
///
///   - SLC wake fires on ~500 m movement; the region on leaving ~200 m
///     (~500 m without the current consent).
///   - Channel call reaches Dart handler (no weak-reference deallocation).
///   - Monitoring does NOT start when either flag is false (privacy inert).
///   - `stopMonitoring()` via Dart teardown channel actually stops SLC.
///   - A visit relaunches a terminated app.
final class HavenSLCHandler: NSObject, CLLocationManagerDelegate {
  /// The MethodChannel name for triggering a Dart catch-up from SLC wakes.
  static let channelName = "haven.app/ios_background_catchup"

  /// The MethodChannel name for SLC teardown requests from Dart.
  ///
  /// Dedicated to SLC — must NOT be shared with HavenBGTaskHandler. iOS keeps
  /// only one method-call handler per channel name, so a shared name would let
  /// one handler's registration silently overwrite the other's.
  static let teardownChannelName = "haven.app/ios_slc_teardown"

  /// UserDefaults key written by SharedPreferences for the background-sharing
  /// toggle. SharedPreferences stores bool values under the `flutter.` prefix.
  private static let kBgSharingKey = "flutter.haven.background_sharing"

  /// UserDefaults key written by Dart at startup to mirror the compile-time
  /// `backgroundCatchupEnabled` constant. With the flag OFF this is always
  /// false, so native scheduling never starts regardless of bg-sharing state.
  private static let kBgCatchupEnabledKey = "flutter.background_catchup_enabled"

  /// Identifier of the single relaunch region. Stable, so re-registering
  /// replaces the previous circle instead of accumulating regions (iOS caps an
  /// app at 20) and so `stopMonitoring()` can find it again after a relaunch,
  /// when `monitoredRegions` is restored by the OS rather than by this class.
  private static let relaunchRegionIdentifier = "haven.relaunch"

  /// Radius of the relaunch region, in metres, for a user whose relaunch
  /// resumes sharing (`resumeConsented()`). Smaller than the OS's ~500 m
  /// significant-change criterion (OD-R1, owner-directed 2026-11-26): it
  /// shortens the walk before a terminated Haven is back. Inside Apple's
  /// "1 to 400 metres work better" band; a tighter circle wakes the app on
  /// ordinary movement around home, which the catch-up floor below absorbs.
  private static let relaunchRegionRadiusMeters: CLLocationDistance = 200

  /// The radius for everyone else, whose relaunch is receive-only: the
  /// smaller circle would only add catch-up sweeps (relay contact) they did
  /// not agree to (Rule 10).
  private static let receiveOnlyRegionRadiusMeters: CLLocationDistance = 500

  /// SLC's own documented floor ("should not expect notifications more
  /// frequently than once every five minutes"), applied to both wake kinds'
  /// Dart catch-up within one process.
  private static let catchupFloorNanos: UInt64 = 300 * 1_000_000_000

  /// When Dart last answered a catch-up, on the monotonic clock, or nil.
  /// Only an answered call stamps it: a wake that found Dart not yet ready and
  /// fell back to a BGTask swept nothing.
  private var lastCatchupAt: UInt64?

  /// Oldest fix the region may be centred on.
  ///
  /// `CLLocationManager.location` is whatever CoreLocation last retrieved, and
  /// on a region-triggered relaunch it is NOT guaranteed to post-date the
  /// crossing — it can be a cached fix from an earlier session, i.e. the
  /// user's home. Centring the new circle there would pin it to a place the
  /// device has already left, so the NEXT departure never crosses a boundary
  /// and the relaunch source goes quiet exactly when it is needed. Skipping
  /// instead leaves the previous circle in place (no worse) and lets the next
  /// SLC delivery, which always carries a genuinely fresh location, re-centre
  /// it. Generous rather than tight, and knowingly so: at vehicle speed a
  /// 300 s-old fix is already ~8 km away, far outside the circle it would
  /// centre. That direction is unreachable here — a crossing-triggered wake
  /// carries a fix seconds old, and SLC delivers its own — so the bound only
  /// ever has to reject a previous session's cache, which is the case that
  /// silently pins the circle to the user's home.
  private static let relaunchRegionMaxFixAge: TimeInterval = 300

  private let locationManager = CLLocationManager()

  /// Strong reference to the catch-up trigger channel. Must NOT be weak.
  private var channel: FlutterMethodChannel?

  /// Background task ID for the current SLC-triggered wake window (~23 s).
  private var bgTaskId: UIBackgroundTaskIdentifier = .invalid

  /// Reference to the BGTask handler, used to schedule a fallback BGTask
  /// if the Dart handler is not yet registered on SLC relaunch.
  private weak var bgTaskHandler: HavenBGTaskHandler?

  /// Told when the catch-up window expires. Weak: `AppDelegate` retains both
  /// handlers for the app's lifetime.
  weak var sessionHandler: HavenBackgroundSessionHandler?

  /// Called once per enabled delivery, SLC, relaunch-region exit or visit,
  /// before the catch-up floor. `AppDelegate` wires it to the location-launch rule
  /// (OD-R1), which needs every delivery: the floor would hide one.
  var onLocationEvent: (() -> Void)?

  /// Creates the SLC handler.
  ///
  /// - Parameters:
  ///   - bgTaskHandler: The BGTask handler used for fallback scheduling when
  ///     the Dart channel handler is not yet registered on cold SLC relaunch.
  init(bgTaskHandler: HavenBGTaskHandler?) {
    self.bgTaskHandler = bgTaskHandler
    super.init()
    locationManager.delegate = self
  }

  // MARK: - Registration

  /// Registers the MethodChannel on the given binary messenger and sets up
  /// the teardown channel so Dart can stop SLC monitoring.
  ///
  /// Must be called from `didFinishLaunchingWithOptions` after the Flutter
  /// engine is running (mirrors `HavenLocationAuthHandler.register`).
  func register(with messenger: FlutterBinaryMessenger) {
    // Strong reference — no [weak channel] capture anywhere below.
    let catchupChannel = FlutterMethodChannel(
      name: Self.channelName,
      binaryMessenger: messenger
    )
    self.channel = catchupChannel

    // Teardown channel: Dart calls "stopSLC" when the user disables background
    // sharing (wired in disableBackgroundScheduling() → cancelNativeSchedulers).
    let teardownChannel = FlutterMethodChannel(
      name: Self.teardownChannelName,
      binaryMessenger: messenger
    )
    teardownChannel.setMethodCallHandler { [weak self] call, result in
      guard let self = self else {
        result(FlutterError(code: "unavailable", message: "SLC handler deallocated", details: nil))
        return
      }
      switch call.method {
      case "stopSLC":
        self.stopMonitoring()
        result(nil)
      default:
        result(FlutterMethodNotImplemented)
      }
    }
  }

  // MARK: - Enable predicate

  /// Returns true only when BOTH the bg-sharing toggle AND the
  /// `backgroundCatchupEnabled` mirror are true in UserDefaults.
  ///
  /// Re-read at every call site (never cached), so a Dart-side opt-out or a
  /// rollback build's `false` mirror takes effect on the next wake/arm.
  private func isEnabled() -> Bool {
    let defaults = UserDefaults.standard
    let bgSharing = defaults.bool(forKey: Self.kBgSharingKey)
    let catchupEnabled = defaults.bool(forKey: Self.kBgCatchupEnabledKey)
    return bgSharing && catchupEnabled
  }

  // MARK: - Monitoring lifecycle

  /// Starts SLC monitoring when the enable predicate holds AND the app has
  /// CLAuthorizationStatus.authorizedAlways.
  ///
  /// Safe to call multiple times (CLLocationManager ignores redundant
  /// `startMonitoringSignificantLocationChanges` calls).
  func startMonitoring() {
    guard isEnabled() else {
      // Background sharing off (or a rolled-back build wrote a false
      // mirror) → arm nothing.
      return
    }
    guard locationManager.authorizationStatus == .authorizedAlways else {
      // Cannot monitor without Always authorization. The SLC path is purely
      // additive — foreground sharing still works without it.
      return
    }
    locationManager.startMonitoringSignificantLocationChanges()
    // Re-decided at every arm, so a consent gained or lost since the last one
    // takes effect here (see "Visits" above).
    if HavenBackgroundSessionHandler.resumeConsented() {
      locationManager.startMonitoringVisits()
    } else {
      locationManager.stopMonitoringVisits()
    }
    // Arm the relaunch region from whatever fix CoreLocation already holds.
    // A cold launch with no cached fix simply arms nothing here; the first SLC
    // delivery centres it.
    refreshRelaunchRegion(around: locationManager.location)
  }

  /// Stops SLC and visit monitoring, releases the relaunch region and forgets
  /// the recorded background starts, unconditionally.
  ///
  /// Called from the Dart teardown channel when the user disables background
  /// sharing, so SLC wakes stop immediately after opt-out.
  func stopMonitoring() {
    locationManager.stopMonitoringSignificantLocationChanges()
    locationManager.stopMonitoringVisits()
    stopRelaunchRegion()
    endBackgroundTask()
    HavenBackgroundStarts.clear()
  }

  /// Re-centres the single relaunch region on [location].
  ///
  /// No-op when there is no fix to centre on, when that fix is older than
  /// `relaunchRegionMaxFixAge`, when region monitoring is unavailable on this
  /// device, or when the enable predicate no longer holds — the last of which
  /// makes this safe to call from any delivery path.
  ///
  /// The region APIs used here (`CLCircularRegion`,
  /// `isMonitoringAvailable(for:)`, `startMonitoring(for:)`) are deprecated in
  /// favour of `CLMonitor` from iOS 17, but remain functional and are the only
  /// option at this target's floor (`IPHONEOS_DEPLOYMENT_TARGET = 15.0`). They
  /// compile as warnings only — no `SWIFT_TREAT_WARNINGS_AS_ERRORS` is set on
  /// the Runner target.
  private func refreshRelaunchRegion(around location: CLLocation?) {
    guard isEnabled(),
      locationManager.authorizationStatus == .authorizedAlways,
      CLLocationManager.isMonitoringAvailable(for: CLCircularRegion.self),
      let fix = location,
      -fix.timestamp.timeIntervalSinceNow <= Self.relaunchRegionMaxFixAge
    else { return }

    // `maximumRegionMonitoringDistance` reports -1 when region monitoring is
    // unavailable or unauthorized, and a bare `min` would then hand
    // CoreLocation a negative radius.
    let maxRadius = locationManager.maximumRegionMonitoringDistance
    let wanted = HavenBackgroundSessionHandler.resumeConsented()
      ? Self.relaunchRegionRadiusMeters
      : Self.receiveOnlyRegionRadiusMeters
    let region = CLCircularRegion(
      center: fix.coordinate,
      radius: maxRadius > 0 ? min(wanted, maxRadius) : wanted,
      identifier: Self.relaunchRegionIdentifier
    )
    // Exit only: an entry trigger fires the instant the region is armed around
    // the device's own position, which would wake the app for nothing.
    region.notifyOnEntry = false
    region.notifyOnExit = true
    // Same identifier → replaces the previous circle rather than adding one.
    locationManager.startMonitoring(for: region)
  }

  /// Stops monitoring the relaunch region, including one restored by the OS
  /// after a relaunch (this class never held a reference to that instance).
  private func stopRelaunchRegion() {
    for region in locationManager.monitoredRegions
    where region.identifier == Self.relaunchRegionIdentifier {
      locationManager.stopMonitoring(for: region)
    }
  }

  // MARK: - CLLocationManagerDelegate

  /// Fires on a significant location change (OS criterion: ~500 m movement).
  ///
  /// This also fires on SLC relaunch: the OS delivers the accumulated location
  /// update to the app, which is the trigger for the catch-up sweep.
  ///
  /// We open a background task to get ~23 s of execution time, then invoke
  /// the Dart channel. If the channel is not yet ready (cold SLC relaunch with
  /// a slow engine start), the `FlutterMethodNotImplemented` reply causes a
  /// fallback to the BGTask handler, which schedules another wake.
  func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
    // Re-check intent on every wake (C2 durable-intent re-check).
    guard isEnabled() else { return }
    onLocationEvent?()

    // Follow the device with the relaunch region so a termination is always
    // recoverable from wherever the app was last known to be.
    refreshRelaunchRegion(around: locations.last)

    guard catchupDue() else { return }
    beginCatchupWindow()
    triggerDartCatchup()
  }

  /// Fires when the device leaves the relaunch region, including on the
  /// relaunch of a terminated app. Same receive-only catch-up as an SLC wake.
  func locationManager(_ manager: CLLocationManager, didExitRegion region: CLRegion) {
    guard isEnabled(), region.identifier == Self.relaunchRegionIdentifier else { return }
    onLocationEvent?()

    // The circle just exited will not fire again on a continuing journey, so
    // re-centre it. `manager.location` is usually the fix that triggered this
    // crossing, but nothing guarantees it post-dates it — the staleness bound
    // inside `refreshRelaunchRegion` is what stops a cached fix from an
    // earlier session pinning the new circle where the device no longer is.
    refreshRelaunchRegion(around: manager.location)

    guard catchupDue() else { return }
    beginCatchupWindow()
    triggerDartCatchup()
  }

  /// Fires on a visit, including on the relaunch of a terminated app. Same
  /// receive-only catch-up as an SLC wake. The visit is unnamed (`_`) so its
  /// coordinate and times cannot be read here, let alone logged.
  func locationManager(_ manager: CLLocationManager, didVisit _: CLVisit) {
    guard isEnabled() else { return }
    onLocationEvent?()

    // A visit is where the device is now, so the circle follows it; the
    // staleness bound inside `refreshRelaunchRegion` rejects a cached fix.
    refreshRelaunchRegion(around: manager.location)

    guard catchupDue() else { return }
    beginCatchupWindow()
    triggerDartCatchup()
  }

  func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {
    // Log type only — never the error message (could contain location data).
    debugLog("SLC didFailWithError: \(type(of: error))")
    endBackgroundTask()
  }

  func locationManager(
    _ manager: CLLocationManager,
    monitoringDidFailFor region: CLRegion?,
    withError error: Error
  ) {
    // Type only: the identifier is a Haven constant, but the error may carry
    // region details. SLC remains armed, so this degrades the relaunch
    // coverage rather than disabling it.
    debugLog("region monitoring failed: \(type(of: error))")
  }

  // MARK: - Dart channel trigger

  /// Invokes `runCatchup` on the Dart MethodChannel.
  ///
  /// If the Dart handler is not yet registered (cold SLC relaunch before
  /// main() completes its ~10 awaits), `FlutterMethodNotImplemented` is
  /// received. In that case we schedule a BGAppRefreshTask as a fallback
  /// rather than losing the wake silently.
  private func triggerDartCatchup() {
    guard let channel = self.channel else {
      endBackgroundTask()
      return
    }

    channel.invokeMethod("runCatchup", arguments: nil) { [weak self] result in
      guard let self = self else { return }
      if (result as? NSObject) === FlutterMethodNotImplemented {
        // Dart handler not yet registered (cold-launch race). Schedule a
        // BGAppRefreshTask so the wake is not lost.
        debugLog("SLC: Dart handler not ready — scheduling BGTask fallback")
        self.bgTaskHandler?.scheduleNextCatchup()
      } else {
        self.lastCatchupAt = clock_gettime_nsec_np(CLOCK_MONOTONIC)
        if let flutterError = result as? FlutterError {
          // Dart threw — log type only (no message; could contain internal state).
          debugLog("SLC: Dart catch-up returned error: \(flutterError.code)")
        }
      }
      self.endBackgroundTask()
    }
  }

  /// Whether the floor has passed since Dart last answered a catch-up.
  /// `CLOCK_MONOTONIC` keeps counting through sleep on Darwin and ignores
  /// wall-clock changes, so setting the clock back cannot stretch the floor.
  private func catchupDue() -> Bool {
    guard let last = lastCatchupAt else { return true }
    return clock_gettime_nsec_np(CLOCK_MONOTONIC) &- last >= Self.catchupFloorNanos
  }

  // MARK: - Background task lifecycle

  /// Opens a background execution window if one is not already open. iOS
  /// typically grants ~23 s for tasks started from a location delegate in the
  /// background. `@objc`: RunnerTests drives it through the runtime.
  @objc private func beginCatchupWindow() {
    guard bgTaskId == .invalid else { return }
    bgTaskId = UIApplication.shared.beginBackgroundTask(withName: "haven.slc.catchup") {
      // Expiration handler: end the task gracefully. Dart first, because the
      // process may be suspended once the task has ended.
      self.sessionHandler?.notifyBackgroundWindowEnded()
      self.endBackgroundTask()
    }
  }

  private func endBackgroundTask() {
    guard bgTaskId != .invalid else { return }
    UIApplication.shared.endBackgroundTask(bgTaskId)
    bgTaskId = .invalid
  }

  // MARK: - Logging


  private func debugLog(_ message: String) {
    // Only log in debug builds — release builds silence all prints per
    // Haven's security policy (no internal state in logs).
    #if DEBUG
    os_log("%{public}@", log: HAVEN_SLC_LOG, message)
    #endif
  }
}
