package com.oblivioustech.haven

import android.content.Context
import android.content.SharedPreferences

/** What a boot, an app update or a watchdog run does about background sharing. */
enum class ResumeDecision { START, NOTIFY, NOTHING }

/**
 * The resume rule, owner-directed 2026-11-26 (OD-R2/OD-R3). The Dart twin is
 * `decideSystemResume` in `background_resume_gate.dart`; the foreground-service
 * isolate applies the same rule to every system start the plugin makes.
 *
 * - [uiVisible]: the visible activity starts the service itself, and a notice
 *   would land under the user's finger.
 * - [serviceRunning]: nothing to resume, and a second start would rebuild the
 *   running task.
 * - [serviceStopped]: the plugin's status reads `API_STOP` — Haven stopped the
 *   service on purpose (toggle off, identity deleted, a refused system start)
 *   or it never ran. Identity deletion leaves the sharing preference true, so
 *   consent alone would nag a logged-out user.
 * - Everything else is the resume predicate: consent to the CURRENT background
 *   disclosure, a foreground location grant, and on Android 11+ the
 *   background grant, without which a boot-started service is location-blind
 *   (11-13) or refused outright (14+).
 */
fun decideResume(
    uiVisible: Boolean,
    serviceRunning: Boolean,
    serviceStopped: Boolean,
    sharingOn: Boolean,
    disclosureCurrent: Boolean,
    locationGranted: Boolean,
    backgroundRequired: Boolean,
    backgroundGranted: Boolean,
): ResumeDecision = when {
    uiVisible || serviceRunning || serviceStopped || !sharingOn -> ResumeDecision.NOTHING
    !disclosureCurrent || !locationGranted || (backgroundRequired && !backgroundGranted) ->
        ResumeDecision.NOTIFY
    else -> ResumeDecision.START
}

/** What one resume run does with [decideResume]'s answer. */
enum class ResumeAction { START, NOTIFY, NOTHING, DISARM }

/**
 * [decision] as a run applies it. A boot or an update posts every notice it
 * owes. The watchdog ([ResumeWatchdog]) posts one per stop, so a notice the
 * user dismissed does not come back every 15 minutes, and cancels its own work
 * once sharing is off or Haven stopped the service on purpose; a visible UI or
 * a running service only means "not now".
 */
fun resumeAction(
    decision: ResumeDecision,
    watchdog: Boolean,
    sharingOn: Boolean,
    serviceStopped: Boolean,
    noticePosted: Boolean,
): ResumeAction = when {
    watchdog && (!sharingOn || serviceStopped) -> ResumeAction.DISARM
    decision == ResumeDecision.START -> ResumeAction.START
    decision == ResumeDecision.NOTIFY && noticeOwed(watchdog, noticePosted) -> ResumeAction.NOTIFY
    else -> ResumeAction.NOTHING
}

/**
 * Whether a run posts a notice it owes, a refused start's included: the boot
 * path always, the watchdog only while none was posted since the task last
 * started ([noticePosted]).
 */
fun noticeOwed(watchdog: Boolean, noticePosted: Boolean): Boolean = !watchdog || !noticePosted

/**
 * Haven's own native resume state, in a file of its own rather than among the
 * Dart preferences: whether the resume notice was posted since the sharing task
 * last started. Set only by a notice actually posted, cleared at every task
 * start.
 */
object ResumeState {
    const val FILE = "haven_resume_state"
    const val NOTICE_POSTED = "notice_posted"

    fun open(context: Context): SharedPreferences =
        context.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    fun noticePosted(prefs: SharedPreferences): Boolean = try {
        prefs.getBoolean(NOTICE_POSTED, false)
    } catch (_: ClassCastException) {
        false
    }

    /** Committed, not applied: the next read may be another process's. */
    fun setNoticePosted(prefs: SharedPreferences, posted: Boolean) {
        prefs.edit().putBoolean(NOTICE_POSTED, posted).commit()
    }
}

/**
 * The Dart preference keys this side reads, as `shared_preferences` stores
 * them: in `FlutterSharedPreferences`, behind the `flutter.` prefix, an `int`
 * as a `Long`. Guard 14k pins each literal against its Dart constant.
 */
object HavenPrefs {
    const val FILE = "FlutterSharedPreferences"
    const val SHARING = "flutter.haven.background_sharing"
    const val DISCLOSURE_FOREGROUND = "flutter.haven.location.disclosure_accepted"
    const val DISCLOSURE_BACKGROUND = "flutter.haven.location.disclosure_background_accepted"
    const val DISCLOSURE_BACKGROUND_VERSION = "flutter.haven.location.disclosure_background_version"
    const val LOCALE = "flutter.haven.locale.tag"

    /** Twin of Dart's `kAndroidBackgroundDisclosureVersion`. */
    const val BACKGROUND_DISCLOSURE_VERSION = 2L

    fun open(context: Context): SharedPreferences =
        context.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    fun sharingOn(prefs: SharedPreferences): Boolean = bool(prefs, SHARING)

    /**
     * Twin of Dart's `backgroundResumeDisclosureAccepted`. A missing key, or
     * one of another type, is a refusal.
     */
    fun resumeDisclosureAccepted(prefs: SharedPreferences): Boolean {
        val version = try {
            if (prefs.contains(DISCLOSURE_BACKGROUND_VERSION)) {
                prefs.getLong(DISCLOSURE_BACKGROUND_VERSION, 0L)
            } else {
                0L
            }
        } catch (_: ClassCastException) {
            0L
        }
        return bool(prefs, DISCLOSURE_FOREGROUND) &&
            bool(prefs, DISCLOSURE_BACKGROUND) &&
            version >= BACKGROUND_DISCLOSURE_VERSION
    }

    /** The in-app language override: a bare language code, or null. */
    fun localeTag(prefs: SharedPreferences): String? = try {
        prefs.getString(LOCALE, null)?.takeIf { it.isNotBlank() }
    } catch (_: ClassCastException) {
        null
    }

    private fun bool(prefs: SharedPreferences, key: String): Boolean = try {
        prefs.getBoolean(key, false)
    } catch (_: ClassCastException) {
        false
    }
}
