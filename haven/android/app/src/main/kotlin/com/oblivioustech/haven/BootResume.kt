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
import androidx.core.content.ContextCompat
import com.pravera.flutter_foreground_task.PreferencesKey
import com.pravera.flutter_foreground_task.models.ForegroundServiceAction
import com.pravera.flutter_foreground_task.models.ForegroundServiceStatus
import com.pravera.flutter_foreground_task.models.NotificationContent
import com.pravera.flutter_foreground_task.service.ForegroundService
import com.pravera.flutter_foreground_task.service.ForegroundServiceManager

/** The location grants the resume rule reads, live from the OS. */
object LocationGrants {
    fun foreground(context: Context): Boolean =
        granted(context, Manifest.permission.ACCESS_FINE_LOCATION) ||
            granted(context, Manifest.permission.ACCESS_COARSE_LOCATION)

    /** Android 10 has no while-in-use restriction on a location service. */
    val backgroundRequired: Boolean
        get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R

    fun background(context: Context): Boolean =
        !backgroundRequired ||
            granted(context, Manifest.permission.ACCESS_BACKGROUND_LOCATION)

    private fun granted(context: Context, permission: String): Boolean =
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
        val prefs = HavenPrefs.open(context)
        val sharingOn = HavenPrefs.sharingOn(prefs)
        val serviceStopped = ForegroundServiceStatus.getData(context).isCorrectlyStopped()
        val state = ResumeState.open(context)
        val userStopped = userStopped(context, state)
        val decision = decideResume(
            uiVisible = UiVisibility.visible,
            serviceRunning = ForegroundService.isRunningServiceState.value,
            serviceStopped = serviceStopped,
            userStopped = userStopped,
            sharingOn = sharingOn,
            disclosureCurrent = HavenPrefs.resumeDisclosureAccepted(prefs),
            locationGranted = LocationGrants.foreground(context),
            backgroundRequired = LocationGrants.backgroundRequired,
            backgroundGranted = LocationGrants.background(context),
        )
        val noticePosted = ResumeState.noticePosted(state)
        val action = resumeAction(decision, watchdog, sharingOn, serviceStopped, userStopped, noticePosted)
        when (action) {
            ResumeAction.START -> start(context, noticeOwed(watchdog, noticePosted))
            ResumeAction.NOTIFY -> postNotice(context)
            ResumeAction.NOTHING -> Unit
            ResumeAction.DISARM -> return false
        }
        return true
    }

    /**
     * Whether the user stopped sharing: latched by an earlier run, or read now
     * from Android's exit record of the process that last started the task,
     * and then latched. No callback reaches Haven at the stop, and Android
     * writes exit records to disk up to 30 minutes late, so a reboot soon after
     * it can lose the record; the latch keeps what a run before it saw. A
     * failed read counts as no stop.
     */
    private fun userStopped(context: Context, state: SharedPreferences): Boolean {
        if (ResumeState.userStopped(state)) return true
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return false
        val pid = ResumeState.sharingPid(state) ?: return false
        val exit = try {
            context.getSystemService(ActivityManager::class.java)
                ?.getHistoricalProcessExitReasons(context.packageName, pid, 1)
                ?.firstOrNull()
        } catch (_: RuntimeException) {
            return false
        }
        val updateRecordedApart = Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE
        val stopped = userStoppedSharing(
            exitReason = exit?.reason,
            exitAtMs = exit?.timestamp,
            startedAtMs = ResumeState.sharingStartedAt(state),
            installedAtMs = if (updateRecordedApart) null else installedAt(context),
            updateRecordedApart = updateRecordedApart,
        )
        if (!stopped) return false
        ResumeState.setUserStopped(state)
        return true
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

    /** Posts the resume notice and, when it was posted, records it for this stop. */
    fun postNotice(context: Context) {
        if (ResumeNotice.post(context)) {
            ResumeState.setNoticePosted(ResumeState.open(context))
        }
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
    private fun start(context: Context, noticeOwed: Boolean) {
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
            // An older notice is about a stop this start ends. Cancelled only
            // once the start is made, so a refused one leaves it in place.
            ResumeNotice.cancel(context)
        } catch (_: Exception) {
            // A restricted battery bucket, Android 12+'s background-start
            // limit (a watchdog run without the battery-optimization
            // exemption) or an OEM refusal: tell the user rather than leave
            // sharing silently stopped.
            if (noticeOwed) postNotice(context)
        }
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
