import CoreLocation
import Flutter
import UIKit
import XCTest

// Hosted in the app under test (TEST_HOST = Runner), which the OS launches
// like a user's tap: these read the live scene, window and engine, not a mock
// of them. CI runs the bundle against a Debug build; with no @testable import
// it can also run against a Release one, so AppDelegate's members are reached
// through the Objective-C runtime instead.
final class RunnerTests: XCTestCase {

  /// The one scene, once UIKit has brought it to the front: a scene-based app
  /// launches in the background, so it can still be on its way when a test
  /// starts.
  private func activeScene() throws -> UIWindowScene {
    let active = NSPredicate { _, _ in
      UIApplication.shared.connectedScenes.contains { $0.activationState == .foregroundActive }
    }
    wait(for: [XCTNSPredicateExpectation(predicate: active, object: nil)], timeout: 60)
    let scenes = UIApplication.shared.connectedScenes
    XCTAssertEqual(scenes.count, 1)
    return try XCTUnwrap(scenes.first as? UIWindowScene)
  }

  private func sceneDelegate(of scene: UIWindowScene) throws -> UIWindowSceneDelegate {
    try XCTUnwrap(scene.delegate as? UIWindowSceneDelegate)
  }

  private func sceneWindow(of scene: UIWindowScene) throws -> UIWindow {
    try XCTUnwrap(try sceneDelegate(of: scene).window ?? nil)
  }

  /// A missing key would raise rather than fail, so it is asked about first.
  private func appDelegateValue<T>(_ key: String, as type: T.Type) throws -> T {
    let app = try XCTUnwrap(UIApplication.shared.delegate as? NSObject)
    let value = app.responds(to: NSSelectorFromString(key)) ? app.value(forKey: key) : nil
    return try XCTUnwrap(value as? T, "AppDelegate exposes no \(key) of type \(T.self)")
  }

  /// UIKit built the scene from the manifest's delegate, and its window shows
  /// the controller AppDelegate keeps on the engine it ran and registered
  /// every plugin on: a controller built per scene, or one that started an
  /// engine of its own (a storyboard's, a second main()), fails here.
  func testTheSceneShowsTheKeptControllerOnTheOneEngine() throws {
    let scene = try activeScene()
    let delegate = try XCTUnwrap(scene.delegate as? NSObject)
    XCTAssertEqual(NSStringFromClass(type(of: delegate)), "Runner.SceneDelegate")

    let window = try sceneWindow(of: scene)
    let controller = try XCTUnwrap(window.rootViewController as? FlutterViewController)
    let kept = try appDelegateValue("flutterViewController", as: FlutterViewController.self)
    let engine = try appDelegateValue("flutterEngine", as: FlutterEngine.self)
    XCTAssertTrue(controller === kept)
    XCTAssertTrue(controller.engine === engine)
    XCTAssertTrue(engine.viewController === controller)
    XCTAssertTrue(engine.hasPlugin("HavenQrScanner"))
  }

  /// The engine started while the app was still in the background, where its
  /// GPU starts disabled; a frame on screen proves the foreground re-enabled
  /// it. The launch gate's UI test cannot see this: it reads semantics, which
  /// do not need a frame.
  func testTheSceneRendersAFlutterFrame() throws {
    let window = try sceneWindow(of: try activeScene())
    let controller = try XCTUnwrap(window.rootViewController as? FlutterViewController)
    // Created before the read, so a frame landing between the two is seen.
    let rendered = XCTKVOExpectation(
      keyPath: "displayingFlutterUI", object: controller, expectedValue: true)
    if !controller.isDisplayingFlutterUI {
      wait(for: [rendered], timeout: 60)
    }
    XCTAssertTrue(controller.isDisplayingFlutterUI)
  }

