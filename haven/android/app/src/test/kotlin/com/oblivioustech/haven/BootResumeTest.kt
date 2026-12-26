package com.oblivioustech.haven

import android.app.ApplicationExitInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The boot/update resume rule (owner-directed 2026-11-26, OD-R2/OD-R3), the
 * watchdog's reading of it, the resume notice's once-per-cause latch
 * (owner-directed 2026-12-12) and the Diagnostic report's exit tokens. Named
 * cases only: each is a promise to the user, and each fails when it breaks.
 * The user's Stop itself is [UserStopTest]'s.
 */
class BootResumeTest {
    /** Everything allowed: the one input set that starts sharing. */
    private fun decide(
        uiVisible: Boolean = false,
        serviceRunning: Boolean = false,
        serviceStopped: Boolean = false,
        userStopped: Boolean = false,
        stopUnknown: Boolean = false,
        sharingOn: Boolean = true,
        disclosureCurrent: Boolean = true,
        locationGranted: Boolean = true,
        backgroundRequired: Boolean = true,
        backgroundGranted: Boolean = true,
    ) = decideResume(
        uiVisible = uiVisible,
        serviceRunning = serviceRunning,
        serviceStopped = serviceStopped,
        userStopped = userStopped,
        stopUnknown = stopUnknown,
        sharingOn = sharingOn,
        disclosureCurrent = disclosureCurrent,
        locationGranted = locationGranted,
        backgroundRequired = backgroundRequired,
        backgroundGranted = backgroundGranted,
    )

    @Test
    fun everyConditionHeldResumesSharing() {
        assertEquals(ResumeDecision.START, decide())
    }

    @Test
    fun sharingTurnedOffNeverStartsOrNotifies() {
        assertEquals(ResumeDecision.NOTHING, decide(sharingOn = false))
        assertEquals(
            ResumeDecision.NOTHING,
            decide(sharingOn = false, disclosureCurrent = false, backgroundGranted = false),
        )
    }

    @Test
    fun aServiceHavenStoppedStaysStoppedEvenWithSharingStillOn() {
        // Identity deletion stops the service but keeps the sharing preference.
        assertEquals(ResumeDecision.NOTHING, decide(serviceStopped = true))
        assertEquals(
            ResumeDecision.NOTHING,
            decide(serviceStopped = true, backgroundGranted = false),
        )
    }

    @Test
    fun aStopOrAnUnprovenEndNeverStartsWhateverElseHolds() {
        // Every combination of the other eight inputs, every latch state, both
        // kinds of run: a Stop starts and posts nothing; "cannot tell" starts
        // nothing, and only a boot or update run may post its notice.
        for (bits in 0 until (1 shl 8)) {
            val bit = { i: Int -> bits and (1 shl i) != 0 }
            for (stopped in listOf(true, false)) {
                val decision = decide(
                    uiVisible = bit(0),
                    serviceRunning = bit(1),
                    serviceStopped = bit(2),
                    userStopped = stopped,
                    stopUnknown = !stopped,
                    sharingOn = bit(3),
                    disclosureCurrent = bit(4),
                    locationGranted = bit(5),
                    backgroundRequired = bit(6),
                    backgroundGranted = bit(7),
                )
                assertTrue("inputs $bits", decision != ResumeDecision.START)
                if (stopped) assertEquals("inputs $bits", ResumeDecision.NOTHING, decision)
                for (watchdog in listOf(false, true)) {
                    for (latched in listOf(false, true)) {
                        val taken = resumeAction(
                            decision,
                            watchdog,
                            sharingOn = bit(3),
                            serviceStopped = bit(2),
                            stopLatched = latched,
                            stopUnknown = !stopped,
                        )
                        val label = "inputs $bits stopped $stopped watchdog $watchdog latched $latched"
                        assertTrue(label, taken != ResumeAction.START)
                        if (stopped || watchdog) assertTrue(label, taken != ResumeAction.NOTIFY)
                    }
                }
            }
        }
    }

    @Test
    fun aVisibleUiStartsSharingItselfSoTheReceiverDoesNothing() {
        assertEquals(ResumeDecision.NOTHING, decide(uiVisible = true))
        assertEquals(ResumeDecision.NOTHING, decide(uiVisible = true, disclosureCurrent = false))
    }

    @Test
    fun aRunningServiceIsNotStartedAgain() {
        assertEquals(ResumeDecision.NOTHING, decide(serviceRunning = true))
    }

