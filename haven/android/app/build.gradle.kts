import java.io.FileInputStream
import java.util.Properties

plugins {
    id("com.android.application")
    // No Kotlin plugin here: with `android.builtInKotlin=false` the Flutter
    // Gradle Plugin applies it, and an app that applies it itself is warned it
    // will stop building in a future Flutter.
    id("dev.flutter.flutter-gradle-plugin")
}

android {
    namespace = "com.oblivioustech.haven"
    // compileSdk = which API surface is visible at compile time. Newer
    // androidx libraries pulled in by Flutter plugins (e.g. androidx.datastore
    // via shared_preferences_android) require compileSdk 36, and the Android
    // toolchain treats this as backward-compatible. Runtime behaviour is
    // governed by targetSdk below, not by this value — do NOT pin this lower
    // to control FGS-type or background-start behaviour.
    compileSdk = 36
    ndkVersion = flutter.ndkVersion

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    // `BuildConfig.DEBUG` gates every native log call out of release builds
    // (scripts/ci/check_native_log_allowlist.sh); since AGP 8 the class is
    // not generated unless asked.
    buildFeatures {
        buildConfig = true
    }

    defaultConfig {
        // TODO: Specify your own unique Application ID (https://developer.android.com/studio/build/application-id.html).
        applicationId = "com.oblivioustech.haven"
        // You can update the following values to match your application needs.
        // For more information, see: https://flutter.dev/to/review-gradle-config.
        minSdk = flutter.minSdkVersion   // 24 (Android 7.0) since Flutter 3.50 — do not lower
        // targetSdk pins the runtime behaviour the app opts into. Keep at 35
        // (Android 15) so SDK upgrades never silently change FGS-type
        // enforcement or background-start behaviour. Bumping requires a
        // deliberate review of those Android behaviour changes.
        targetSdk = 35
        versionCode = flutter.versionCode
        versionName = flutter.versionName
    }

    // Load signing config from key.properties if available (for release builds).
    // For local development, falls back to debug signing.
    // CI builds should provide key.properties via secrets.
    val keyPropertiesFile = rootProject.file("key.properties")
    val useReleaseSigningConfig = keyPropertiesFile.exists()

    if (useReleaseSigningConfig) {
        val keyProperties = Properties()
        FileInputStream(keyPropertiesFile).use { keyProperties.load(it) }

        signingConfigs {
            create("release") {
                storeFile = file(keyProperties.getProperty("storeFile"))
                storePassword = keyProperties.getProperty("storePassword")
                keyAlias = keyProperties.getProperty("keyAlias")
                keyPassword = keyProperties.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        release {
            signingConfig = if (useReleaseSigningConfig) {
                signingConfigs.getByName("release")
            } else {
                // Fallback to debug signing for local development
                signingConfigs.getByName("debug")
            }
        }
    }
}

// The Android 13 framework Robolectric runs ResumeWatchdogArmTest.kt on (its
// @Config sdk), resolved by Gradle so that the deps job's havenResolveAll puts
// it in the run's offline set; Robolectric would otherwise fetch it from Maven
// Central itself, at test time, past Gradle's offline mode.
val robolectricAndroidAll: Configuration by configurations.creating {
    isCanBeConsumed = false
    isTransitive = false
}

dependencies {
    // Workaround for https://github.com/flutter/flutter/issues/56591
    // The integration_test plugin is registered in GeneratedPluginRegistrant
    // even though it's a dev dependency, causing release builds to fail.
    // compileOnly makes the class available at compile time without shipping it.
    compileOnly(project(":integration_test"))
    // uCrop 2.2.11 (image_cropper's crop editor, from JitPack) publishes a POM
    // with no dependencies, so the classes its activity loads reach the APK
    // only through other plugins' graphs; one dropping them is a crash when
    // the editor opens. Declared at no lower than the versions uCrop 2.2.11
    // is built against. Not okhttp: uCrop needs it only for remote URIs,
    // Haven hands it a local file, and a second network stack is a privacy
    // surface.
    implementation("androidx.appcompat:appcompat:1.8.0")
    implementation("androidx.transition:transition:1.7.2")
    implementation("androidx.exifinterface:exifinterface:1.4.1")
    // The QR scanner (QrScanner.kt): CameraX for the preview and frames, and
    // zxing-cpp's own Android build to decode them on the device. Replaces
    // mobile_scanner, whose ML Kit decoder brought Google Play services and
    // Firebase into the APK (scripts/ci/check_no_google_services.sh).
    implementation("androidx.camera:camera-camera2:1.7.0")
    implementation("androidx.camera:camera-lifecycle:1.7.0")
    implementation("androidx.camera:camera-view:1.7.0")
    implementation("io.github.zxing-cpp:android:3.1.1")
    // The resume watchdog (ResumeWatchdog.kt), a CoroutineWorker on the main
    // dispatcher, and WorkManager's configuration with CatchupStopGate.kt's
    // worker factory (HavenApplication.kt). Both libraries at the versions
    // the graph already resolves: workmanager_android 0.10.9 builds on
    // work-runtime 2.11.2, and flutter_foreground_task 11.0.3 on
    // kotlinx-coroutines-android 1.9.0.
    implementation("androidx.work:work-runtime:2.11.2")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
    // Haven declares no guava; CameraX's camera-video and media3-common bring
    // it in at 33.3.1-android, inside GHSA-xxph-c9ww-hj94 (unbounded allocation
    // on Java deserialization), fixed in 33.7.2-android, and GHSA-v5x9-67m3-7m56
    // (hash flooding), fixed in 33.8.0.
    constraints {
        implementation("com.google.guava:guava:33.8.0-android")
    }
    // JVM unit tests of the boot/update resume rule and the user's-Stop
    // verdict (BootResumeTest.kt, UserStopTest.kt), run by build-check.yml.
    // Test-only: nothing of it reaches the APK, and JUnit 4 with its one
    // dependency (hamcrest-core) carries no Google class.
    testImplementation("junit:junit:4.13.2")
    // ResumeWatchdogArmTest.kt drives a real WorkManager against Robolectric's
    // JobScheduler and SQLite. Test-only, like JUnit: no Robolectric class
    // reaches the APK. Room at the version work-runtime 2.11.2 already brings
    // the APK: WorkDatabase extends RoomDatabase, which work-runtime keeps off
    // the compile classpath.
    testImplementation("org.robolectric:robolectric:4.18.1")
    testImplementation("androidx.room:room-runtime:2.7.0")
    robolectricAndroidAll("org.robolectric:android-all-instrumented:13-robolectric-9030017-i7")
}

tasks.withType<Test>().configureEach {
    inputs.files(robolectricAndroidAll).withPropertyName("robolectricAndroidAll")
    val androidAll: FileCollection = robolectricAndroidAll
    jvmArgumentProviders.add(
        CommandLineArgumentProvider {
            listOf(
                "-Drobolectric.offline=true",
                "-Drobolectric.dependency.dir=${androidAll.singleFile.parentFile.absolutePath}",
            )
        },
    )
    // Name every test in the job log, so CI shows which ones ran, not only
    // that the task passed.
    testLogging {
        events("passed", "skipped", "failed")
    }
}

// The lock beside this file records every Maven module the release APK
// packages, the plugins' included, so the dependency audit can judge them and a
// release cannot take a version nobody committed. The Flutter engine
// (`io.flutter`, versioned by its engine stamp) is held by
// scripts/ci/flutter_pin.env instead; what it depends on is still locked. A lock
// that no longer matches what the tree resolves to afresh pins a dependency down
// without failing anything, so CI re-writes it and compares, and fails unless
// these settings are the ones Gradle applied (scripts/ci/gradle_lock.sh, which
// also updates it). Set them here and nowhere else.
dependencyLocking {
    lockMode = LockMode.STRICT
    ignoredDependencies.add("io.flutter:*")
}
configurations.matching { it.name == "releaseRuntimeClasspath" }.configureEach {
    resolutionStrategy.activateDependencyLocking()
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

flutter {
    source = "../.."
}

// ---------------------------------------------------------------------------
// Release secret hygiene — runs automatically on every *release* build.
//
//  1. checkNoCommittedSecrets : fails the build if the Stadia key (or any
//     UUID-shaped secret) is committed, or if the compile-time key-injection
//     seam in tiles.dart regresses. Pure grep over `git ls-files`.
//  2. verifyReleaseBuildPath  : fails a bare `flutter build --release` that did
//     NOT go through scripts/build_release.sh. That wrapper injects the key via
//     --dart-define-from-file AND forces --obfuscate (the flutter CLI has no
//     project default for either), then exports HAVEN_RELEASE_WRAPPER=1. So a
//     release can never ship with the placeholder key or without obfuscation.
//
// Wired in afterEvaluate because the Flutter Gradle plugin registers its
// variant tasks (preReleaseBuild) during the :app afterEvaluate. Debug/profile
// builds never trigger preReleaseBuild, so they are unaffected.
// ---------------------------------------------------------------------------
val repoRoot = rootProject.file("../..") // haven/android -> repo root (File)

val checkNoCommittedSecrets by tasks.registering(Exec::class) {
    group = "verification"
    description = "Fail the release build if a Stadia key/secret is committed."
    workingDir = repoRoot
    commandLine("bash", "scripts/ci/check_no_committed_secrets.sh")
}

val verifyReleaseBuildPath by tasks.registering {
    group = "verification"
    description = "Require release builds to go through scripts/build_release.sh."
    doFirst {
        if (System.getenv("HAVEN_RELEASE_WRAPPER") != "1") {
            throw GradleException(
                "Release builds must be produced with scripts/build_release.sh — it " +
                    "injects the Stadia API key and forces obfuscation, which a bare " +
                    "`flutter build --release` cannot. See haven/DEVELOPMENT.md. " +
                    "(To run a release build deliberately without the wrapper, set " +
                    "HAVEN_RELEASE_WRAPPER=1.)",
            )
        }
    }
}

afterEvaluate {
    tasks.matching { it.name == "preReleaseBuild" }.configureEach {
        dependsOn(checkNoCommittedSecrets, verifyReleaseBuildPath)
    }
}
