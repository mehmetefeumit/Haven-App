// scripts/ci/gradle_lock.sh's resolution: `:app:havenResolveLock` resolves
// :app's releaseRuntimeClasspath, the one locked configuration, non-leniently
// and nothing else of the composite, and that resolution fails unless the
// dependency locking Gradle applied to it is the one
// haven/android/app/build.gradle.kts declares: STRICT, only `io.flutter:*`
// ignored, the lock read from app/gradle.lockfile, locking active on the
// configuration.
//
// Re-writing the lock and comparing it cannot see these: a build file anywhere
// in the composite (a plugin's, through `rootProject.allprojects`) can widen
// the ignored set or turn STRICT off, with any Kotlin spelling and in any
// afterEvaluate, and then the lock written and the lock committed agree while
// a module is locked by neither, or a release build enforces nothing. So this
// reads the effective settings, after the resolution: Gradle finalizes the
// project's locking settings at its first locked resolution (Gradle 9.9.4,
// DefaultDependencyLockingProvider.recordUsage), so what is read here is what
// that resolution used, and nothing after it can change it.
//
// Non-lenient because a report task such as `:app:dependencies` exits 0 over a
// module it could not fetch, and `--write-locks` then writes a lock without it.
// One configuration, not havenResolveAll's whole composite, so the check needs
// the network only for what this configuration lacks.
//
// Run by scripts/ci/gradle_lock.sh, on both of its resolutions and on its
// canary; never by a lane or a release build, whose lock this has already held.

fun causeLines(t: Throwable): List<String> =
    listOfNotNull(t.message) +
        (if (t is org.gradle.internal.exceptions.MultiCauseException) t.causes else listOfNotNull(t.cause))
            .flatMap { causeLines(it) }

allprojects {
    if (gradle.parent == null && path == ":app") {
        val locking = dependencyLocking
        val expectedLockFile = file("gradle.lockfile").canonicalFile
        val projectConfigurations = configurations
        configurations.matching { it.name == "releaseRuntimeClasspath" }.configureEach {
            val strategy = resolutionStrategy
            val name = this.name
            incoming.afterResolve {
                val drift = buildList {
                    val active =
                        (strategy as org.gradle.api.internal.artifacts.configurations.ResolutionStrategyInternal)
                            .isDependencyLockingEnabled
                    if (!active) add("dependency locking is not active on it")
                    val mode = locking.lockMode.orNull
                    if (mode != LockMode.STRICT) add("lockMode is $mode, not STRICT")
                    val ignored = locking.ignoredDependencies.getOrElse(emptyList())
                    if (ignored.toSet() != setOf("io.flutter:*")) add("ignoredDependencies is $ignored, not exactly [io.flutter:*]")
                    val lockFile = locking.lockFile.orNull?.asFile?.canonicalFile
                    if (lockFile != expectedLockFile) add("the lock is read from $lockFile, not app/gradle.lockfile")
                }
                if (drift.isNotEmpty()) {
                    throw GradleException(
                        "Haven's dependency lock settings for :app '$name' are not the committed ones: " +
                            drift.joinToString("; ") +
                            ". Something in the build (any build file of the composite, a plugin's included) changed " +
                            "them; haven/android/app/build.gradle.kts's dependencyLocking block is the only place they are set.",
                    )
                }
            }
        }
        tasks.register("havenResolveLock") {
            doLast {
                val configuration = projectConfigurations.getByName("releaseRuntimeClasspath")
                try {
                    configuration.incoming.artifactView {
                        lenient(false)
                        componentFilter { it is org.gradle.api.artifacts.component.ModuleComponentIdentifier }
                    }.files.files
                } catch (e: Exception) {
                    throw GradleException(
                        "havenResolveLock: android:app project '${configuration.name}': " +
                            causeLines(e).distinct().joinToString("\n    > "),
                    )
                }
            }
        }
    }
}