    @Test
    fun anOutdatedDisclosureNotifiesInsteadOfStarting() {
        // The first update that ships OD-R3: nobody has accepted version 2.
        assertEquals(ResumeDecision.NOTIFY, decide(disclosureCurrent = false))
    }

    @Test
    fun noForegroundLocationGrantNotifies() {
        assertEquals(ResumeDecision.NOTIFY, decide(locationGranted = false))
    }

    @Test
    fun android11PlusWithoutAllTheTimeNotifies() {
        assertEquals(ResumeDecision.NOTIFY, decide(backgroundGranted = false))
    }

    @Test
    fun android10NeedsNoBackgroundGrant() {
        assertEquals(
            ResumeDecision.START,
            decide(backgroundRequired = false, backgroundGranted = false),
        )
    }

    // --- The preferences, read as shared_preferences writes them. ---

    private val consented = mapOf(
        "flutter.haven.location.disclosure_accepted" to true,
        "flutter.haven.location.disclosure_background_accepted" to true,
        "flutter.haven.location.disclosure_background_version" to 2L,
    )

    @Test
    fun theVersionTwoDisclosureWithBothFlagsIsAccepted() {
        assertTrue(HavenPrefs.resumeDisclosureAccepted(FakePrefs(consented)))
        assertTrue(
            HavenPrefs.resumeDisclosureAccepted(
                FakePrefs(consented + ("flutter.haven.location.disclosure_background_version" to 3L)),
            ),
        )
    }

    @Test
    fun aVersionOneAcceptanceIsNotConsentToResume() {
        assertFalse(
            HavenPrefs.resumeDisclosureAccepted(
                FakePrefs(consented - "flutter.haven.location.disclosure_background_version"),
            ),
        )
        assertFalse(
            HavenPrefs.resumeDisclosureAccepted(
                FakePrefs(consented + ("flutter.haven.location.disclosure_background_version" to 1L)),
            ),
        )
    }

    @Test
    fun eachDisclosureFlagIsRequired() {
        for (key in listOf(
            "flutter.haven.location.disclosure_accepted",
            "flutter.haven.location.disclosure_background_accepted",
        )) {
            assertFalse(key, HavenPrefs.resumeDisclosureAccepted(FakePrefs(consented - key)))
            assertFalse(key, HavenPrefs.resumeDisclosureAccepted(FakePrefs(consented + (key to false))))
        }
    }

    @Test
    fun aValueOfTheWrongTypeIsARefusalNotACrash() {
        assertFalse(
            HavenPrefs.resumeDisclosureAccepted(
                FakePrefs(consented + ("flutter.haven.location.disclosure_background_version" to "2")),
            ),
        )
        assertFalse(
            HavenPrefs.resumeDisclosureAccepted(
                FakePrefs(consented + ("flutter.haven.location.disclosure_accepted" to "true")),
            ),
        )
        assertFalse(HavenPrefs.sharingOn(FakePrefs(mapOf("flutter.haven.background_sharing" to 1L))))
    }

    @Test
    fun theSharingPreferenceIsReadUnderItsFlutterKey() {
        assertTrue(HavenPrefs.sharingOn(FakePrefs(mapOf("flutter.haven.background_sharing" to true))))
        assertFalse(HavenPrefs.sharingOn(FakePrefs(mapOf("haven.background_sharing" to true))))
        assertFalse(HavenPrefs.sharingOn(FakePrefs(emptyMap())))
    }

    @Test
    fun cannotTellNotifiesWhateverTheGrantsAndNeverStarts() {
        assertEquals(ResumeDecision.NOTIFY, decide(stopUnknown = true))
        assertEquals(ResumeDecision.NOTIFY, decide(stopUnknown = true, backgroundGranted = false))
        // Sharing off or a service Haven stopped: nothing to tell the user.
        assertEquals(ResumeDecision.NOTHING, decide(stopUnknown = true, sharingOn = false))
        assertEquals(ResumeDecision.NOTHING, decide(stopUnknown = true, serviceStopped = true))
    }

    // --- The watchdog's reading of the rule (ResumeWatchdog). ---

    private fun action(
        decision: ResumeDecision,
        watchdog: Boolean = true,
        sharingOn: Boolean = true,
        serviceStopped: Boolean = false,
        stopLatched: Boolean = false,
        stopUnknown: Boolean = false,
    ) = resumeAction(decision, watchdog, sharingOn, serviceStopped, stopLatched, stopUnknown)