  /// The app-switcher blur covers the scene's whole window from resign until
  /// active again, is gone afterwards, and comes back on the next resign. The
  /// one put on when the scene connected is gone once it is active.
  func testPrivacyBlurCoversTheWindowWhileInactive() throws {
    let scene = try activeScene()
    let delegate = try sceneDelegate(of: scene)
    let window = try sceneWindow(of: scene)
    XCTAssertFalse(window.subviews.contains { $0 is UIVisualEffectView })

    delegate.sceneWillResignActive?(scene)
    let blur = try XCTUnwrap(window.subviews.last as? UIVisualEffectView)
    XCTAssertEqual(blur.frame, window.bounds)
    XCTAssertTrue(blur.effect is UIBlurEffect)
    XCTAssertEqual(blur.alpha, 1)
    XCTAssertFalse(blur.isHidden)

    delegate.sceneDidBecomeActive?(scene)
    XCTAssertFalse(window.subviews.contains { $0 is UIVisualEffectView })

    delegate.sceneWillResignActive?(scene)
    XCTAssertTrue(window.subviews.last is UIVisualEffectView)
    delegate.sceneDidBecomeActive?(scene)
    XCTAssertFalse(window.subviews.contains { $0 is UIVisualEffectView })
  }

  /// A location event reaching a process whose scene has come to the front is
  /// not a location launch: only a process no one has opened may start
  /// sharing from the background (OD-R1).
  func testALocationEventAfterTheForegroundIsNoLocationLaunch() throws {
    _ = try activeScene()
    let app = try XCTUnwrap(UIApplication.shared.delegate as? NSObject)
    let note = NSSelectorFromString("noteLocationLaunch")
    XCTAssertTrue(app.responds(to: note))
    XCTAssertFalse(try appDelegateValue("isLocationLaunch", as: Bool.self))

    _ = app.perform(note)

    XCTAssertFalse(try appDelegateValue("isLocationLaunch", as: Bool.self))
  }

  /// The launch rule apart from the process (D4): only the first location
  /// event before any scene came to the front is a location launch. The test
  /// above cannot reach the positive half, because its process was opened.
  func testOnlyTheFirstLocationEventBeforeAnyForegroundIsALocationLaunch() throws {
    let app = try type(of: XCTUnwrap(UIApplication.shared.delegate as? NSObject))
    let rule = NSSelectorFromString("startsLocationLaunchWithForegroundSeen:noted:")
    let method = try XCTUnwrap(class_getClassMethod(app, rule))
    typealias Rule = @convention(c) (AnyObject, Selector, ObjCBool, ObjCBool) -> ObjCBool
    let call = unsafeBitCast(method_getImplementation(method), to: Rule.self)
    func starts(foregroundSeen: Bool, noted: Bool) -> Bool {
      call(app as AnyObject, rule, ObjCBool(foregroundSeen), ObjCBool(noted)).boolValue
    }

    XCTAssertTrue(starts(foregroundSeen: false, noted: false))
    XCTAssertFalse(starts(foregroundSeen: false, noted: true))
    XCTAssertFalse(starts(foregroundSeen: true, noted: false))
    XCTAssertFalse(starts(foregroundSeen: true, noted: true))
  }

  /// The manifest that makes UIKit deliver scene events at all, naming
  /// Haven's delegate, with no storyboard that would build a second engine.
  func testSceneManifestNamesHavenSceneDelegateAndNoStoryboard() throws {
    let info = try XCTUnwrap(Bundle.main.infoDictionary)
    XCTAssertNil(info["UIMainStoryboardFile"])
    let manifest = try XCTUnwrap(info["UIApplicationSceneManifest"] as? [String: Any])
    XCTAssertEqual(manifest["UIApplicationSupportsMultipleScenes"] as? Bool, false)
    let configurations = try XCTUnwrap(manifest["UISceneConfigurations"] as? [String: Any])
    let roles = try XCTUnwrap(
      configurations["UIWindowSceneSessionRoleApplication"] as? [[String: Any]])
    XCTAssertEqual(roles.count, 1)
    XCTAssertEqual(roles[0]["UISceneClassName"] as? String, "UIWindowScene")
    XCTAssertEqual(roles[0]["UISceneDelegateClassName"] as? String, "Runner.SceneDelegate")
    XCTAssertNil(roles[0]["UISceneStoryboardFile"])
  }

