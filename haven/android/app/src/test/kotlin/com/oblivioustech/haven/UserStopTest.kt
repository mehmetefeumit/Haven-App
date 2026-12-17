package com.oblivioustech.haven

import android.app.ApplicationExitInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/**
 * The user's Stop is final (owner-directed 2026-12-11), and where Haven
 * cannot tell, it starts nothing (2026-12-12): the verdict, its latches and
 * proofs in [ResumeState], and the background catch-up's refusal. Named cases
 * only: each is a promise to the user, and each fails when it breaks.
 */
class UserStopTest {
    private val userRequested = ApplicationExitInfo.REASON_USER_REQUESTED
    private val none = StopRead(StopVerdict.NONE, latched = false)
    private val stopped = StopRead(StopVerdict.STOPPED, latched = true)
    private val unproven = StopRead(StopVerdict.UNKNOWN, latched = true)
    private val unreadable = StopRead(StopVerdict.UNKNOWN, latched = false)
    private val endedBySystem = StopRead(StopVerdict.NONE, latched = false, endedBySystem = true)

    /** A task started at 1 000 by pid 7 in boot 5, read in boot 5 on Android 14, the version installed at 500. */
    private fun verdict(
        userStopped: Boolean = false,
        stopUnproven: Boolean = false,
        sdk: Int = 34,
        startedAtMs: Long? = 1_000L,
        startPid: Int? = 7,
        startBoot: Int? = 5,
        bootNow: Int = 5,
        aliveAtShutdown: Boolean = false,
        endedBySystemBoot: Int? = null,
        knownExits: Set<String>? = emptySet(),
        exits: List<ExitRecord>? = emptyList(),
        installedAtMs: Long? = 500L,
    ) = stopVerdict(
        userStopped = userStopped,
        stopUnproven = stopUnproven,
        sdk = sdk,
        startedAtMs = startedAtMs,
        startPid = startPid,
        startBoot = startBoot,
        bootNow = bootNow,
        aliveAtShutdown = aliveAtShutdown,
        endedBySystemBoot = endedBySystemBoot,
        knownExits = knownExits,
        exits = exits,
        installedAtMs = installedAtMs,
    )

    private fun stop(pid: Int = 7, atMs: Long = 5_000L) = ExitRecord(pid, atMs, userRequested)

    private fun exit(reason: Int, pid: Int = 7, atMs: Long = 5_000L) = ExitRecord(pid, atMs, reason)

    // --- The verdict. ---

    @Test
    fun aLatchedVerdictIsReadFirstWhateverElseHolds() {
        for (sdk in listOf(24, 30, 34)) {
            assertEquals(stopped, verdict(userStopped = true, sdk = sdk, startedAtMs = null))
            assertEquals(stopped, verdict(userStopped = true, sdk = sdk, startBoot = 4, aliveAtShutdown = true))
            assertEquals(stopped, verdict(userStopped = true, stopUnproven = true, sdk = sdk))
            assertEquals(unproven, verdict(stopUnproven = true, sdk = sdk, startedAtMs = null))
            assertEquals(unproven, verdict(stopUnproven = true, sdk = sdk, startBoot = 4, aliveAtShutdown = true))
        }
    }

    @Test
    fun noRecordedTaskIsNoStop() {
        assertEquals(none, verdict(startedAtMs = null, exits = listOf(stop())))
        assertEquals(none, verdict(startedAtMs = null, startBoot = 4))
        assertEquals(none, verdict(startedAtMs = null, exits = null))
    }

    @Test
    fun aTaskFromAnEarlierBootWithoutAProofIsUnprovenOnEverySdk() {
        for (sdk in listOf(24, 29, 30, 33, 34, 36)) {
            assertEquals("sdk $sdk", unproven, verdict(sdk = sdk, startBoot = 4))
            assertEquals("sdk $sdk", unproven, verdict(sdk = sdk, startBoot = 4, exits = null))
            assertEquals(
                "sdk $sdk",
                unproven,
                verdict(sdk = sdk, startBoot = 4, exits = listOf(exit(ApplicationExitInfo.REASON_LOW_MEMORY))),
            )
            // A proof for another boot is none for this task.
            assertEquals("sdk $sdk", unproven, verdict(sdk = sdk, startBoot = 4, endedBySystemBoot = 3))
        }
    }