    @Test
    fun theBootPathActsOnEveryDecisionItOwes() {
        assertEquals(ResumeAction.START, action(ResumeDecision.START, watchdog = false))
        assertEquals(ResumeAction.NOTIFY, action(ResumeDecision.NOTIFY, watchdog = false))
        // Only the watchdog's own run cancels itself this way; a boot's cancel
        // of a latched verdict is ResumeState.enforce's.
        assertEquals(
            ResumeAction.NOTHING,
            action(decide(sharingOn = false), watchdog = false, sharingOn = false),
        )
        assertEquals(
            ResumeAction.NOTHING,
            action(decide(userStopped = true), watchdog = false, stopLatched = true),
        )
    }

    @Test
    fun theWatchdogRestartsWhatTheBootPathWould() {
        assertEquals(ResumeAction.START, action(decide()))
        assertEquals(ResumeAction.NOTIFY, action(decide(backgroundGranted = false)))
    }

    @Test
    fun theWatchdogCancelsItselfOnlyForADeliberateStop() {
        assertEquals(
            ResumeAction.DISARM,
            action(decide(sharingOn = false), sharingOn = false),
        )
        assertEquals(
            ResumeAction.DISARM,
            action(decide(serviceStopped = true), serviceStopped = true),
        )
        // Identity deletion stops the service with the sharing preference on.
        assertEquals(
            ResumeAction.DISARM,
            action(decide(uiVisible = true, serviceStopped = true), serviceStopped = true),
        )
    }

    @Test
    fun theWatchdogCancelsItselfForEveryLatchedVerdict() {
        // Inputs that would otherwise start sharing, or post a notice.
        for (backgroundGranted in listOf(true, false)) {
            assertEquals(
                ResumeAction.DISARM,
                action(decide(userStopped = true, backgroundGranted = backgroundGranted), stopLatched = true),
            )
            assertEquals(
                ResumeAction.DISARM,
                action(
                    decide(stopUnknown = true, backgroundGranted = backgroundGranted),
                    stopLatched = true,
                    stopUnknown = true,
                ),
            )
        }
    }

    @Test
    fun aReadThatFailedKeepsTheWatchdogAndPostsNothingFromIt() {
        // A transient "cannot tell": the next run reads again.
        assertEquals(
            ResumeAction.NOTHING,
            action(decide(stopUnknown = true), stopUnknown = true),
        )
        assertEquals(
            ResumeAction.NOTIFY,
            action(decide(stopUnknown = true), watchdog = false, stopUnknown = true),
        )
    }

    @Test
    fun cannotTellIsNotifiedOnlyFromABootOrUpdateRun() {
        for (latched in listOf(false, true)) {
            assertEquals(
                ResumeAction.NOTIFY,
                action(decide(stopUnknown = true), watchdog = false, stopLatched = latched, stopUnknown = true),
            )
            assertTrue(action(decide(stopUnknown = true), stopLatched = latched, stopUnknown = true) != ResumeAction.NOTIFY)
        }
        // The notice it owes is the "cannot tell" one, whatever grant cause holds.
        assertEquals(ResumeCause.UNKNOWN, owedCauses(stopUnknown = true, held = ResumeCause.BACKGROUND))
        assertEquals(ResumeCause.BACKGROUND, owedCauses(stopUnknown = false, held = ResumeCause.BACKGROUND))
    }

    @Test
    fun aBootAfterTheUserStoppedHavenStartsNothingAndPostsNoNotice() {
        // Without "Allow all the time" the boot would otherwise notify.
        for (backgroundGranted in listOf(true, false)) {
            assertEquals(
                ResumeAction.NOTHING,
                action(
                    decide(userStopped = true, backgroundGranted = backgroundGranted),
                    watchdog = false,
                    stopLatched = true,
                ),
            )
        }
    }

    @Test
    fun aVisibleUiOrARunningServiceIsNotNowNotNever() {
        assertEquals(ResumeAction.NOTHING, action(decide(uiVisible = true)))
        assertEquals(ResumeAction.NOTHING, action(decide(serviceRunning = true)))
    }

    // --- The resume notice, once for each cause. ---

    private val consent = ResumeCause.CONSENT
    private val location = ResumeCause.LOCATION
    private val background = ResumeCause.BACKGROUND
    private val refused = ResumeCause.START_REFUSED
    private val unknown = ResumeCause.UNKNOWN