  // MARK: - Background launch sources and their diagnostics

  /// The keys `HavenBackgroundSessionHandler.resumeConsented()` reads, and
  /// the store's own: the tests below write them in the live app, so each
  /// puts them back as it found them.
  private static let consentKeys = [
    "flutter.haven.background_sharing",
    "flutter.haven.location.disclosure_accepted",
    "flutter.haven.location.disclosure_background_accepted",
    "flutter.haven.location.disclosure_background_version",
  ]
  private static let startKeys = ["location", "refresh", "processing"].map {
    "haven.background_start.\($0)"
  }

  private struct DefaultsSnapshot {
    let values: [String: Any?]

    init(_ keys: [String]) {
      values = Dictionary(uniqueKeysWithValues: keys.map { ($0, UserDefaults.standard.object(forKey: $0)) })
    }

    func restore() {
      for (key, value) in values {
        if let value = value {
          UserDefaults.standard.set(value, forKey: key)
        } else {
          UserDefaults.standard.removeObject(forKey: key)
        }
      }
    }
  }

  private func setResumeConsent(disclosureVersion: Int) {
    let defaults = UserDefaults.standard
    defaults.set(true, forKey: "flutter.haven.background_sharing")
    defaults.set(true, forKey: "flutter.haven.location.disclosure_accepted")
    defaults.set(true, forKey: "flutter.haven.location.disclosure_background_accepted")
    defaults.set(disclosureVersion, forKey: "flutter.haven.location.disclosure_background_version")
  }

  private func backgroundStarts() throws -> NSObject.Type {
    try XCTUnwrap(NSClassFromString("HavenBackgroundStarts") as? NSObject.Type)
  }

  /// What the `backgroundStarts` channel method answers.
  private func startAges() throws -> [String: Any] {
    let ages = try backgroundStarts().perform(NSSelectorFromString("ages"))?.takeUnretainedValue()
    return try XCTUnwrap(ages as? [String: Any])
  }

  /// A start is kept only while the current consent would let it resume
  /// sharing — the toggle, both disclosures, the background one at version 3
  /// — and the opt-out's clear forgets every kind. What is answered for a
  /// kind is an age in whole seconds, or null when none is kept.
  func testABackgroundStartIsKeptOnlyUnderTheCurrentConsentAndClearedAtOptOut() throws {
    let snapshot = DefaultsSnapshot(Self.consentKeys + Self.startKeys)
    defer { snapshot.restore() }
    let starts = try backgroundStarts()
    let record = NSSelectorFromString("record:")
    _ = starts.perform(NSSelectorFromString("clear"))

    UserDefaults.standard.removeObject(forKey: "flutter.haven.background_sharing")
    _ = starts.perform(record, with: "refresh")
    XCTAssertTrue(try startAges()["refresh"] is NSNull)

    setResumeConsent(disclosureVersion: 2)
    _ = starts.perform(record, with: "processing")
    XCTAssertTrue(try startAges()["processing"] is NSNull)

    setResumeConsent(disclosureVersion: 3)
    _ = starts.perform(record, with: "refresh")
    let ages = try startAges()
    XCTAssertEqual(Set(ages.keys), ["location", "refresh", "processing"])
    let refresh = try XCTUnwrap(ages["refresh"] as? Int)
    XCTAssertGreaterThanOrEqual(refresh, 0)
    XCTAssertTrue(ages["location"] is NSNull)
    XCTAssertTrue(ages["processing"] is NSNull)

    _ = starts.perform(record, with: "location")
    _ = starts.perform(record, with: "processing")
    _ = starts.perform(NSSelectorFromString("clear"))
    for (kind, age) in try startAges() {
      XCTAssertTrue(age is NSNull, "\(kind) survived the clear")
    }
  }

