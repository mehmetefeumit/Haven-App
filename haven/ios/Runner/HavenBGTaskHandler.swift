import BackgroundTasks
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
private let HAVEN_BGTASK_LOG = OSLog(subsystem: "haven_ios", category: "bgtask")

/// Registers and handles a `BGAppRefreshTask` and a `BGProcessingTask` that
/// trigger a Dart catch-up sweep as a background floor for when SLC
/// monitoring is insufficient.
///
/// ## Purpose
///
/// `BGAppRefreshTask` provides a best-effort periodic floor (minutes–hours,
/// OS-discretionary). Haven uses it to supplement the Significant-Location-
/// Change path, ensuring the receive-only sweep runs even when the device
/// does not move significantly.
///
/// `BGProcessingTask` is a second, independent launch source with the same
/// handler: iOS runs it only while the device is idle, and an Apple DTS
/// engineer has said on the developer forums (thread 793189) that one can
/// still run after the user force-quit the app, where a refresh task never
/// does. Undocumented, so a bonus, never a promise. Either launch restarts
/// significant-change monitoring in `didFinishLaunching`, which is what makes
/// it a location launch (D4); this class adds no resume path of its own.
///
/// The processing task exists only to relaunch Haven so sharing can resume,
/// which needs the user's explicit resume consent
/// (`HavenBackgroundSessionHandler.resumeConsented()`): it is requested only
/// under that consent, cancelled at the next arm once the consent is gone, and
/// a processing launch without it completes at once, running nothing.
///
/// ## Registration contract (Apple requirement)
///
/// `BGTaskScheduler.register(forTaskWithIdentifier:)` MUST be called before
/// `didFinishLaunchingWithOptions` returns — Apple's contract. Therefore
/// `registerBGTask()` is called unconditionally from AppDelegate regardless of
/// the enable predicate (harmless on Simulator and flag-OFF builds).
///
/// Both identifiers, `app.haven.catchup` and `app.haven.resume`, must also
/// appear in `Info.plist → BGTaskSchedulerPermittedIdentifiers`, and
/// `UIBackgroundModes` must name `fetch` and `processing`. A mismatch causes a
/// crash on device (the task is registered but iOS cannot find the identifier).
///
/// ## LIVE since M7-E (gated per call)
///
/// `scheduleNextCatchup()` submits what `requestedIdentifiers` returns: nothing
/// unless BOTH
///   1. The user has enabled background sharing (`haven.background_sharing`
///      in UserDefaults/SharedPreferences), AND
///   2. `backgroundCatchupEnabled` is mirrored as true in UserDefaults
///      (`flutter.background_catchup_enabled`);
/// then the refresh request, and the processing request only while
/// `resumeConsented()` holds.
///
/// Since M7-E, Dart writes `true` to `flutter.background_catchup_enabled` at
/// startup, so tasks are submitted once the user enables background sharing.
/// A rolled-back build rewrites `false` on its first launch, re-inerting this
/// path with no Swift change. Scheduling is (re-)attempted at launch and on
/// every `sceneDidEnterBackground` (SceneDelegate → AppDelegate, A3 — closes
/// the launch-arm-before-mirror-write lag).
///
/// In the Simulator, `BGTaskScheduler.submit()` returns `notPermitted` — this
/// is swallowed silently so CI (e2e-ios) does not fail.
///
/// ## Strong channel capture
///
/// The `FlutterMethodChannel` is held as a strong stored property. There is
/// NO `[weak channel]` capture in any completion-handler closure — the
/// reverted draft's weak captures allowed the channel to deallocate before
/// use, silently killing both wake paths.
///
/// ## Main()-race mitigation
///
/// A BGTask fires after the app is relaunched by the OS; the Dart
/// engine starts asynchronously from `main()`. The handler always calls
/// `setTaskCompleted(success:)` in the expiration handler so the task is
/// never left dangling. If the Dart handler is not yet registered, the reply
/// is `FlutterMethodNotImplemented`; the handler simply marks the task
/// completed and schedules the next BGTask so the window is retried.
///
/// ## On-device validation required (cannot be asserted in flutter test)
///
///   - BGTask fires after ~15+ min (OS-discretionary).
///   - Channel call reaches Dart handler.
///   - No task is submitted when either flag is false (privacy inert).
///   - No processing task is pending or run without resume consent.
///   - Simulator submit() error is swallowed (CI safe).
final class HavenBGTaskHandler: NSObject {
  /// The BGTaskScheduler identifier. Must match
  /// `Info.plist → BGTaskSchedulerPermittedIdentifiers → app.haven.catchup`.
  static let taskIdentifier = "app.haven.catchup"

  /// The `BGProcessingTask` identifier. Must match
  /// `Info.plist → BGTaskSchedulerPermittedIdentifiers → app.haven.resume`.
  static let processingTaskIdentifier = "app.haven.resume"

