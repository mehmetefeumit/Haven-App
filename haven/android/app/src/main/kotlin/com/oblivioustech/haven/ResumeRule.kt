package com.oblivioustech.haven

import android.app.ApplicationExitInfo
import android.content.Context
import android.content.SharedPreferences
import android.os.Build

/** What a boot, an app update or a watchdog run does about background sharing. */
enum class ResumeDecision { START, NOTIFY, NOTHING }

/**
 * The resume rule, owner-directed 2026-11-26 (OD-R2/OD-R3). The Dart twin is
 * `decideSystemResume` in `background_resume_gate.dart`; the foreground-service
 * isolate applies the same rule to every system start the plugin makes.
 *
 * - [userStopped]: the user stopped Haven (Task Manager's Stop or a force
 *   stop). Nothing restarts it or asks them to: the choice stands until they
 *   open Haven.
 * - [uiVisible]: the visible activity starts the service itself, and a notice
 *   would land under the user's finger.
 * - [serviceRunning]: nothing to resume, and a second start would rebuild the
 *   running task.
 * - [serviceStopped]: the plugin's status reads `API_STOP` — Haven stopped the
 *   service on purpose (toggle off, identity deleted, a refused system start)
 *   or it never ran. Identity deletion leaves the sharing preference true, so
 *   consent alone would nag a logged-out user.
 * - [stopUnknown]: Haven cannot tell whether the user stopped it ([stopVerdict]
 *   UNKNOWN). Never a start; the notice says sharing stopped and lets the
 *   user choose (owner-directed 2026-12-12).
 * - Everything else is the resume predicate: consent to the CURRENT background
 *   disclosure, a foreground location grant, and on Android 11+ the
 *   background grant, without which a boot-started service is location-blind
 *   (11-13) or refused outright (14+).
 */
fun decideResume(
    uiVisible: Boolean,
    serviceRunning: Boolean,
    serviceStopped: Boolean,
    userStopped: Boolean,
    stopUnknown: Boolean,
    sharingOn: Boolean,
    disclosureCurrent: Boolean,
    locationGranted: Boolean,
    backgroundRequired: Boolean,
    backgroundGranted: Boolean,
): ResumeDecision = when {
    userStopped -> ResumeDecision.NOTHING
    uiVisible || serviceRunning || serviceStopped || !sharingOn -> ResumeDecision.NOTHING
    stopUnknown -> ResumeDecision.NOTIFY
    resumeCauses(disclosureCurrent, locationGranted, backgroundRequired, backgroundGranted) != 0 ->
        ResumeDecision.NOTIFY
    else -> ResumeDecision.START
}

/**
 * Whether a background process may send group changes, and not only locations:
 * exactly while sharing may start again by itself. "Cannot tell" is a no, as
 * for a start, and so is a service Haven itself stopped ([decideResume]'s
 * `serviceStopped`), until the user opens Haven. Its `uiVisible` and
 * `serviceRunning` are not inputs: they mean "not now", no refusal, and a
 * background process asks precisely while the service runs.
 */
fun backgroundSendsPermitted(
    stop: StopVerdict,
    serviceStopped: Boolean,
    sharingOn: Boolean,
    disclosureCurrent: Boolean,
    locationGranted: Boolean,
    backgroundRequired: Boolean,
    backgroundGranted: Boolean,
): Boolean = stop == StopVerdict.NONE && !serviceStopped && sharingOn &&
    resumeCauses(disclosureCurrent, locationGranted, backgroundRequired, backgroundGranted) == 0

/** What one resume run does with [decideResume]'s answer. */
enum class ResumeAction { START, NOTIFY, NOTHING, DISARM }

/**
 * [decision] as a run applies it. The watchdog ([ResumeWatchdog]) cancels its
 * own work once sharing is off, Haven stopped the service on purpose or a stop
 * verdict is latched ([stopLatched]); a visible UI, a running service or a
 * read that failed only means "not now". It never posts the "cannot tell"
 * notice: it may run while a boot start is still coming up, before the task
 * records itself, and would then tell a user whose sharing is starting that it
 * stopped. Every such verdict is seen by the next boot or update run.
 */