  /// The age is measured on the wall clock the record was taken on: one
  /// taken two minutes ago reads at least 120 s, and one the clock has since
  /// been set back past reads 0, never a negative age.
  func testABackgroundStartAgeIsWholeSecondsAndNeverNegative() throws {
    let snapshot = DefaultsSnapshot(Self.startKeys)
    defer { snapshot.restore() }
    let now = Date().timeIntervalSince1970
    UserDefaults.standard.set(now - 120, forKey: "haven.background_start.refresh")
    UserDefaults.standard.set(now + 3_600, forKey: "haven.background_start.location")

    let ages = try startAges()
    XCTAssertGreaterThanOrEqual(try XCTUnwrap(ages["refresh"] as? Int), 120)
    XCTAssertEqual(try XCTUnwrap(ages["location"] as? Int), 0)
  }

  /// The `devicePolicy` channel method answers the two settings exactly as
  /// the device reports them: Low Power Mode as a boolean, and Background App
  /// Refresh as one of its three names.
  func testDevicePolicyReportsBackgroundAppRefreshAndLowPowerMode() throws {
    let handler = try XCTUnwrap(
      NSClassFromString("Runner.HavenBackgroundSessionHandler") as? NSObject.Type)
    let raw = handler.perform(NSSelectorFromString("devicePolicy"))?.takeUnretainedValue()
    let policy = try XCTUnwrap(raw as? [String: Any])
    XCTAssertEqual(Set(policy.keys), ["backgroundRefresh", "lowPowerMode"])

    let lowPower = try XCTUnwrap(policy["lowPowerMode"] as? NSNumber)
    XCTAssertEqual(CFGetTypeID(lowPower), CFBooleanGetTypeID())
    XCTAssertEqual(lowPower.boolValue, ProcessInfo.processInfo.isLowPowerModeEnabled)

    let expected: String
    switch UIApplication.shared.backgroundRefreshStatus {
    case .available: expected = "available"
    case .denied: expected = "denied"
    case .restricted: expected = "restricted"
    @unknown default: return XCTFail("a Background App Refresh status this test cannot name")
    }
    XCTAssertEqual(policy["backgroundRefresh"] as? String, expected)
  }

  /// Both BGTask identifiers are permitted, and the modes they need are
  /// declared: an identifier registered but not permitted crashes the launch
  /// on a device, and a task without its mode never runs.
  func testBothBGTaskIdentifiersAndTheirBackgroundModesAreDeclared() throws {
    let info = try XCTUnwrap(Bundle.main.infoDictionary)
    let identifiers = try XCTUnwrap(info["BGTaskSchedulerPermittedIdentifiers"] as? [String])
    XCTAssertEqual(Set(identifiers), ["app.haven.catchup", "app.haven.resume"])
    let modes = Set(try XCTUnwrap(info["UIBackgroundModes"] as? [String]))
    XCTAssertTrue(modes.isSuperset(of: ["location", "fetch", "processing"]))
  }

  /// What the BGTask arm requests: nothing without background sharing, the
  /// refresh floor with it, and the processing task, which exists only to
  /// relaunch Haven so sharing can resume, only under the resume consent.
  func testTheProcessingTaskIsRequestedOnlyUnderTheResumeConsent() throws {
    let handler = try XCTUnwrap(NSClassFromString("Runner.HavenBGTaskHandler"))
    let rule = NSSelectorFromString("requestedIdentifiersEnabled:resumeConsented:")
    let method = try XCTUnwrap(class_getClassMethod(handler, rule))
    typealias Rule = @convention(c) (AnyObject, Selector, ObjCBool, ObjCBool) -> NSArray
    let call = unsafeBitCast(method_getImplementation(method), to: Rule.self)
    func requested(enabled: Bool, resumeConsented: Bool) throws -> [String] {
      let identifiers = call(handler as AnyObject, rule, ObjCBool(enabled), ObjCBool(resumeConsented))
      return try XCTUnwrap(identifiers as? [String])
    }

    XCTAssertEqual(try requested(enabled: false, resumeConsented: false), [])
    XCTAssertEqual(try requested(enabled: false, resumeConsented: true), [])
    XCTAssertEqual(try requested(enabled: true, resumeConsented: false), ["app.haven.catchup"])
    XCTAssertEqual(
      try requested(enabled: true, resumeConsented: true), ["app.haven.catchup", "app.haven.resume"])
  }