    @Test
    fun aTaskFromAnEarlierBootWithAProofIsNoStop() {
        for (sdk in listOf(24, 30, 33, 34)) {
            assertEquals("sdk $sdk", none, verdict(sdk = sdk, startBoot = 4, aliveAtShutdown = true))
            assertEquals("sdk $sdk", none, verdict(sdk = sdk, startBoot = 4, endedBySystemBoot = 4))
            assertEquals("sdk $sdk", none, verdict(sdk = sdk, startBoot = 4, aliveAtShutdown = true, installedAtMs = null))
        }
    }

    @Test
    fun aStopRecordThatOutlivedTheRebootIsTheUsersStop() {
        assertEquals(stopped, verdict(startBoot = 4, exits = listOf(stop())))
        assertEquals(stopped, verdict(sdk = 31, startBoot = 4, exits = listOf(stop()), installedAtMs = 2_000L))
    }

    @Test
    fun anUnreadableBootFallsBackToTheSameBootRules() {
        // Same-boot on Android 14 with no record of the task's end: no stop.
        assertEquals(none, verdict(startBoot = BOOT_UNREADABLE, bootNow = 6))
        assertEquals(none, verdict(startBoot = 4, bootNow = BOOT_UNREADABLE))
        assertEquals(none, verdict(startBoot = BOOT_UNREADABLE, bootNow = BOOT_UNREADABLE))
        // A start an older version recorded has no boot.
        assertEquals(none, verdict(startBoot = null, bootNow = 6))
        // The same-boot rules still see a Stop.
        assertEquals(stopped, verdict(startBoot = null, bootNow = 6, exits = listOf(stop())))
        assertEquals(stopped, verdict(startBoot = 4, bootNow = BOOT_UNREADABLE, exits = listOf(stop())))
    }

    @Test
    fun belowAndroid11TheSameBootIsNoStop() {
        for (sdk in listOf(24, 29)) {
            assertEquals(none, verdict(sdk = sdk))
            assertEquals(none, verdict(sdk = sdk, exits = null))
            assertEquals(none, verdict(sdk = sdk, installedAtMs = 2_000L))
        }
    }

    @Test
    fun aReadThatFailedIsUnknownAndNeverLatched() {
        for (sdk in listOf(30, 33, 34, 36)) {
            assertEquals("sdk $sdk", unreadable, verdict(sdk = sdk, exits = null))
            assertEquals("sdk $sdk", unreadable, verdict(sdk = sdk, exits = null, installedAtMs = 2_000L))
        }
    }

    @Test
    fun fromAndroid14ANewUserRequestedRecordIsTheUsersStop() {
        for (sdk in listOf(34, 35, 36)) {
            assertEquals(stopped, verdict(sdk = sdk, exits = listOf(stop())))
            // Android 14+ records an update's kill apart, so the install instant does not matter.
            assertEquals(stopped, verdict(sdk = sdk, exits = listOf(stop()), installedAtMs = 2_000L))
            assertEquals(stopped, verdict(sdk = sdk, exits = listOf(stop()), installedAtMs = null))
            // A Stop of the service before the task recorded itself: another pid.
            assertEquals(stopped, verdict(sdk = sdk, exits = listOf(stop(pid = 9))))
        }
    }

    @Test
    fun onAndroid11To13AStopOfATaskStartedSinceTheInstallIsTheUsersStop() {
        for (sdk in 30..33) {
            assertEquals(stopped, verdict(sdk = sdk, exits = listOf(stop()), installedAtMs = 500L))
            assertEquals(stopped, verdict(sdk = sdk, exits = listOf(stop()), installedAtMs = 1_000L))
        }
    }

