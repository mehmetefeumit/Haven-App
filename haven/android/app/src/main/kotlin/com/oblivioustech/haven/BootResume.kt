package com.oblivioustech.haven

import android.Manifest
import android.app.Activity
import android.app.ActivityManager
import android.app.Application
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.core.content.ContextCompat
import androidx.work.WorkManager
import com.pravera.flutter_foreground_task.PreferencesKey
import com.pravera.flutter_foreground_task.models.ForegroundServiceAction
import com.pravera.flutter_foreground_task.models.ForegroundServiceStatus
import com.pravera.flutter_foreground_task.models.NotificationContent
import com.pravera.flutter_foreground_task.service.ForegroundService
import com.pravera.flutter_foreground_task.service.ForegroundServiceManager

/** The location grants the resume rule reads, live from the OS. */
object LocationGrants {
    fun foreground(context: Context): Boolean = foreground { granted(context, it) }

    fun foreground(granted: (String) -> Boolean): Boolean =
        granted(Manifest.permission.ACCESS_FINE_LOCATION) ||
            granted(Manifest.permission.ACCESS_COARSE_LOCATION)

    val backgroundRequired: Boolean
        get() = backgroundRequired(Build.VERSION.SDK_INT)

    /** Android 10 has no while-in-use restriction on a location service. */
    fun backgroundRequired(sdk: Int): Boolean = sdk >= Build.VERSION_CODES.R

    fun background(context: Context): Boolean =
        background(Build.VERSION.SDK_INT) { granted(context, it) }

    fun background(sdk: Int, granted: (String) -> Boolean): Boolean =
        !backgroundRequired(sdk) || granted(Manifest.permission.ACCESS_BACKGROUND_LOCATION)

    fun granted(context: Context, permission: String): Boolean =
        ContextCompat.checkSelfPermission(context, permission) ==
            PackageManager.PERMISSION_GRANTED
}

/** Applies [decideResume] at a boot or an app update, and at every [ResumeWatchdog] run. */
object BootResume {
    fun run(context: Context) {
        resume(context, watchdog = false)
    }

    /** One watchdog run; false when the watchdog should cancel its own work. */
    fun watch(context: Context): Boolean = resume(context, watchdog = true)

    private fun resume(context: Context, watchdog: Boolean): Boolean {
        val stop = UserStop.enforce(context)
        val prefs = HavenPrefs.open(context)
        val sharingOn = HavenPrefs.sharingOn(prefs)
        val serviceStopped = ForegroundServiceStatus.getData(context).isCorrectlyStopped()
        val disclosureCurrent = HavenPrefs.resumeDisclosureAccepted(prefs)
        val locationGranted = LocationGrants.foreground(context)
        val backgroundGranted = LocationGrants.background(context)
        val held = resumeCauses(
            disclosureCurrent,
            locationGranted,
            LocationGrants.backgroundRequired,
            backgroundGranted,
        )
        ResumeState.observe(ResumeState.open(context), held)
        val stopUnknown = stop.verdict == StopVerdict.UNKNOWN
        val decision = decideResume(
            uiVisible = UiVisibility.visible,
            serviceRunning = ForegroundService.isRunningServiceState.value,
            serviceStopped = serviceStopped,
            userStopped = stop.verdict == StopVerdict.STOPPED,
            stopUnknown = stopUnknown,
            sharingOn = sharingOn,
            disclosureCurrent = disclosureCurrent,
            locationGranted = locationGranted,
            backgroundRequired = LocationGrants.backgroundRequired,
            backgroundGranted = backgroundGranted,
        )
        when (resumeAction(decision, watchdog, sharingOn, serviceStopped, stop.latched, stopUnknown)) {
            ResumeAction.START -> start(context)
            ResumeAction.NOTIFY -> postNotice(context, owedCauses(stopUnknown, held))
            ResumeAction.NOTHING -> Unit
            ResumeAction.DISARM -> return false
        }
        return true
    }