  /// CoreLocation reaches each relaunch delivery through its Objective-C
  /// selector, so a delegate method whose Swift name drifts from the
  /// protocol's compiles and is never called: the visit, the region exit and
  /// the significant change must each answer.
  func testTheSLCHandlerAnswersEveryRelaunchDelivery() throws {
    let handler = try XCTUnwrap(NSClassFromString("Runner.HavenSLCHandler") as? NSObject.Type)
    for selector in [
      "locationManager:didUpdateLocations:",
      "locationManager:didExitRegion:",
      "locationManager:didVisit:",
    ] {
      XCTAssertTrue(handler.instancesRespond(to: NSSelectorFromString(selector)), selector)
    }
  }

  // MARK: - Background sends: the permission, and the calls that end it

  /// One Objective-C method replaced for the length of a test, so the live
  /// handlers are driven through what the system does to them: a test can
  /// neither hold Always nor make iOS expire a background task.
  private final class MethodStub {
    private let method: Method
    private let original: IMP

    init(_ type: AnyClass, _ selector: Selector, _ block: (IMP) -> AnyObject) throws {
      method = try XCTUnwrap(class_getInstanceMethod(type, selector))
      original = method_getImplementation(method)
      method_setImplementation(method, imp_implementationWithBlock(block(original)))
    }

    func restore() {
      method_setImplementation(method, original)
    }
  }

  private var stubs: [MethodStub] = []

  override func tearDown() {
    stubs.reversed().forEach { $0.restore() }
    stubs = []
    super.tearDown()
  }

  /// What every `CLLocationManager` answers while stubbed.
  private var authorization = CLAuthorizationStatus.notDetermined

  private func stubAuthorization() throws {
    let status = NSSelectorFromString("authorizationStatus")
    stubs.append(try MethodStub(CLLocationManager.self, status) { _ in
      let answer: @convention(block) (AnyObject) -> Int32 = { [unowned self] _ in
        self.authorization.rawValue
      }
      return unsafeBitCast(answer, to: AnyObject.self)
    })
  }

  /// In order: the two calls to Dart, and the end of a background task.
  private var events: [String] = []

  /// The expiration handler a stubbed background task was begun with.
  private var expireWindow: (@convention(block) () -> Void)?

  private func stubCallsToDart() throws {
    typealias Invoke = @convention(c) (AnyObject, Selector, NSString, AnyObject?) -> Void
    let invoke = NSSelectorFromString("invokeMethod:arguments:")
    stubs.append(try MethodStub(FlutterMethodChannel.self, invoke) { original in
      let forward = unsafeBitCast(original, to: Invoke.self)
      let call: @convention(block) (AnyObject, NSString, AnyObject?) -> Void = {
        [unowned self] channel, name, arguments in
        guard name == "backgroundWindowEnded" || name == "alwaysLost" else {
          forward(channel, invoke, name, arguments)
          return
        }
        XCTAssertTrue(Thread.isMainThread)
        XCTAssertNil(arguments)
        self.events.append(name as String)
      }
      return unsafeBitCast(call, to: AnyObject.self)
    })
  }