fun resumeAction(
    decision: ResumeDecision,
    watchdog: Boolean,
    sharingOn: Boolean,
    serviceStopped: Boolean,
    stopLatched: Boolean,
    stopUnknown: Boolean,
): ResumeAction = when {
    watchdog && (!sharingOn || serviceStopped || stopLatched) -> ResumeAction.DISARM
    decision == ResumeDecision.START -> ResumeAction.START
    decision == ResumeDecision.NOTIFY && !(watchdog && stopUnknown) -> ResumeAction.NOTIFY
    else -> ResumeAction.NOTHING
}

/**
 * Why sharing cannot start again by itself. The resume notice is owed once
 * for each (owner-directed 2026-12-12, "notify for each cause"):
 * [ResumeState.claimNotice] records the causes a posted notice covered.
 */
object ResumeCause {
    /** The current background disclosure is not accepted. */
    const val CONSENT = 1

    /** No foreground location grant. */
    const val LOCATION = 2

    /** Android 11+ without "Allow all the time". */
    const val BACKGROUND = 4

    /** A start Android refused, or one the gate refused for a reason no grant read names. */
    const val START_REFUSED = 8

    /** Haven cannot tell whether the user stopped it ([StopVerdict.UNKNOWN]). */
    const val UNKNOWN = 16
}

/** The grant causes [decideResume]'s inputs hold; 0 is the resume predicate. */
fun resumeCauses(
    disclosureCurrent: Boolean,
    locationGranted: Boolean,
    backgroundRequired: Boolean,
    backgroundGranted: Boolean,
): Int =
    (if (disclosureCurrent) 0 else ResumeCause.CONSENT) or
        (if (locationGranted) 0 else ResumeCause.LOCATION) or
        (if (backgroundRequired && !backgroundGranted) ResumeCause.BACKGROUND else 0)

/** The causes a NOTIFY owes: the "cannot tell" one alone, else the grant causes [held]. */
fun owedCauses(stopUnknown: Boolean, held: Int): Int = if (stopUnknown) ResumeCause.UNKNOWN else held

/**
 * The causes of a start the Dart gate refused: the grant causes [held], or,
 * when none holds (a Dart read that failed), the refusal itself, so it still
 * gets its notice.
 */
fun refusedStartCauses(held: Int): Int = if (held != 0) held else ResumeCause.START_REFUSED

/** Whether [owed] holds a cause no notice was posted for yet ([latched]). */
fun noticeOwed(owed: Int, latched: Int): Boolean = owed and latched.inv() != 0

/**
 * [latched] after a read of the live grant causes [held]: a grant cause that
 * no longer holds is forgotten, so its return notifies again. A refused start
 * and "cannot tell" are no grant read; only a task start ends them.
 */
fun observedLatch(latched: Int, held: Int): Int =
    latched and (held or ResumeCause.START_REFUSED or ResumeCause.UNKNOWN)

/** What Haven can tell about whether the user stopped the sharing task last started. */
enum class StopVerdict { NONE, STOPPED, UNKNOWN }

/**
 * [stopVerdict]'s answer. [latched]: a later run must see it too, so
 * [ResumeState.enforce] persists it. [endedBySystem]: the task's own process
 * ended in this boot for a reason that is not the user's, which no Stop can
 * follow (no service is left to stop) and so is as good a proof for the next
 * boot as [ShutdownProof]. [updateKills]: the update kills to remember from
 * now on ([ResumeState.UPDATE_KILLS]), or null when they do not change.
 */
data class StopRead(
    val verdict: StopVerdict,
    val latched: Boolean,
    val endedBySystem: Boolean = false,
    val updateKills: Set<String>? = null,
)

/**
 * From Android 14 an update's own kill is `REASON_PACKAGE_UPDATED`, except
 * the replace broadcast's force stop when it reaches a process first: that one
 * is `REASON_USER_REQUESTED`, told apart only by its description ([isUpdateKill]).
 */
