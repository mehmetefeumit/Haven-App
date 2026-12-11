package com.oblivioustech.haven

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
        sharingOn: Boolean = true,
        disclosureCurrent: Boolean = true,
        locationGranted: Boolean = true,
        backgroundRequired: Boolean = true,
        backgroundGranted: Boolean = true,
    ) = decideResume(
        uiVisible = uiVisible,
        serviceRunning = serviceRunning,
        serviceStopped = serviceStopped,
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
        noticePosted: Boolean = false,
    ) = resumeAction(decision, watchdog, sharingOn, serviceStopped, noticePosted)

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
        ResumeState.setNoticePosted(prefs, true)
        assertTrue(ResumeState.noticePosted(prefs))
        assertEquals(mapOf("notice_posted" to true), prefs.all)
        ResumeState.setNoticePosted(prefs, false)
        assertFalse(ResumeState.noticePosted(prefs))
        assertFalse(ResumeState.noticePosted(FakePrefs(mapOf("notice_posted" to "true"))))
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
 * edit writes booleans, which is all the native side writes.
 */
private class FakePrefs(initial: Map<String, Any>) : SharedPreferences {
    private val values = initial.toMutableMap()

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
        private val pending = mutableMapOf<String, Boolean>()

        override fun putBoolean(key: String, value: Boolean): SharedPreferences.Editor {
            pending[key] = value
            return this
        }

        override fun commit(): Boolean {
            values.putAll(pending)
            return true
        }

        override fun apply() {
            commit()
        }

        override fun putString(key: String, value: String?) = throw UnsupportedOperationException()

        override fun putStringSet(key: String, value: Set<String>?) =
            throw UnsupportedOperationException()

        override fun putInt(key: String, value: Int) = throw UnsupportedOperationException()

        override fun putLong(key: String, value: Long) = throw UnsupportedOperationException()

        override fun putFloat(key: String, value: Float) = throw UnsupportedOperationException()

        override fun remove(key: String) = throw UnsupportedOperationException()

        override fun clear() = throw UnsupportedOperationException()
    }
}