    @Test
    fun onAndroid11To13AStopRecordOfATaskOlderThanTheInstallCannotBeToldFromTheUpdate() {
        for (sdk in 30..33) {
            assertEquals(unproven, verdict(sdk = sdk, exits = listOf(stop()), installedAtMs = 2_000L))
            assertEquals(unproven, verdict(sdk = sdk, exits = listOf(stop()), installedAtMs = null))
        }
    }

    @Test
    fun onAndroid11To13ATaskOlderThanTheInstallWithNoRecordOfItsEndIsUnproven() {
        // The update's own record may not be written yet.
        for (sdk in 30..33) {
            assertEquals(unproven, verdict(sdk = sdk, installedAtMs = 2_000L))
            assertEquals(unproven, verdict(sdk = sdk, installedAtMs = null))
            assertEquals(
                unproven,
                verdict(
                    sdk = sdk,
                    installedAtMs = 2_000L,
                    exits = listOf(exit(ApplicationExitInfo.REASON_LOW_MEMORY, pid = 9)),
                ),
            )
            // A task started since the install: no stop.
            assertEquals(none, verdict(sdk = sdk, installedAtMs = 500L))
        }
    }

    @Test
    fun onAndroid11To13ARecordOfTheTasksOwnEndForAnotherReasonIsNoStop() {
        for (sdk in 30..33) {
            assertEquals(
                endedBySystem,
                verdict(sdk = sdk, installedAtMs = 2_000L, exits = listOf(exit(ApplicationExitInfo.REASON_LOW_MEMORY))),
            )
        }
    }

    @Test
    fun fromAndroid14AMissingRecordIsNoStop() {
        for (sdk in listOf(34, 36)) {
            assertEquals(none, verdict(sdk = sdk))
            assertEquals(none, verdict(sdk = sdk, installedAtMs = 2_000L))
        }
    }

    @Test
    fun everyOtherExitReasonIsNoStopAndEndsTheTaskForTheNextBoot() {
        for (reason in listOf(
            ApplicationExitInfo.REASON_LOW_MEMORY,
            ApplicationExitInfo.REASON_SIGNALED,
            ApplicationExitInfo.REASON_CRASH,
            ApplicationExitInfo.REASON_CRASH_NATIVE,
            ApplicationExitInfo.REASON_ANR,
            ApplicationExitInfo.REASON_PACKAGE_UPDATED,
            ApplicationExitInfo.REASON_PERMISSION_CHANGE,
            ApplicationExitInfo.REASON_OTHER,
            ApplicationExitInfo.REASON_USER_STOPPED,
        )) {
            for (sdk in listOf(30, 33, 34, 36)) {
                assertEquals(
                    "reason $reason sdk $sdk",
                    endedBySystem,
                    verdict(sdk = sdk, exits = listOf(exit(reason))),
                )
            }
            // Another process's end proves nothing about the task.
            assertEquals("reason $reason", none, verdict(exits = listOf(exit(reason, pid = 9))))
            // Without both boots no later boot can match it.
            assertEquals(
                "reason $reason",
                none,
                verdict(bootNow = BOOT_UNREADABLE, startBoot = 4, exits = listOf(exit(reason))),
            )
        }
    }

    @Test
    fun aRecordThatExistedAtTheStartIsNeverTheTasksEnd() {
        val old = stop(pid = 7, atMs = 900L)
        assertEquals(none, verdict(knownExits = setOf(old.key), exits = listOf(old)))
        assertEquals(stopped, verdict(knownExits = setOf(old.key), exits = listOf(old, stop(pid = 7, atMs = 5_000L))))
        // No clock is compared: a Stop recorded after the clock was set back counts.
        assertEquals(stopped, verdict(knownExits = setOf(old.key), exits = listOf(stop(atMs = 100L))))
        val ended = exit(ApplicationExitInfo.REASON_LOW_MEMORY, atMs = 900L)
        assertEquals(none, verdict(knownExits = setOf(ended.key), exits = listOf(ended)))
    }