  /// Hands Haven's own background tasks to the test, and leaves the engine's.
  private func stubBackgroundTasks() throws {
    let stubbedTask: UInt = 4_242
    typealias Begin = @convention(c) (
      AnyObject, Selector, NSString?, (@convention(block) () -> Void)?
    ) -> UInt
    let begin = NSSelectorFromString("beginBackgroundTaskWithName:expirationHandler:")
    stubs.append(try MethodStub(UIApplication.self, begin) { original in
      let forward = unsafeBitCast(original, to: Begin.self)
      let call: @convention(block) (AnyObject, NSString?, (@convention(block) () -> Void)?) -> UInt = {
        [unowned self] app, name, expire in
        guard name?.hasPrefix("haven.") == true else { return forward(app, begin, name, expire) }
        self.expireWindow = expire
        return stubbedTask
      }
      return unsafeBitCast(call, to: AnyObject.self)
    })
    typealias End = @convention(c) (AnyObject, Selector, UInt) -> Void
    let end = NSSelectorFromString("endBackgroundTask:")
    stubs.append(try MethodStub(UIApplication.self, end) { original in
      let forward = unsafeBitCast(original, to: End.self)
      let call: @convention(block) (AnyObject, UInt) -> Void = { [unowned self] app, task in
        guard task == stubbedTask else {
          forward(app, end, task)
          return
        }
        self.events.append("task ended")
      }
      return unsafeBitCast(call, to: AnyObject.self)
    })
  }

  /// The whole truth table: Always, the toggle, both disclosures and the
  /// current version of the background one. Nothing short of all five.
  func testBackgroundSendsNeedAlwaysAndTheWholeResumeConsent() throws {
    let snapshot = DefaultsSnapshot(Self.consentKeys)
    defer { snapshot.restore() }
    try stubAuthorization()
    let handler = try XCTUnwrap(NSClassFromString("Runner.HavenBackgroundSessionHandler"))
    let selector = NSSelectorFromString("backgroundSendsPermitted")
    let method = try XCTUnwrap(class_getClassMethod(handler, selector))
    typealias Read = @convention(c) (AnyObject, Selector) -> ObjCBool
    let read = unsafeBitCast(method_getImplementation(method), to: Read.self)

    let statuses: [CLAuthorizationStatus] = [
      .notDetermined, .restricted, .denied, .authorizedWhenInUse, .authorizedAlways,
    ]
    for status in statuses {
      authorization = status
      for bits in 0..<8 {
        for version in [0, 2, 3] {
          for (index, key) in Self.consentKeys.dropLast().enumerated() {
            UserDefaults.standard.set(bits & (1 << index) != 0, forKey: key)
          }
          UserDefaults.standard.set(version, forKey: Self.consentKeys[3])
          XCTAssertEqual(
            read(handler as AnyObject, selector).boolValue,
            status == .authorizedAlways && bits == 7 && version == 3,
            "status \(status.rawValue), consent \(bits), version \(version)")
        }
      }
    }
  }

  func testAnExpiringCatchupWindowTellsDartBeforeItsTaskEnds() throws {
    try stubCallsToDart()
    try stubBackgroundTasks()
    let handler = try appDelegateValue("slcHandler", as: NSObject.self)

    _ = handler.perform(NSSelectorFromString("beginCatchupWindow"))
    XCTAssertEqual(events, [])
    expireWindow?()

    XCTAssertEqual(events, ["backgroundWindowEnded", "task ended"])
  }

  func testAnExpiringLaunchWindowTellsDartBeforeItsTaskEnds() throws {
    let snapshot = DefaultsSnapshot(Self.consentKeys)
    defer { snapshot.restore() }
    try stubAuthorization()
    try stubCallsToDart()
    try stubBackgroundTasks()
    let handler = try appDelegateValue("locationStreamHandler", as: NSObject.self)

    // The window opens only in a permitted location launch.
    authorization = .authorizedAlways
    setResumeConsent(disclosureVersion: 3)
    handler.setValue(true, forKey: "launchedForLocation")
    defer { handler.setValue(false, forKey: "launchedForLocation") }
    _ = handler.perform(NSSelectorFromString("beginLaunchWindow"))
    XCTAssertEqual(events, [])
    expireWindow?()

    XCTAssertEqual(events, ["backgroundWindowEnded", "task ended"])
  }