    @Test
    fun eachGrantCauseIsItsOwnBitAndNoneIsTheResumePredicate() {
        for (bits in 0 until 16) {
            val bit = { i: Int -> bits and (1 shl i) != 0 }
            val causes = resumeCauses(bit(0), bit(1), bit(2), bit(3))
            val expected = (if (bit(0)) 0 else consent) or
                (if (bit(1)) 0 else location) or
                (if (bit(2) && !bit(3)) background else 0)
            assertEquals("inputs $bits", expected, causes)
            assertEquals(
                "inputs $bits",
                if (causes == 0) ResumeDecision.START else ResumeDecision.NOTIFY,
                decide(
                    disclosureCurrent = bit(0),
                    locationGranted = bit(1),
                    backgroundRequired = bit(2),
                    backgroundGranted = bit(3),
                ),
            )
        }
    }

    @Test
    fun aNoticeIsOwedExactlyForACauseNotYetNotified() {
        for (owed in 0 until 32) {
            for (latched in 0 until 32) {
                assertEquals("$owed/$latched", owed and latched.inv() != 0, noticeOwed(owed, latched))
            }
        }
    }

    @Test
    fun aGrantReadForgetsOnlyTheGrantCausesThatNoLongerHold() {
        for (latched in 0 until 32) {
            for (held in 0 until 8) {
                val observed = observedLatch(latched, held)
                assertEquals("$latched/$held", observed, observed and latched)
                assertEquals("$latched/$held", latched and (refused or unknown), observed and (refused or unknown))
                assertEquals("$latched/$held", latched and held, observed and 7)
            }
        }
    }

    /**
     * One resume run as [BootResume] makes it after [UserStop.enforce]: the
     * grant read observed, the rule applied, a notice claimed. Returns the
     * causes of the notice posted, or null.
     */
    private fun run(
        state: FakePrefs,
        held: Int,
        stop: StopRead = StopRead(StopVerdict.NONE, latched = false),
        watchdog: Boolean = false,
        shown: Boolean = true,
    ): Int? {
        ResumeState.observe(state, held)
        val stopUnknown = stop.verdict == StopVerdict.UNKNOWN
        val decision = decide(
            userStopped = stop.verdict == StopVerdict.STOPPED,
            stopUnknown = stopUnknown,
            disclosureCurrent = held and consent == 0,
            locationGranted = held and location == 0,
            backgroundGranted = held and background == 0,
        )
        val taken = resumeAction(decision, watchdog, true, false, stop.latched, stopUnknown)
        if (taken != ResumeAction.NOTIFY) return null
        val owed = owedCauses(stopUnknown, held)
        return owed.takeIf { ResumeState.claimNotice(state, it) { shown } }
    }

    @Test
    fun aCauseIsNotifiedOnceAcrossFiveReboots() {
        val state = FakePrefs(emptyMap())
        assertEquals(listOf(background, null, null, null, null), List(5) { run(state, background) })
        assertEquals(background, ResumeState.noticeCauses(state))
    }

    @Test
    fun aCauseFixedThenBrokenAgainIsNotifiedOnceMore() {
        val state = FakePrefs(emptyMap())
        assertEquals(background, run(state, background))
        // The user grants "Allow all the time" and opens Haven (MainActivity's read).
        ResumeState.observe(state, 0)
        assertEquals(0, ResumeState.noticeCauses(state))
        assertEquals(background, run(state, background))
        assertNull(run(state, background))
    }

    @Test
    fun aNarrowerChoiceIsNotified() {
        val state = FakePrefs(emptyMap())
        assertEquals(background, run(state, background))
        assertEquals(location or background, run(state, location or background))
        assertNull(run(state, location or background))
    }

    @Test
    fun aWiderChoiceStaysSilentUntilTheCauseReturns() {
        val state = FakePrefs(emptyMap())
        assertEquals(location or background, run(state, location or background))
        assertNull(run(state, background))
        assertEquals(location or background, run(state, location or background))
    }

    @Test
    fun aDisclosureNotAcceptedIsNotifiedOnceAcrossUpdates() {
        val state = FakePrefs(emptyMap())
        assertEquals(listOf(consent, null, null), List(3) { run(state, consent) })
    }