    @Test
    fun aStartAnOlderVersionRecordedFallsBackToTheStartInstant() {
        assertEquals(stopped, verdict(knownExits = null, exits = listOf(stop(atMs = 1_000L))))
        assertEquals(none, verdict(knownExits = null, exits = listOf(stop(atMs = 999L))))
    }

    @Test
    fun anExitRecordIsNamedByItsPidAndInstant() {
        assertEquals("7:5000", stop().key)
        assertFalse(stop(atMs = 5_001L).key == stop().key)
        assertFalse(stop(pid = 8).key == stop().key)
    }

    // --- The state the verdict is read from. ---

    private fun recorded(pid: Int = 7, nowMs: Long = 1_000L, boot: Int = 5, known: Set<String>? = emptySet()): FakePrefs {
        val state = FakePrefs(emptyMap())
        ResumeState.recordTaskStart(state, pid, nowMs, boot, known, heldCauses = 0)
        return state
    }

    private fun read(
        state: FakePrefs,
        sdk: Int = 34,
        bootNow: Int = 5,
        exits: List<ExitRecord>? = emptyList(),
        installedAtMs: Long? = 500L,
    ) = ResumeState.stopRead(state, sdk, bootNow, exits, installedAtMs)

    @Test
    fun theVerdictIsReadFromTheTaskStartHavenRecorded() {
        val old = stop(atMs = 900L)
        val state = recorded(known = setOf(old.key))
        assertEquals(none, read(state, exits = listOf(old)))
        assertEquals(stopped, read(state, exits = listOf(old, stop())))
        assertEquals(unproven, read(state, sdk = 31, installedAtMs = 2_000L))
        assertEquals(unreadable, read(state, exits = null))
        assertEquals(unproven, read(state, bootNow = 6))
        ResumeState.setAliveAtShutdown(state)
        assertEquals(none, read(state, bootNow = 6))
        ResumeState.clearProofs(state)
        ResumeState.setEndedBySystemBoot(state, 5)
        assertEquals(none, read(state, bootNow = 6))
        ResumeState.setStopUnproven(state)
        assertEquals(unproven, read(state, exits = listOf(old)))
        ResumeState.setUserStopped(state)
        assertEquals(stopped, read(state, exits = listOf(old)))
    }

    @Test
    fun aStartAnOlderVersionRecordedIsReadWithoutABootOrKnownExits() {
        val state = FakePrefs(mapOf("sharing_pid" to 7, "sharing_started_at" to 1_000L, "user_stopped" to false))
        assertEquals(none, read(state, bootNow = 6))
        assertEquals(stopped, read(state, bootNow = 6, exits = listOf(stop(atMs = 1_000L))))
        assertEquals(none, read(state, bootNow = 6, exits = listOf(stop(atMs = 999L))))
    }

    @Test
    fun aTaskStartRecordsItselfAndClearsEveryLatchAndProofInOneCommit() {
        val state = FakePrefs(
            mapOf(
                "notice_causes" to
                    (ResumeCause.BACKGROUND or ResumeCause.LOCATION or ResumeCause.START_REFUSED or ResumeCause.UNKNOWN),
                "user_stopped" to true,
                "stop_unproven" to true,
                "alive_at_shutdown" to true,
                "ended_by_system_boot" to 4,
                "sharing_pid" to 111,
                "sharing_started_at" to 1L,
                "sharing_boot" to 4,
                "known_exits" to setOf("1:1"),
            ),
        )
        ResumeState.recordTaskStart(
            state,
            pid = 4321,
            nowMs = 1_700_000_000_000L,
            bootCount = 5,
            knownExits = setOf("7:900", "9:950"),
            heldCauses = ResumeCause.BACKGROUND or ResumeCause.CONSENT,
        )
        assertEquals(1, state.commits)
        assertEquals(
            mapOf(
                "notice_causes" to ResumeCause.BACKGROUND,
                "user_stopped" to false,
                "stop_unproven" to false,
                "alive_at_shutdown" to false,
                "sharing_pid" to 4321,
                "sharing_started_at" to 1_700_000_000_000L,
                "sharing_boot" to 5,
                "known_exits" to setOf("7:900", "9:950"),
            ),
            state.all,
        )
    }