    /** `Settings.Global.BOOT_COUNT`, documented since API 24; [BOOT_UNREADABLE] when unreadable. */
    fun bootCount(context: Context): Int =
        Settings.Global.getInt(context.contentResolver, Settings.Global.BOOT_COUNT, BOOT_UNREADABLE)

    /** The grant causes that hold now, read live. */
    fun currentCauses(context: Context): Int = resumeCauses(
        disclosureCurrent = HavenPrefs.resumeDisclosureAccepted(HavenPrefs.open(context)),
        locationGranted = LocationGrants.foreground(context),
        backgroundRequired = LocationGrants.backgroundRequired,
        backgroundGranted = LocationGrants.background(context),
    )

    /** The Dart gate refused a system start: the notice for the causes it has, once each. */
    fun postRefusedStartNotice(context: Context) {
        postNotice(context, refusedStartCauses(currentCauses(context)))
    }

    private fun postNotice(context: Context, owed: Int) {
        ResumeState.claimNotice(ResumeState.open(context), owed) { ResumeNotice.post(context) }
    }

    /**
     * Records the status the plugin's own stop writes, for a service that is
     * not running. Haven's stop of a service that already died (location
     * revoked, a refused sticky restart) leaves the last start's status, and
     * the next boot would then read sharing Haven still wants and post a
     * notice, to a user who may since have deleted their identity.
     */
    fun markStopped(context: Context) {
        if (ForegroundService.isRunningServiceState.value) return
        ForegroundServiceStatus.setData(context, ForegroundServiceAction.API_STOP)
    }

    /**
     * Repaints a running service's notification with the "sharing" text, for
     * a system start the gate let run. A sticky restart shows the last text
     * saved, which may read "Haven is open" or "paused", both false for a
     * service nobody opened; a boot or watchdog start already wrote this text
     * ([start]), and the same text is not redrawn.
     */
    fun repaintSharing(context: Context) {
        val text = sharingText(context)
        if (NotificationContent.getData(context).text == text) return
        try {
            ForegroundServiceManager().update(
                context,
                mapOf(PreferencesKey.NOTIFICATION_CONTENT_TEXT to text),
            )
        } catch (_: Exception) {
            // The service stopped meanwhile: there is nothing left to repaint.
        }
    }

    private fun sharingText(context: Context): String =
        ResumeNotice.localized(context).getString(R.string.fgs_notification_sharing)

    /**
     * The plugin's own `RebootReceiver` start, so the task sees
     * `TaskStarter.system`. The stored notification text is repainted first,
     * for the reason [repaintSharing] gives.
     */
    private fun start(context: Context) {
        try {
            NotificationContent.updateData(
                context,
                mapOf(PreferencesKey.NOTIFICATION_CONTENT_TEXT to sharingText(context)),
            )
            ForegroundServiceStatus.setData(context, ForegroundServiceAction.REBOOT)
            ContextCompat.startForegroundService(
                context,
                Intent(context, ForegroundService::class.java),
            )
            // The service cannot come up before this main-looper task ends,
            // so no Stop of it can precede the clear.
            ResumeState.clearProofs(ResumeState.open(context))
            // An older notice is about a stop this start ends. Cancelled only
            // once the start is made, so a refused one leaves it in place.
            ResumeNotice.cancel(context)
        } catch (_: Exception) {
            // A restricted battery bucket, Android 12+'s background-start
            // limit (a watchdog run without the battery-optimization
            // exemption) or an OEM refusal: tell the user rather than leave
            // sharing silently stopped.
            postNotice(context, ResumeCause.START_REFUSED)
        }
    }
}

/**
 * The one reading of whether the user stopped sharing ([stopVerdict]), for
 * the boot and update runs, the watchdog and the background catch-up's own
 * runs ([CatchupStopGate]), so whichever runs first after a Stop, a reboot or
 * an update reaches the same answer. No callback reaches Haven at a Stop.
 */