    @Test
    fun aTaskStartKeepsACauseThatStillHoldsAndDropsTheRest() {
        val state = FakePrefs(mapOf("notice_causes" to (background or location or refused or unknown)))
        ResumeState.recordTaskStart(
            state,
            pid = 1,
            nowMs = 1L,
            bootCount = 3,
            knownExits = emptySet(),
            heldCauses = background,
        )
        assertEquals(background, ResumeState.noticeCauses(state))
        assertNull(run(state, background))
        assertEquals(location, run(state, location))
    }

    @Test
    fun aRefusedStartIsNotifiedOncePerTaskStart() {
        val state = FakePrefs(emptyMap())
        var posts = 0
        repeat(3) { ResumeState.claimNotice(state, refused) { posts += 1; true } }
        assertEquals(1, posts)
        // Only a task start ends it; no grant read does.
        ResumeState.observe(state, 0)
        repeat(2) { ResumeState.claimNotice(state, refused) { posts += 1; true } }
        assertEquals(1, posts)
        ResumeState.recordTaskStart(state, pid = 1, nowMs = 1L, bootCount = 3, knownExits = null, heldCauses = 0)
        ResumeState.claimNotice(state, refused) { posts += 1; true }
        assertEquals(2, posts)
    }

    @Test
    fun aGateRefusalNativeCannotNameIsNotifiedOnce() {
        assertEquals(refused, refusedStartCauses(0))
        assertEquals(background, refusedStartCauses(background))
        val state = FakePrefs(emptyMap())
        var posts = 0
        repeat(2) { ResumeState.claimNotice(state, refusedStartCauses(0)) { posts += 1; true } }
        assertEquals(1, posts)
    }

    @Test
    fun aNoticeNotPostedIsNotLatched() {
        val state = FakePrefs(emptyMap())
        assertNull(run(state, background, shown = false))
        assertEquals(0, ResumeState.noticeCauses(state))
        assertEquals(0, state.commits)
        assertEquals(background, run(state, background))
    }

    @Test
    fun anUnreadableLatchReadsAsNothingNotifiedAndThePostRepairsIt() {
        val state = FakePrefs(mapOf("notice_causes" to "4"))
        assertEquals(0, ResumeState.noticeCauses(state))
        assertEquals(background, run(state, background))
        assertEquals(mapOf("notice_causes" to background), state.all)
        assertEquals(1, state.commits)
    }

    @Test
    fun aGrantReadThatChangesNothingCommitsNothing() {
        val state = FakePrefs(mapOf("notice_causes" to background))
        ResumeState.observe(state, background or location)
        assertEquals(0, state.commits)
        ResumeState.observe(state, location)
        assertEquals(mapOf("notice_causes" to 0), state.all)
        assertEquals(1, state.commits)
    }

    @Test
    fun cannotTellIsNotifiedOnceAndOnlyByABootOrUpdateRun() {
        val state = FakePrefs(emptyMap())
        for (latched in listOf(false, true)) {
            assertNull(run(state, background, StopRead(StopVerdict.UNKNOWN, latched), watchdog = true))
        }
        assertEquals(0, ResumeState.noticeCauses(state))
        assertEquals(unknown, run(state, background, StopRead(StopVerdict.UNKNOWN, latched = true)))
        assertNull(run(state, background, StopRead(StopVerdict.UNKNOWN, latched = true)))
        assertNull(run(state, 0, StopRead(StopVerdict.UNKNOWN, latched = false)))
        assertEquals(unknown, ResumeState.noticeCauses(state))
    }

    /** The replace broadcast's force stop, as [UserStop] classifies it ([isUpdateKill]). */
    private fun updateKill(pid: Int, atMs: Long) =
        ExitRecord(pid, atMs, ApplicationExitInfo.REASON_USER_REQUESTED, updateKill = true)

    /**
     * A boot or update run on Android 14 over [state]'s task (pid 7, started at
     * 1 000 in boot 5), as [BootResume] makes it: the read, its enforcement, then
     * [run]. Returns the causes of the notice posted, or null, and the decision.
     */
    private fun systemRun(
        state: FakePrefs,
        exits: List<ExitRecord>,
        installedAtMs: Long,
        held: Int,
    ): Pair<Int?, ResumeDecision> {
        val stop = ResumeState.stopRead(state, sdk = 34, bootNow = 5, exits = exits, installedAtMs = installedAtMs)
        ResumeState.enforce(state, stop, bootNow = 5) {}
        val posted = run(state, held, stop)
        return posted to decide(
            userStopped = stop.verdict == StopVerdict.STOPPED,
            stopUnknown = stop.verdict == StopVerdict.UNKNOWN,
            disclosureCurrent = held and consent == 0,
            locationGranted = held and location == 0,
            backgroundGranted = held and background == 0,
        )
    }