    @Test
    fun aTaskStartWhoseExitReadFailedKeepsNoStaleKnownExits() {
        val state = FakePrefs(mapOf("known_exits" to setOf("1:1")))
        ResumeState.recordTaskStart(
            state,
            pid = 7,
            nowMs = 1_000L,
            bootCount = BOOT_UNREADABLE,
            knownExits = null,
            heldCauses = 0,
        )
        assertNull(ResumeState.knownExits(state))
        assertEquals(BOOT_UNREADABLE, ResumeState.sharingBoot(state))
        assertEquals(1, state.commits)
    }

    @Test
    fun theShutdownProofIsRecordedOnlyForTheStartThisProcessMade() {
        assertTrue(proofIsOwn(recordedPid = 7, recordedStartMs = 1_000L, myPid = 7, myStartMs = 1_000L))
        assertFalse(proofIsOwn(recordedPid = 8, recordedStartMs = 1_000L, myPid = 7, myStartMs = 1_000L))
        assertFalse(proofIsOwn(recordedPid = 7, recordedStartMs = 1_001L, myPid = 7, myStartMs = 1_000L))
        assertFalse(proofIsOwn(recordedPid = null, recordedStartMs = 1_000L, myPid = 7, myStartMs = 1_000L))
        assertFalse(proofIsOwn(recordedPid = 7, recordedStartMs = null, myPid = 7, myStartMs = 1_000L))
        val state = FakePrefs(emptyMap())
        ResumeState.setAliveAtShutdown(state)
        assertEquals(mapOf("alive_at_shutdown" to true), state.all)
        assertEquals(1, state.commits)
    }

    @Test
    fun everyBringUpUsesBothProofsUpInOneCommit() {
        val state = FakePrefs(mapOf("alive_at_shutdown" to true, "ended_by_system_boot" to 4, "sharing_boot" to 4))
        ResumeState.clearProofs(state)
        assertEquals(mapOf("alive_at_shutdown" to false, "sharing_boot" to 4), state.all)
        assertEquals(1, state.commits)
    }

    @Test
    fun theLatchesAreCommittedAndReadFalseUntilSet() {
        val state = FakePrefs(emptyMap())
        assertFalse(ResumeState.userStopped(state))
        assertFalse(ResumeState.stopUnproven(state))
        ResumeState.setUserStopped(state)
        ResumeState.setStopUnproven(state)
        assertEquals(mapOf("user_stopped" to true, "stop_unproven" to true), state.all)
        assertEquals(2, state.commits)
    }

    @Test
    fun aValueOfTheWrongTypeOrMissingReadsUnknown() {
        val empty = FakePrefs(emptyMap())
        assertNull(ResumeState.sharingPid(empty))
        assertNull(ResumeState.sharingStartedAt(empty))
        assertNull(ResumeState.sharingBoot(empty))
        assertNull(ResumeState.endedBySystemBoot(empty))
        assertNull(ResumeState.knownExits(empty))
        assertNull(ResumeState.sharingPid(FakePrefs(mapOf("sharing_pid" to 4321L))))
        assertNull(ResumeState.sharingStartedAt(FakePrefs(mapOf("sharing_started_at" to 5))))
        assertNull(ResumeState.sharingBoot(FakePrefs(mapOf("sharing_boot" to 5L))))
        assertNull(ResumeState.knownExits(FakePrefs(mapOf("known_exits" to "7:900"))))
        assertFalse(ResumeState.userStopped(FakePrefs(mapOf("user_stopped" to "true"))))
        assertFalse(ResumeState.stopUnproven(FakePrefs(mapOf("stop_unproven" to 1))))
        assertFalse(ResumeState.aliveAtShutdown(FakePrefs(mapOf("alive_at_shutdown" to "true"))))
    }