const val UPDATE_KILL_SDK = Build.VERSION_CODES.UPSIDE_DOWN_CAKE

/**
 * Whether an exit record is the force stop AOSP's ActivityManager makes on the
 * system-only `PACKAGE_REMOVED` broadcast with `EXTRA_REPLACING`, the one
 * writer of this text: an update, or on Android 15+ an Archive, which
 * [stopVerdict] tells apart by the install instant. Every Stop a user makes
 * words its record otherwise. The text is no platform contract: a device that
 * words it otherwise reads the update as a Stop (the safe direction).
 */
fun isUpdateKill(reason: Int, description: String?, packageName: String): Boolean =
    reason == ApplicationExitInfo.REASON_USER_REQUESTED &&
        description == "[FORCE STOP] stop $packageName due to pkg removed"

/**
 * One of the package's exit records, as `ActivityManager.getHistoricalProcessExitReasons`
 * gives it. [updateKill]: [isUpdateKill]. The description itself is never kept:
 * it names the package and, for a force stop, the caller (Security Rule 15).
 */
data class ExitRecord(val pid: Int, val timestampMs: Long, val reason: Int, val updateKill: Boolean = false) {
    /** How [ResumeState.KNOWN_EXITS] names it: no clock is compared, so a clock change cannot age a record. */
    val key: String
        get() = "$pid:$timestampMs"
}

/** `Settings.Global.BOOT_COUNT` when it cannot be read. */
const val BOOT_UNREADABLE = -1

/**
 * Whether the user stopped the sharing task that last started, owner-directed
 * 2026-12-11 and 2026-12-12: the user's Stop holds at all times, and where
 * Haven cannot tell, it starts nothing. Every input is passed in, the SDK
 * included, so each branch is reachable from a JVM test.
 *
 * - The latches first: a verdict an earlier run persisted.
 * - A task from an earlier boot ([startBoot] and [bootNow] both readable and
 *   different): Android writes exit records to disk up to 30 minutes late, so
 *   a reboot can lose the Stop's. Only a proof that the task outlived its boot
 *   rules a Stop out: [ShutdownProof]'s, or [endedBySystemBoot] for that boot.
 *   Without one, a persisted Stop record is STOPPED and anything else UNKNOWN.
 * - Below Android 11 there is no exit record, and the only Stop, a force stop,
 *   leaves Haven in the stopped state, where nothing of it runs.
 * - A record is new when it is not one [knownExits] held at the task start
 *   (pid 0: every process of the package, so a Stop of the service before the
 *   task recorded itself counts too); a start an older version recorded, or
 *   one whose records could not be read then, has no such set and falls back
 *   to the start instant. A new
 *   `REASON_USER_REQUESTED` record is the user's Stop (Task Manager's Stop, a
 *   force stop, an OEM swipe-kill reported so, and another app's
 *   `killBackgroundProcesses` of a cached Haven process, which no public API
 *   tells apart: the safe direction). Before Android 14 an update's kill is
 *   recorded under that reason too, written after the update, so a task older
 *   than the installed version ([installedAtMs], `lastUpdateTime`) with such a
 *   record, or with no record of its own process yet, is UNKNOWN.
 * - From Android 14 an update's kill is the task's non-user end, the replace
 *   broadcast's force stop ([isUpdateKill]) included. An Archive on Android
 *   15+ writes that record too, before the restore's install, where an update
 *   writes it after its own: such a record is the update's only when it is no
 *   older than [installedAtMs], or an earlier read took it so
 *   ([acceptedUpdateKills], which a later update's read needs); any other is
 *   UNKNOWN, whatever proof a boot holds.
 * - A read that failed ([exits] null) is UNKNOWN, not latched: a throw is no
 *   proof of a Stop.
 */
