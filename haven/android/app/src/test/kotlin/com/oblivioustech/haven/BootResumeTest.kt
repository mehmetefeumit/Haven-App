package com.oblivioustech.haven

import android.app.ApplicationExitInfo
import android.content.SharedPreferences
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The boot/update resume rule (owner-directed 2026-11-26, OD-R2/OD-R3), the
 * watchdog's reading of it and the Diagnostic report's exit tokens. Named
 * cases only: each is a promise to the user, and each fails when it breaks.
 */
class BootResumeTest {
    /** Everything allowed: the one input set that starts sharing. */
    private fun decide(
        uiVisible: Boolean = false,
        serviceRunning: Boolean = false,
        serviceStopped: Boolean = false,
        userStopped: Boolean = false,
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
    fun aUserStopIsNeverUndoneWhateverElseHolds() {
        // Every combination of the other eight inputs: none starts or notifies.
        for (bits in 0 until (1 shl 8)) {
            val bit = { i: Int -> bits and (1 shl i) != 0 }
            assertEquals(
                "inputs $bits",
                ResumeDecision.NOTHING,
                decide(
                    uiVisible = bit(0),
                    serviceRunning = bit(1),
                    serviceStopped = bit(2),
                    userStopped = true,
                    sharingOn = bit(3),
                    disclosureCurrent = bit(4),
                    locationGranted = bit(5),
                    backgroundRequired = bit(6),
                    backgroundGranted = bit(7),
                ),
            )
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

    // --- The watchdog's reading of the rule (ResumeWatchdog). ---

    private fun action(
        decision: ResumeDecision,
        watchdog: Boolean = true,
        sharingOn: Boolean = true,
        serviceStopped: Boolean = false,
        userStopped: Boolean = false,
        noticePosted: Boolean = false,
    ) = resumeAction(decision, watchdog, sharingOn, serviceStopped, userStopped, noticePosted)

    @Test
    fun theBootPathActsOnEveryDecisionItOwes() {
        assertEquals(ResumeAction.START, action(ResumeDecision.START, watchdog = false))
        assertEquals(
            ResumeAction.NOTIFY,
            action(ResumeDecision.NOTIFY, watchdog = false, noticePosted = true),
        )
        // A boot never cancels the watchdog: only its own run does.
        assertEquals(
            ResumeAction.NOTHING,
            action(decide(sharingOn = false), watchdog = false, sharingOn = false),
        )
    }

    @Test
    fun theWatchdogRestartsWhatTheBootPathWould() {
        assertEquals(ResumeAction.START, action(decide()))
        // A notice posted earlier in this stop never blocks a start.
        assertEquals(ResumeAction.START, action(decide(), noticePosted = true))
    }

    @Test
    fun theWatchdogPostsTheNoticeOncePerStop() {
        assertEquals(ResumeAction.NOTIFY, action(decide(backgroundGranted = false)))
        assertEquals(
            ResumeAction.NOTHING,
            action(decide(backgroundGranted = false), noticePosted = true),
        )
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
    fun theWatchdogCancelsItselfWhenTheUserStoppedHaven() {
        // Inputs that would otherwise start sharing, or post a notice.
        assertEquals(
            ResumeAction.DISARM,
            action(decide(userStopped = true), userStopped = true),
        )
        assertEquals(
            ResumeAction.DISARM,
            action(decide(userStopped = true, backgroundGranted = false), userStopped = true),
        )
    }

    @Test
    fun aBootAfterTheUserStoppedHavenStartsNothingAndPostsNoNotice() {
        for (noticePosted in listOf(false, true)) {
            assertEquals(
                ResumeAction.NOTHING,
                action(
                    decide(userStopped = true),
                    watchdog = false,
                    userStopped = true,
                    noticePosted = noticePosted,
                ),
            )
            // Without "Allow all the time" the boot would otherwise notify.
            assertEquals(
                ResumeAction.NOTHING,
                action(
                    decide(userStopped = true, backgroundGranted = false),
                    watchdog = false,
                    userStopped = true,
                    noticePosted = noticePosted,
                ),
            )
        }
    }

    @Test
    fun aVisibleUiOrARunningServiceIsNotNowNotNever() {
        assertEquals(ResumeAction.NOTHING, action(decide(uiVisible = true)))
        assertEquals(ResumeAction.NOTHING, action(decide(serviceRunning = true)))
    }

    @Test
    fun aRefusedStartOwesItsNoticeOncePerStopFromTheWatchdog() {
        assertTrue(noticeOwed(watchdog = false, noticePosted = true))
        assertTrue(noticeOwed(watchdog = true, noticePosted = false))
        assertFalse(noticeOwed(watchdog = true, noticePosted = true))
    }

    @Test
    fun theNoticeLatchIsHavensOwnBooleanAndReadsFalseUntilSet() {
        val prefs = FakePrefs(emptyMap())
        assertFalse(ResumeState.noticePosted(prefs))
        ResumeState.setNoticePosted(prefs)
        assertTrue(ResumeState.noticePosted(prefs))
        assertEquals(mapOf("notice_posted" to true), prefs.all)
        assertEquals(1, prefs.commits)
        assertFalse(ResumeState.noticePosted(FakePrefs(mapOf("notice_posted" to "true"))))
    }

    // --- The user's stop (Task Manager's Stop, a force stop). ---

    private val userRequested = ApplicationExitInfo.REASON_USER_REQUESTED

    /** Android 14+: an update's kill is recorded under a reason of its own. */
    private fun stoppedOn14(reason: Int?, exitAtMs: Long?, startedAtMs: Long?) =
        userStoppedSharing(reason, exitAtMs, startedAtMs, installedAtMs = null, updateRecordedApart = true)

    @Test
    fun aUserRequestedExitAtOrAfterTheStartIsTheUsersStop() {
        assertTrue(stoppedOn14(userRequested, exitAtMs = 5_000L, startedAtMs = 1_000L))
        assertTrue(stoppedOn14(userRequested, exitAtMs = 1_000L, startedAtMs = 1_000L))
    }

    @Test
    fun aUserRequestedExitBeforeTheStartIsAnOlderRecordOfTheSamePid() {
        assertFalse(stoppedOn14(userRequested, exitAtMs = 999L, startedAtMs = 1_000L))
    }

    @Test
    fun anUnknownExitOrStartIsNoStop() {
        assertFalse(stoppedOn14(userRequested, exitAtMs = 5_000L, startedAtMs = null))
        assertFalse(stoppedOn14(userRequested, exitAtMs = null, startedAtMs = 1_000L))
        assertFalse(stoppedOn14(null, exitAtMs = null, startedAtMs = 1_000L))
        assertFalse(stoppedOn14(null, exitAtMs = 5_000L, startedAtMs = 1_000L))
    }

    @Test
    fun everyOtherExitReasonIsNoStop() {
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
            assertFalse("reason $reason", stoppedOn14(reason, exitAtMs = 5_000L, startedAtMs = 1_000L))
            assertFalse(
                "reason $reason before 14",
                userStoppedSharing(reason, 5_000L, 2_000L, installedAtMs = 1_000L, updateRecordedApart = false),
            )
        }
    }

    // Android 11-13 record an update's kill as REASON_USER_REQUESTED too.

    @Test
    fun beforeAndroid14AStopOfAProcessStartedSinceTheInstallIsTheUsersStop() {
        assertTrue(userStoppedSharing(userRequested, 5_000L, 2_000L, installedAtMs = 1_000L, updateRecordedApart = false))
        assertTrue(userStoppedSharing(userRequested, 5_000L, 1_000L, installedAtMs = 1_000L, updateRecordedApart = false))
    }

    @Test
    fun beforeAndroid14TheExitOfAProcessOlderThanTheInstallIsTakenAsTheUpdates() {
        // Started at 1 000, the update installed at 3 000 and killed it.
        assertFalse(userStoppedSharing(userRequested, 2_900L, 1_000L, installedAtMs = 3_000L, updateRecordedApart = false))
        assertFalse(userStoppedSharing(userRequested, 3_100L, 1_000L, installedAtMs = 3_000L, updateRecordedApart = false))
        // Android 14+ records that kill apart, so the same record is a stop there.
        assertTrue(userStoppedSharing(userRequested, 2_900L, 1_000L, installedAtMs = 3_000L, updateRecordedApart = true))
    }

    @Test
    fun beforeAndroid14AnUnknownInstallInstantIsNoStop() {
        assertFalse(userStoppedSharing(userRequested, 5_000L, 2_000L, installedAtMs = null, updateRecordedApart = false))
    }

    @Test
    fun aTaskStartClearsBothLatchesAndRecordsItselfInOneCommit() {
        val prefs = FakePrefs(
            mapOf(
                "notice_posted" to true,
                "user_stopped" to true,
                "sharing_pid" to 111,
                "sharing_started_at" to 1L,
            ),
        )
        ResumeState.recordTaskStart(prefs, pid = 4321, nowMs = 1_700_000_000_000L)
        assertEquals(1, prefs.commits)
        assertEquals(
            mapOf(
                "notice_posted" to false,
                "user_stopped" to false,
                "sharing_pid" to 4321,
                "sharing_started_at" to 1_700_000_000_000L,
            ),
            prefs.all,
        )
        assertFalse(ResumeState.noticePosted(prefs))
        assertFalse(ResumeState.userStopped(prefs))
        assertEquals(4321, ResumeState.sharingPid(prefs))
        assertEquals(1_700_000_000_000L, ResumeState.sharingStartedAt(prefs))
    }

    @Test
    fun theUserStopLatchIsCommittedAndReadsFalseUntilSet() {
        val prefs = FakePrefs(emptyMap())
        assertFalse(ResumeState.userStopped(prefs))
        ResumeState.setUserStopped(prefs)
        assertTrue(ResumeState.userStopped(prefs))
        assertEquals(mapOf("user_stopped" to true), prefs.all)
        assertEquals(1, prefs.commits)
    }

    @Test
    fun aStartRecordOfTheWrongTypeOrMissingReadsUnknown() {
        assertNull(ResumeState.sharingPid(FakePrefs(emptyMap())))
        assertNull(ResumeState.sharingStartedAt(FakePrefs(emptyMap())))
        assertNull(ResumeState.sharingPid(FakePrefs(mapOf("sharing_pid" to 4321L))))
        assertNull(ResumeState.sharingStartedAt(FakePrefs(mapOf("sharing_started_at" to 5))))
        assertFalse(ResumeState.userStopped(FakePrefs(mapOf("user_stopped" to "true"))))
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
            10 to "user-requested", // force stop and the Task Manager's Stop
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

/**
 * Typed reads throw on a type mismatch, as Android's implementation does; an
 * edit writes booleans, ints and longs, which is all the native side writes,
 * and [commits] counts the edits committed (an applied one is not counted).
 */
private class FakePrefs(initial: Map<String, Any>) : SharedPreferences {
    private val values = initial.toMutableMap()
    var commits = 0
        private set

    override fun getAll(): Map<String, *> = values

    override fun getString(key: String, defValue: String?): String? =
        values[key]?.let { it as String } ?: defValue

    override fun getStringSet(key: String, defValues: Set<String>?): Set<String>? = defValues

    override fun getInt(key: String, defValue: Int): Int = values[key]?.let { it as Int } ?: defValue

    override fun getLong(key: String, defValue: Long): Long = values[key]?.let { it as Long } ?: defValue

    override fun getFloat(key: String, defValue: Float): Float =
        values[key]?.let { it as Float } ?: defValue

    override fun getBoolean(key: String, defValue: Boolean): Boolean =
        values[key]?.let { it as Boolean } ?: defValue

    override fun contains(key: String): Boolean = values.containsKey(key)

    override fun edit(): SharedPreferences.Editor = Editor()

    override fun registerOnSharedPreferenceChangeListener(
        listener: SharedPreferences.OnSharedPreferenceChangeListener,
    ) = Unit

    override fun unregisterOnSharedPreferenceChangeListener(
        listener: SharedPreferences.OnSharedPreferenceChangeListener,
    ) = Unit

    private inner class Editor : SharedPreferences.Editor {
        private val pending = mutableMapOf<String, Any>()

        override fun putBoolean(key: String, value: Boolean): SharedPreferences.Editor {
            pending[key] = value
            return this
        }

        override fun putInt(key: String, value: Int): SharedPreferences.Editor {
            pending[key] = value
            return this
        }

        override fun putLong(key: String, value: Long): SharedPreferences.Editor {
            pending[key] = value
            return this
        }

        override fun commit(): Boolean {
            values.putAll(pending)
            commits += 1
            return true
        }

        override fun apply() {
            values.putAll(pending)
        }

        override fun putString(key: String, value: String?) = throw UnsupportedOperationException()

        override fun putStringSet(key: String, value: Set<String>?) =
            throw UnsupportedOperationException()

        override fun putFloat(key: String, value: Float) = throw UnsupportedOperationException()

        override fun remove(key: String) = throw UnsupportedOperationException()

        override fun clear() = throw UnsupportedOperationException()
    }
}