    // --- Enforcing it. ---

    private fun enforce(state: FakePrefs, stop: StopRead, bootNow: Int = 6): List<String> {
        val cancelled = mutableListOf<String>()
        ResumeState.enforce(state, stop, bootNow) { cancelled += it }
        return cancelled
    }

    private val bothJobs = listOf("haven.background_catchup", "haven.resume_watchdog")

    @Test
    fun aStopLatchesOnceAndCancelsTheCatchUpAndTheWatchdog() {
        val state = FakePrefs(emptyMap())
        assertEquals(bothJobs, enforce(state, stopped))
        assertEquals(mapOf("user_stopped" to true), state.all)
        assertEquals(1, state.commits)
        assertEquals(bothJobs, enforce(state, stopped))
        assertEquals(1, state.commits)
    }

    @Test
    fun anUnprovenEndLatchesOnceAndCancelsTheCatchUpAndTheWatchdog() {
        val state = FakePrefs(emptyMap())
        assertEquals(bothJobs, enforce(state, unproven))
        assertEquals(mapOf("stop_unproven" to true), state.all)
        assertEquals(bothJobs, enforce(state, unproven))
        assertEquals(1, state.commits)
    }

    @Test
    fun noStopOrAReadThatFailedChangesNothing() {
        for (read in listOf(none, unreadable)) {
            val state = FakePrefs(emptyMap())
            assertEquals(emptyList<String>(), enforce(state, read))
            assertEquals(0, state.commits)
        }
    }

    @Test
    fun theTasksOwnEndInThisBootIsRecordedAsTheNextBootsProof() {
        val state = FakePrefs(emptyMap())
        assertEquals(emptyList<String>(), enforce(state, endedBySystem, bootNow = 5))
        assertEquals(mapOf("ended_by_system_boot" to 5), state.all)
        assertEquals(1, state.commits)
    }

    // --- Boots, in order, through the recorded state. ---

    /** One run in [bootNow]: the read and its enforcement, as [UserStop.enforce] makes them. */
    private fun runIn(state: FakePrefs, bootNow: Int, exits: List<ExitRecord> = emptyList()): Pair<StopRead, List<String>> {
        val read = read(state, bootNow = bootNow, exits = exits)
        return read to enforce(state, read, bootNow)
    }

    @Test
    fun withoutAProofTheNextBootsAndTheirWatchdogStartNothing() {
        val state = recorded(boot = 5)
        assertEquals(unproven to bothJobs, runIn(state, 6))
        assertEquals(unproven, runIn(state, 6).first)
        assertEquals(unproven, runIn(state, 7).first)
        assertTrue(ResumeState.stopUnproven(state))
    }

    @Test
    fun theShutdownProofLetsTheNextBootResumeAndAnyLaterOneToo() {
        val state = recorded(boot = 5)
        ResumeState.setAliveAtShutdown(state)
        assertEquals(none to emptyList<String>(), runIn(state, 6))
        // A boot that never ran Haven (never unlocked) leaves the proof in place.
        assertEquals(none to emptyList<String>(), runIn(state, 7))
    }

    @Test
    fun aStartHavenMadeUsesTheProofUp() {
        val state = recorded(boot = 5)
        ResumeState.setAliveAtShutdown(state)
        assertEquals(none, runIn(state, 6).first)
        // BootResume.start, then the service died before its task recorded itself.
        ResumeState.clearProofs(state)
        assertEquals(unproven, runIn(state, 7).first)
    }