fun stopVerdict(
    userStopped: Boolean,
    stopUnproven: Boolean,
    sdk: Int,
    startedAtMs: Long?,
    startPid: Int?,
    startBoot: Int?,
    bootNow: Int,
    aliveAtShutdown: Boolean,
    endedBySystemBoot: Int?,
    knownExits: Set<String>?,
    exits: List<ExitRecord>?,
    installedAtMs: Long?,
    acceptedUpdateKills: Set<String>,
): StopRead {
    if (userStopped) return StopRead(StopVerdict.STOPPED, latched = true)
    if (stopUnproven) return StopRead(StopVerdict.UNKNOWN, latched = true)
    if (startedAtMs == null) return StopRead(StopVerdict.NONE, latched = false)
    val fresh = exits.orEmpty().filter {
        if (knownExits != null) it.key !in knownExits else it.timestampMs >= startedAtMs
    }
    val updates = fresh.filter { sdk >= UPDATE_KILL_SDK && it.updateKill }
    val (accepted, unplaced) = updates.partition {
        it.key in acceptedUpdateKills || (installedAtMs != null && it.timestampMs >= installedAtMs)
    }
    // Only fresh records are kept: a task start makes every record known.
    val remember = accepted.mapTo(HashSet()) { it.key }.takeIf { exits != null && it != acceptedUpdateKills }
    fun answer(verdict: StopVerdict, latched: Boolean, endedBySystem: Boolean = false) =
        StopRead(verdict, latched, endedBySystem, remember)
    val stopRecorded = fresh.any { it.reason == ApplicationExitInfo.REASON_USER_REQUESTED && it !in updates }
    val bootsKnown = startBoot != null && startBoot != BOOT_UNREADABLE && bootNow != BOOT_UNREADABLE
    if (bootsKnown && startBoot != bootNow) {
        return when {
            (aliveAtShutdown || endedBySystemBoot == startBoot) && unplaced.isEmpty() ->
                answer(StopVerdict.NONE, latched = false)
            stopRecorded -> answer(StopVerdict.STOPPED, latched = true)
            else -> answer(StopVerdict.UNKNOWN, latched = true)
        }
    }
    if (sdk < 30) return answer(StopVerdict.NONE, latched = false)
    if (exits == null) return answer(StopVerdict.UNKNOWN, latched = false)
    val olderThanInstall = installedAtMs == null || startedAtMs < installedAtMs
    if (stopRecorded) {
        return if (sdk >= 34 || !olderThanInstall) {
            answer(StopVerdict.STOPPED, latched = true)
        } else {
            answer(StopVerdict.UNKNOWN, latched = true)
        }
    }
    if (unplaced.isNotEmpty()) return answer(StopVerdict.UNKNOWN, latched = true)
    val ownEnd = fresh.any { it.pid == startPid }
    if (sdk < 34 && olderThanInstall && !ownEnd) return answer(StopVerdict.UNKNOWN, latched = true)
    return answer(StopVerdict.NONE, latched = false, endedBySystem = ownEnd && bootsKnown)
}

/** The shutdown proof is written only for the start its own process recorded. */
fun proofIsOwn(recordedPid: Int?, recordedStartMs: Long?, myPid: Int, myStartMs: Long): Boolean =
    recordedPid == myPid && recordedStartMs == myStartMs

/**
 * Haven's own native resume state, in a file of its own rather than among the
 * Dart preferences, all of it about the sharing task's last start: its pid,
 * wall-clock instant, boot and the exit records that already existed; the two
 * proofs that it outlived its boot; the stop verdicts latched by the first run
 * that reads them, because Android may write its exit record to disk too late
 * to survive a reboot; the update kills taken for an update's; and the causes
 * a posted notice covered. Every write is committed (the next read may be
 * another process's) on the main looper.
 */