    private fun recordedTask(): FakePrefs = FakePrefs(emptyMap()).also {
        ResumeState.recordTaskStart(it, pid = 7, nowMs = 1_000L, bootCount = 5, knownExits = emptySet(), heldCauses = 0)
    }

    @Test
    fun anUpdateWhoseKillReadsAsAForceStopNotifiesOnceThenResumesOnceAllowed() {
        val state = recordedTask()
        val u1 = updateKill(pid = 7, atMs = 2_100L)
        val r = updateKill(pid = 9, atMs = 3_100L)
        val u2 = updateKill(pid = 11, atMs = 4_100L)
        // U1, without "Allow all the time": the notice, for that cause.
        assertEquals(background to ResumeDecision.NOTIFY, systemRun(state, listOf(u1), 2_000L, background))
        // R, nothing changed: no second notice.
        assertEquals(null to ResumeDecision.NOTIFY, systemRun(state, listOf(u1, r), 3_000L, background))
        // U2, granted: a system start.
        assertEquals(null to ResumeDecision.START, systemRun(state, listOf(u1, r, u2), 4_000L, 0))
    }

    @Test
    fun aRestoreAfterAnArchiveStartsNothingAndNotifiesOnce() {
        // Archived at 5 000 by the same force stop an update makes, restored at 9 000.
        val state = recordedTask()
        val archive = listOf(updateKill(pid = 7, atMs = 5_000L))
        assertEquals(unknown to ResumeDecision.NOTIFY, systemRun(state, archive, 9_000L, 0))
        assertTrue(ResumeState.stopUnproven(state))
        assertEquals(null to ResumeDecision.NOTIFY, systemRun(state, archive, 9_000L, 0))
        // The next update changes nothing until the user opens Haven.
        assertEquals(null to ResumeDecision.NOTIFY, systemRun(state, archive, 12_000L, 0))
    }

    @Test
    fun theUserStopPostsNothingWhateverTheLatch() {
        for (latch in 0 until 32) {
            for (watchdog in listOf(false, true)) {
                val state = FakePrefs(mapOf("notice_causes" to latch))
                assertNull(run(state, background or location, StopRead(StopVerdict.STOPPED, latched = true), watchdog))
            }
        }
    }

    // --- The Diagnostic report's systemRestrictions tokens. ---

    @Test
    fun everyExitReasonMapsToItsClosedToken() {
        val expected = mapOf(
            0 to "other", // REASON_UNKNOWN
            1 to "exit-self",
            2 to "signaled",
            3 to "low-memory",
            4 to "crash",
            5 to "crash", // REASON_CRASH_NATIVE
            6 to "anr",
            7 to "other", // REASON_INITIALIZATION_FAILURE
            8 to "permission-change",
            9 to "excessive-resource-usage",
            10 to "user-requested", // force stop, the Task Manager's Stop, from Android 14 an update's broadcast kill
            11 to "user-stopped",
            12 to "other", // REASON_DEPENDENCY_DIED
            13 to "other",
            14 to "freezer",
            15 to "package-updated", // REASON_PACKAGE_STATE_CHANGE
            16 to "package-updated",
            17 to "other", // REASON_MEMORY_LIMITER
            18 to "other", // REASON_ANOMALY
            99 to "other",
        )
        for ((reason, token) in expected) {
            assertEquals("reason $reason", token, exitReasonToken(reason))
        }
    }

    @Test
    fun anExitAgeIsWholeSecondsAndNeverNegative() {
        assertEquals(0L, ageSecs(nowMs = 10_999L, thenMs = 10_001L))
        assertEquals(90L, ageSecs(nowMs = 100_000L, thenMs = 10_000L))
        assertEquals(0L, ageSecs(nowMs = 10_000L, thenMs = 100_000L))
    }

    @Test
    fun theLanguageOverrideIsReadOnlyWhenSet() {
        assertEquals("de", HavenPrefs.localeTag(FakePrefs(mapOf("flutter.haven.locale.tag" to "de"))))
        assertNull(HavenPrefs.localeTag(FakePrefs(mapOf("flutter.haven.locale.tag" to " "))))
        assertNull(HavenPrefs.localeTag(FakePrefs(emptyMap())))
    }
}