    @Test
    fun aStopBeforeTheStartedTaskRecordedItselfIsNeverTakenForTheOldTasksProof() {
        val state = recorded(boot = 5)
        ResumeState.setAliveAtShutdown(state)
        assertEquals(none, runIn(state, 6).first)
        // BootResume.start; the user stops the new service (pid 9) before its task records itself.
        ResumeState.clearProofs(state)
        assertEquals(stopped to bothJobs, runIn(state, 6, listOf(stop(pid = 9))))
        assertEquals(stopped, runIn(state, 7).first)
    }

    @Test
    fun aWatchdogRunInTheHalfStartWindowStartsNothingAndTheTaskStartEndsIt() {
        val state = recorded(boot = 5)
        ResumeState.setAliveAtShutdown(state)
        assertEquals(none, runIn(state, 6).first)
        ResumeState.clearProofs(state)
        // The old task, no proof yet: the watchdog disarms (resumeAction) and posts nothing.
        assertEquals(unproven to bothJobs, runIn(state, 6))
        assertEquals(
            ResumeAction.DISARM,
            resumeAction(
                ResumeDecision.NOTIFY,
                watchdog = true,
                sharingOn = true,
                serviceStopped = false,
                stopLatched = true,
                stopUnknown = true,
            ),
        )
        // The task start that follows clears the latch and records boot 6.
        ResumeState.recordTaskStart(state, pid = 9, nowMs = 9_000L, bootCount = 6, knownExits = emptySet(), heldCauses = 0)
        assertEquals(none to emptyList<String>(), runIn(state, 6))
    }

    @Test
    fun aTaskThatEndedForAnotherReasonInItsBootResumesAfterTheNext() {
        val state = recorded(boot = 5)
        val ended = exit(ApplicationExitInfo.REASON_LOW_MEMORY)
        assertEquals(endedBySystem, runIn(state, 5, listOf(ended)).first)
        assertEquals(none to emptyList<String>(), runIn(state, 6, listOf(ended)))
    }

    @Test
    fun aStopInTheBootBeforeIsHeldAcrossTheReboot() {
        val state = recorded(boot = 5)
        assertEquals(stopped to bothJobs, runIn(state, 5, listOf(stop())))
        assertEquals(stopped, runIn(state, 6).first)
        assertTrue(ResumeState.userStopped(state))
    }

    // --- The background catch-up's refusal (CatchupStopGate). ---

    @Test
    fun theGateNamesThePluginsWorkerClassAndUniqueName() {
        assertEquals("dev.fluttercommunity.workmanager.BackgroundWorker", CatchupStopGate.WORKER_CLASS)
        assertEquals("haven.background_catchup", CatchupStopGate.UNIQUE_NAME)
    }

    @Test
    fun anotherWorkerIsNeverReadAndNeverDeclined() {
        for (name in listOf(ResumeWatchdog::class.java.name, "androidx.work.impl.workers.ConstraintTrackingWorker", "")) {
            declineAfterStop(name, { fail("read for $name"); none }) { fail("enforced for $name") }
        }
    }

    @Test
    fun theCatchUpRunsWhenNoStopIsRead() {
        var enforced = 0
        declineAfterStop(CatchupStopGate.WORKER_CLASS, { none }) { enforced += 1 }
        declineAfterStop(
            CatchupStopGate.WORKER_CLASS,
            { endedBySystem },
        ) { enforced += 1 }
        assertEquals(0, enforced)
    }

    @Test
    fun theCatchUpIsDeclinedAfterAStopAndWhereverHavenCannotTell() {
        for (read in listOf(stopped, unproven, unreadable)) {
            var enforced = 0
            try {
                declineAfterStop(CatchupStopGate.WORKER_CLASS, { read }) { enforced += 1 }
                fail("not declined: $read")
            } catch (declined: CatchupDeclined) {
                // WorkManager logs the throwable: it must carry no text.
                assertNull(declined.message)
                assertNull(declined.cause)
            }
            assertEquals("$read", 1, enforced)
        }
    }
}