object UserStop {
    /** Any thread; writes nothing. */
    fun read(context: Context): StopRead = ResumeState.stopRead(
        ResumeState.open(context),
        sdk = Build.VERSION.SDK_INT,
        bootNow = BootResume.bootCount(context),
        exits = exits(context),
        installedAtMs = installedAt(context),
    )

    /**
     * Main looper only, where a task start records itself: a read taken
     * before a user's start can then never latch or cancel after it.
     */
    fun enforce(context: Context): StopRead {
        val stop = read(context)
        ResumeState.enforce(ResumeState.open(context), stop, BootResume.bootCount(context)) {
            WorkManager.getInstance(context).cancelUniqueWork(it)
        }
        return stop
    }

    /** What [ExitRecord.key] names for every exit record that exists now, or null when unreadable. */
    fun exitKeys(context: Context): Set<String>? = exits(context)?.map { it.key }?.toSet()

    /**
     * The package's exit records (none below Android 11), or null when the
     * read failed. Each description is compared here ([isUpdateKill]) and
     * dropped: it never leaves this read (Security Rule 15).
     */
    private fun exits(context: Context): List<ExitRecord>? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return emptyList()
        return try {
            context.getSystemService(ActivityManager::class.java)
                ?.getHistoricalProcessExitReasons(context.packageName, 0, 0)
                ?.map {
                    val updateKill = isUpdateKill(it.reason, it.description, context.packageName)
                    ExitRecord(it.pid, it.timestamp, it.reason, updateKill)
                }
        } catch (_: RuntimeException) {
            null
        }
    }

    /** When the installed version was installed, or null when unreadable. */
    private fun installedAt(context: Context): Long? = try {
        val pm = context.packageManager
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            pm.getPackageInfo(context.packageName, PackageManager.PackageInfoFlags.of(0))
        } else {
            @Suppress("DEPRECATION")
            pm.getPackageInfo(context.packageName, 0)
        }.lastUpdateTime
    } catch (_: PackageManager.NameNotFoundException) {
        null
    }
}

/** [backgroundSendsPermitted] over the inputs [BootResume] reads, live at every call. */
object BackgroundSends {
    /** Writes nothing: [UserStop.read], never `enforce`. */
    fun permitted(context: Context): Boolean = permitted(
        stop = { UserStop.read(context) },
        service = { ForegroundServiceStatus.getData(context) },
        prefs = { HavenPrefs.open(context) },
        sdk = Build.VERSION.SDK_INT,
        granted = { LocationGrants.granted(context, it) },
    )

    /** The answer over the raw reads, for the JVM tests. A read that throws is a no. */
    fun permitted(
        stop: () -> StopRead,
        service: () -> ForegroundServiceStatus,
        prefs: () -> SharedPreferences,
        sdk: Int,
        granted: (String) -> Boolean,
    ): Boolean = try {
        val stored = prefs()
        backgroundSendsPermitted(
            stop = stop().verdict,
            serviceStopped = service().isCorrectlyStopped(),
            sharingOn = HavenPrefs.sharingOn(stored),
            disclosureCurrent = HavenPrefs.resumeDisclosureAccepted(stored),
            locationGranted = LocationGrants.foreground(granted),
            backgroundRequired = LocationGrants.backgroundRequired(sdk),
            backgroundGranted = LocationGrants.background(sdk, granted),
        )
    } catch (_: Exception) {
        false
    }
}

/**
 * Whether any Haven activity is started (visible). Counted on the main looper,
 * where the boot receiver and the watchdog's decision also run, so the count
 * needs no synchronization.
 */
object UiVisibility : Application.ActivityLifecycleCallbacks {
    private var started = 0

    val visible: Boolean
        get() = started > 0

    override fun onActivityStarted(activity: Activity) {
        started += 1
    }

    override fun onActivityStopped(activity: Activity) {
        started = (started - 1).coerceAtLeast(0)
    }

    override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit

    override fun onActivityResumed(activity: Activity) = Unit

    override fun onActivityPaused(activity: Activity) = Unit

    override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit

    override fun onActivityDestroyed(activity: Activity) = Unit
}