object ResumeState {
    const val FILE = "haven_resume_state"
    const val SHARING_PID = "sharing_pid"
    const val SHARING_STARTED_AT = "sharing_started_at"
    const val SHARING_BOOT = "sharing_boot"
    const val KNOWN_EXITS = "known_exits"
    const val ALIVE_AT_SHUTDOWN = "alive_at_shutdown"
    const val ENDED_BY_SYSTEM_BOOT = "ended_by_system_boot"
    const val USER_STOPPED = "user_stopped"
    const val STOP_UNPROVEN = "stop_unproven"
    const val NOTICE_CAUSES = "notice_causes"
    const val UPDATE_KILLS = "update_kills"

    fun open(context: Context): SharedPreferences =
        context.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    fun userStopped(prefs: SharedPreferences): Boolean = bool(prefs, USER_STOPPED)

    fun stopUnproven(prefs: SharedPreferences): Boolean = bool(prefs, STOP_UNPROVEN)

    fun aliveAtShutdown(prefs: SharedPreferences): Boolean = bool(prefs, ALIVE_AT_SHUTDOWN)

    /** The pid that last started the task, or null when unknown. */
    fun sharingPid(prefs: SharedPreferences): Int? = int(prefs, SHARING_PID)

    /** When the task last started, or null when unknown. */
    fun sharingStartedAt(prefs: SharedPreferences): Long? = try {
        if (prefs.contains(SHARING_STARTED_AT)) prefs.getLong(SHARING_STARTED_AT, 0L) else null
    } catch (_: ClassCastException) {
        null
    }

    /** The boot the task last started in, or null for a start an older version recorded. */
    fun sharingBoot(prefs: SharedPreferences): Int? = int(prefs, SHARING_BOOT)

    fun endedBySystemBoot(prefs: SharedPreferences): Int? = int(prefs, ENDED_BY_SYSTEM_BOOT)

    /** The exit records at the task start, or null when they could not be read. */
    fun knownExits(prefs: SharedPreferences): Set<String>? = try {
        prefs.getStringSet(KNOWN_EXITS, null)
    } catch (_: ClassCastException) {
        null
    }

    /**
     * The [ExitRecord.key]s of the update kills [stopVerdict] took for an
     * update's since the task start; missing or unreadable reads as none, so
     * such a record older than the install reads UNKNOWN.
     */
    fun updateKills(prefs: SharedPreferences): Set<String> = try {
        prefs.getStringSet(UPDATE_KILLS, null).orEmpty()
    } catch (_: ClassCastException) {
        emptySet()
    }

    /** [stopVerdict] over this file's state and the live reads [UserStop.read] passes in. */
    fun stopRead(
        prefs: SharedPreferences,
        sdk: Int,
        bootNow: Int,
        exits: List<ExitRecord>?,
        installedAtMs: Long?,
    ): StopRead = stopVerdict(
        userStopped = userStopped(prefs),
        stopUnproven = stopUnproven(prefs),
        sdk = sdk,
        startedAtMs = sharingStartedAt(prefs),
        startPid = sharingPid(prefs),
        startBoot = sharingBoot(prefs),
        bootNow = bootNow,
        aliveAtShutdown = aliveAtShutdown(prefs),
        endedBySystemBoot = endedBySystemBoot(prefs),
        knownExits = knownExits(prefs),
        exits = exits,
        installedAtMs = installedAtMs,
        acceptedUpdateKills = updateKills(prefs),
    )

    /** A missing or unreadable latch reads as nothing notified: a notice only asks. */
    fun noticeCauses(prefs: SharedPreferences): Int = int(prefs, NOTICE_CAUSES) ?: 0

    fun setUserStopped(prefs: SharedPreferences) {
        prefs.edit().putBoolean(USER_STOPPED, true).commit()
    }

    fun setStopUnproven(prefs: SharedPreferences) {
        prefs.edit().putBoolean(STOP_UNPROVEN, true).commit()
    }

    fun setAliveAtShutdown(prefs: SharedPreferences) {
        prefs.edit().putBoolean(ALIVE_AT_SHUTDOWN, true).commit()
    }

    fun setEndedBySystemBoot(prefs: SharedPreferences, boot: Int) {
        prefs.edit().putInt(ENDED_BY_SYSTEM_BOOT, boot).commit()
    }