  /// The MethodChannel name. Shared with HavenSLCHandler (same Dart handler).
  static let channelName = "haven.app/ios_background_catchup"

  /// The teardown channel for `cancelAllBGTasks` calls from Dart.
  ///
  /// Dedicated to BGTask — must NOT be shared with HavenSLCHandler. iOS keeps
  /// only one method-call handler per channel name, so a shared name would let
  /// one handler's registration silently overwrite the other's.
  static let teardownChannelName = "haven.app/ios_bgtask_teardown"

  /// UserDefaults key written by SharedPreferences for the background-sharing
  /// toggle. SharedPreferences stores bool values under the `flutter.` prefix.
  private static let kBgSharingKey = "flutter.haven.background_sharing"

  /// UserDefaults key written by Dart at startup to mirror the compile-time
  /// `backgroundCatchupEnabled` constant.
  private static let kBgCatchupEnabledKey = "flutter.background_catchup_enabled"

  /// Earliest start of either task, from its submission.
  ///
  /// The OS enforces its own minimum (typically ~15 min for BGAppRefreshTask);
  /// this constant is a lower bound hint — the OS may delay longer. Every
  /// backgrounding of a running process resubmits (replacing the pending
  /// request), so the date only binds once no process is left, which is when
  /// a launch is wanted.
  private static let minimumFetchInterval: TimeInterval = 15 * 60 // 15 min

  /// Strong reference to the catch-up trigger channel. Must NOT be weak.
  private var channel: FlutterMethodChannel?

  /// Told when a task expires. Weak: `AppDelegate` retains both handlers for
  /// the app's lifetime.
  weak var sessionHandler: HavenBackgroundSessionHandler?

  // MARK: - Registration (unconditional — Apple contract)

  /// Registers the one BGTask handler with `BGTaskScheduler`, once per
  /// identifier (Apple kills the app on a second registration of one).
  ///
  /// MUST be called before `didFinishLaunchingWithOptions` returns (Apple
  /// contract), and every permitted identifier needs a handler. Called
  /// unconditionally — registration is harmless when the task is never
  /// submitted (flag-OFF builds, Simulator).
  ///
  /// The `launchHandler` reschedules first (so the floor persists even if the
  /// handler is killed early), runs the Dart catch-up, then calls
  /// `setTaskCompleted`. It runs on the main queue: it invokes a Flutter
  /// channel, which must be called on the platform thread, and a `nil` queue
  /// would run it on a background one.
  func registerBGTask() {
    for identifier in [Self.taskIdentifier, Self.processingTaskIdentifier] {
      BGTaskScheduler.shared.register(
        forTaskWithIdentifier: identifier,
        using: .main
      ) { [weak self] task in
        guard let self = self else {
          task.setTaskCompleted(success: false)
          return
        }
        self.handleBGTask(task)
      }
    }
  }

  // MARK: - Channel registration

  /// Registers the MethodChannel and the teardown channel.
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