  /// Answers what the BGTask handler sends a `BGTask`, which only the system
  /// can make.
  private final class StandInTask: NSObject {
    @objc var expirationHandler: (() -> Void)?
    var completed: ((Bool) -> Void)?

    @objc(setTaskCompletedWithSuccess:)
    func setTaskCompleted(success: Bool) {
      completed?(success)
    }
  }

  /// The expiration handler of a `StandInTask` the live handler was given.
  private func expiringBGTask() throws -> (task: StandInTask, expire: () -> Void) {
    // Off, so the run starts no catch-up: the handler is set before that.
    UserDefaults.standard.set(false, forKey: Self.consentKeys[0])
    let handler = try appDelegateValue("bgTaskHandler", as: NSObject.self)
    let task = StandInTask()
    _ = handler.perform(NSSelectorFromString("handleBGTask:"), with: task)
    return (task, try XCTUnwrap(task.expirationHandler))
  }

  func testAnExpiringBGTaskTellsDartBeforeItEnds() throws {
    let snapshot = DefaultsSnapshot(Self.consentKeys)
    defer { snapshot.restore() }
    try stubCallsToDart()
    let (task, expire) = try expiringBGTask()

    task.completed = { [unowned self] in self.events.append("task ended: \($0)") }
    expire()
    XCTAssertEqual(events, ["backgroundWindowEnded", "task ended: false"])
  }

  /// Off the main thread the task ends without waiting for it, which is held
  /// here, and the call to Dart is queued.
  func testABGTaskExpiringOffTheMainThreadEndsAtOnce() throws {
    let snapshot = DefaultsSnapshot(Self.consentKeys)
    defer { snapshot.restore() }
    try stubCallsToDart()
    let (task, expire) = try expiringBGTask()

    var success: Bool?
    let ended = DispatchSemaphore(value: 0)
    task.completed = {
      success = $0
      ended.signal()
    }
    DispatchQueue.global().async(execute: expire)
    XCTAssertEqual(ended.wait(timeout: .now() + 60), .success)
    XCTAssertEqual(success, false)
    XCTAssertEqual(events, [])

    // Behind the queued call on the same serial queue.
    let drained = expectation(description: "the main queue ran")
    DispatchQueue.main.async { drained.fulfill() }
    wait(for: [drained], timeout: 60)
    // The wait runs the main loop, where a live manager's own callback can land.
    XCTAssertEqual(events.filter { $0 != "alwaysLost" }, ["backgroundWindowEnded"])
  }

  func testAnAuthorizationChangeWithoutAlwaysTellsDart() throws {
    let snapshot = DefaultsSnapshot(Self.consentKeys)
    defer { snapshot.restore() }
    try stubAuthorization()
    try stubCallsToDart()
    // Off, so the re-arm the callback also makes holds no session.
    UserDefaults.standard.set(false, forKey: Self.consentKeys[0])
    let handler = try appDelegateValue("locationStreamHandler", as: NSObject.self)
    let changed = NSSelectorFromString("locationManagerDidChangeAuthorization:")
    let manager = CLLocationManager()

    for status in [CLAuthorizationStatus.notDetermined, .restricted, .denied, .authorizedWhenInUse] {
      events = []
      authorization = status
      _ = handler.perform(changed, with: manager)
      XCTAssertEqual(events, ["alwaysLost"], "status \(status.rawValue)")
    }

    events = []
    authorization = .authorizedAlways
    _ = handler.perform(changed, with: manager)
    XCTAssertEqual(events, [])
  }
}