    fun setUpdateKills(prefs: SharedPreferences, keys: Set<String>) {
        val editor = prefs.edit()
        if (keys.isEmpty()) editor.remove(UPDATE_KILLS) else editor.putStringSet(UPDATE_KILLS, keys)
        editor.commit()
    }

    /**
     * Every bring-up of the service uses both proofs up: a Stop of a service
     * that started but has not yet recorded its task must not read as a task
     * that outlived its boot.
     */
    fun clearProofs(prefs: SharedPreferences) {
        prefs.edit().putBoolean(ALIVE_AT_SHUTDOWN, false).remove(ENDED_BY_SYSTEM_BOOT).commit()
    }

    /**
     * One commit, so no reader sees the new start beside an old latch or
     * proof. The causes still held stay notified; a refused start and "cannot
     * tell" end with the start.
     */
    fun recordTaskStart(
        prefs: SharedPreferences,
        pid: Int,
        nowMs: Long,
        bootCount: Int,
        knownExits: Set<String>?,
        heldCauses: Int,
    ) {
        val editor = prefs.edit()
            .putBoolean(USER_STOPPED, false)
            .putBoolean(STOP_UNPROVEN, false)
            .putBoolean(ALIVE_AT_SHUTDOWN, false)
            .remove(ENDED_BY_SYSTEM_BOOT)
            .remove(UPDATE_KILLS)
            .putInt(SHARING_PID, pid)
            .putLong(SHARING_STARTED_AT, nowMs)
            .putInt(SHARING_BOOT, bootCount)
            .putInt(NOTICE_CAUSES, noticeCauses(prefs) and heldCauses)
        if (knownExits != null) editor.putStringSet(KNOWN_EXITS, knownExits) else editor.remove(KNOWN_EXITS)
        editor.commit()
    }

    /** Forgets the notified grant causes [held] no longer contains; commits only a change. */
    fun observe(prefs: SharedPreferences, held: Int) {
        val latched = noticeCauses(prefs)
        val observed = observedLatch(latched, held)
        if (observed != latched) prefs.edit().putInt(NOTICE_CAUSES, observed).commit()
    }

    /**
     * The one gate on the resume notice: [post] runs only when [owed] holds a
     * cause not notified yet, and only a notice it reports posted is recorded,
     * so one Android did not show is owed again.
     */
    fun claimNotice(prefs: SharedPreferences, owed: Int, post: () -> Boolean): Boolean {
        val latched = noticeCauses(prefs)
        if (!noticeOwed(owed, latched) || !post()) return false
        prefs.edit().putInt(NOTICE_CAUSES, latched or owed).commit()
        return true
    }

    /**
     * Persists [stop] for every later run, whichever component read it first:
     * a latched verdict also cancels the background catch-up and the
     * watchdog, so nothing of Haven runs again until a task start re-arms
     * them. [cancel] cancels one unique work name.
     */
    fun enforce(prefs: SharedPreferences, stop: StopRead, bootNow: Int, cancel: (String) -> Unit) {
        if (stop.endedBySystem) setEndedBySystemBoot(prefs, bootNow)
        stop.updateKills?.let { setUpdateKills(prefs, it) }
        if (!stop.latched) return
        if (stop.verdict == StopVerdict.STOPPED && !userStopped(prefs)) setUserStopped(prefs)
        if (stop.verdict == StopVerdict.UNKNOWN && !stopUnproven(prefs)) setStopUnproven(prefs)
        cancel(CatchupStopGate.UNIQUE_NAME)
        cancel(ResumeWatchdog.UNIQUE_NAME)
    }

    private fun bool(prefs: SharedPreferences, key: String): Boolean = try {
        prefs.getBoolean(key, false)
    } catch (_: ClassCastException) {
        false
    }

    private fun int(prefs: SharedPreferences, key: String): Int? = try {
        if (prefs.contains(key)) prefs.getInt(key, 0) else null
    } catch (_: ClassCastException) {
        null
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