    // Teardown channel: Dart calls "cancelAllBGTasks" when the user disables
    // background sharing, wired in disableBackgroundScheduling().
    let teardownChannel = FlutterMethodChannel(
      name: Self.teardownChannelName,
      binaryMessenger: messenger
    )
    teardownChannel.setMethodCallHandler { [weak self] call, result in
      guard let self = self else {
        result(FlutterError(code: "unavailable", message: "BGTask handler deallocated", details: nil))
        return
      }
      switch call.method {
      case "cancelAllBGTasks":
        BGTaskScheduler.shared.cancelAllTaskRequests()
        result(nil)
      default:
        result(FlutterMethodNotImplemented)
      }
    }
  }

  // MARK: - Enable predicate

  /// Returns true only when BOTH flags are true in UserDefaults.
  ///
  /// Re-read at every call site (never cached), so a Dart-side opt-out or a
  /// rollback build's `false` mirror takes effect on the next wake/arm.
  private func isEnabled() -> Bool {
    let defaults = UserDefaults.standard
    let bgSharing = defaults.bool(forKey: Self.kBgSharingKey)
    let catchupEnabled = defaults.bool(forKey: Self.kBgCatchupEnabledKey)
    return bgSharing && catchupEnabled
  }

  // MARK: - Scheduling

  /// The requests `scheduleNextCatchup()` submits: none unless the enable
  /// predicate holds, then the refresh floor, and the processing request only
  /// under the user's resume consent, since resuming sharing is all it is for.
  /// `@objc`: RunnerTests drives it through the runtime.
  @objc(requestedIdentifiersEnabled:resumeConsented:)
  static func requestedIdentifiers(enabled: Bool, resumeConsented: Bool) -> [String] {
    guard enabled else { return [] }
    return resumeConsented ? [taskIdentifier, processingTaskIdentifier] : [taskIdentifier]
  }

  private static func makeRequest(for identifier: String) -> BGTaskRequest {
    guard identifier == processingTaskIdentifier else {
      return BGAppRefreshTaskRequest(identifier: identifier)
    }
    let processing = BGProcessingTaskRequest(identifier: identifier)
    // The launch exists to resume sharing, which publishes: a run with no
    // network would only spend the idle window.
    processing.requiresNetworkConnectivity = true
    // An idle phone left unplugged is the one Haven may have been closed on
    // longest; requiring power would skip exactly that night.
    processing.requiresExternalPower = false
    return processing
  }

  /// Submits what `requestedIdentifiers` returns for the current predicate
  /// and consent, and cancels a pending processing request it does not
  /// return, so a consent withdrawn since the last arm takes back the
  /// relaunch it allowed.
  ///
  /// Safe to call multiple times — `BGTaskScheduler.submit` with the same
  /// identifier replaces any pending request.
  ///
  /// In the Simulator `submit()` throws `BGTaskScheduler.Error.notPermitted`;
  /// this is swallowed so CI (e2e-ios) does not fail.
  func scheduleNextCatchup() {
    let identifiers = Self.requestedIdentifiers(
      enabled: isEnabled(),
      resumeConsented: HavenBackgroundSessionHandler.resumeConsented()
    )
    if !identifiers.contains(Self.processingTaskIdentifier) {
      BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: Self.processingTaskIdentifier)
    }

    for identifier in identifiers {
      let request = Self.makeRequest(for: identifier)
      request.earliestBeginDate = Date(timeIntervalSinceNow: Self.minimumFetchInterval)
      do {
        try BGTaskScheduler.shared.submit(request)
        debugLog("BGTask scheduled")
      } catch {
        // BGTaskScheduler.Error.notPermitted in Simulator — swallow silently.
        // Other errors (e.g. taskNotPermittedInBackground) are also swallowed
        // so a scheduling failure never propagates to the caller, and one
        // request's failure never stops the other's submission.
        debugLog("BGTask submit error: \(type(of: error))")
      }
    }
  }

  // MARK: - Task handler

  /// Handles an incoming `BGAppRefreshTask` or `BGProcessingTask`.
  ///
  /// Order:
  ///   1. Reschedule the next task first so the floor persists even if the
  ///      handler is killed by the OS before completion.
  ///   2. Set the expiration handler so `setTaskCompleted` is always called.
  ///   3. Re-check the enable predicate (C2 durable-intent re-check), and for
  ///      a processing launch the resume consent it was requested under.
  ///   4. Record the start for the diagnostic report.
  ///   5. Trigger Dart catch-up via MethodChannel.
  ///   6. Call `setTaskCompleted(success:)`.
  ///
  /// `@objc`: RunnerTests drives it through the runtime.
  @objc(handleBGTask:)
  private func handleBGTask(_ task: BGTask) {
    // 1. Reschedule first so the floor persists.
    scheduleNextCatchup()

    // 2. Expiration handler — always marks the task completed so iOS doesn't
    //    penalise Haven for leaving a task unfinished.
    task.expirationHandler = { [weak self, weak task] in
      // Dart first: the process may be suspended once the task has ended. A
      // channel call belongs on the main thread, and BGTaskScheduler documents
      // none for this handler; off it the call is only queued, because the end
      // must wait for nothing.
      if Thread.isMainThread {
        self?.sessionHandler?.notifyBackgroundWindowEnded()
      } else {
        DispatchQueue.main.async { self?.sessionHandler?.notifyBackgroundWindowEnded() }
      }
      task?.setTaskCompleted(success: false)
    }

    // 3. Durable-intent re-check (C2).
    guard isEnabled() else {
      task.setTaskCompleted(success: true)
      return
    }
    // A processing request pending from before the consent was withdrawn
    // still launches once; it may only resume what the user agreed to.
    guard !(task is BGProcessingTask) || HavenBackgroundSessionHandler.resumeConsented() else {
      task.setTaskCompleted(success: true)
      return
    }

    // 4. Record the start (`record` keeps it only under the current consent).
    HavenBackgroundStarts.record(task is BGProcessingTask ? "processing" : "refresh")

    // 5. Trigger Dart catch-up.
    guard let channel = self.channel else {
      task.setTaskCompleted(success: false)
      return
    }

    channel.invokeMethod("runCatchup", arguments: nil) { [weak task] result in
      if let flutterError = result as? FlutterError {
        // Dart threw — log type only.
        #if DEBUG
        os_log("Dart error: %{public}@", log: HAVEN_BGTASK_LOG, flutterError.code)
        #endif
        task?.setTaskCompleted(success: false)
      } else {
        // Success or FlutterMethodNotImplemented (Dart not ready).
        // Both are treated as "completed" so the floor is not penalised.
        task?.setTaskCompleted(success: true)
      }
    }
  }

  // MARK: - Logging


  private func debugLog(_ message: String) {
    #if DEBUG
    os_log("%{public}@", log: HAVEN_BGTASK_LOG, message)
    #endif
  }
}
