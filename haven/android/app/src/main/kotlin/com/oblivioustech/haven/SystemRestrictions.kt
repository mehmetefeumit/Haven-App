package com.oblivioustech.haven

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build

/**
 * `systemRestrictions` on the UI engine's `haven.app/background_location`:
 * what Android itself does to Haven in the background, for the Diagnostic
 * report. A flag, closed tokens and an age in whole seconds; never an exit's
 * description, pid, process name or instant (Security Rule 15). Logs nothing.
 */
fun systemRestrictions(context: Context): Map<String, Any?> {
    val manager = context.getSystemService(ActivityManager::class.java)
    // Read inside the guard: ApplicationExitInfo is API 30 (Lint NewApi).
    val lastExit = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        manager?.getHistoricalProcessExitReasons(context.packageName, 0, 1)?.firstOrNull()?.let {
            exitReasonToken(it.reason) to ageSecs(System.currentTimeMillis(), it.timestamp)
        }
    } else {
        null
    }
    return mapOf(
        "backgroundRestricted" to if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            manager?.isBackgroundRestricted
        } else {
            null
        },
        "lastExitReason" to lastExit?.first,
        "lastExitAgeSecs" to lastExit?.second,
        "forceStopped" to if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            manager?.getHistoricalProcessStartReasons(1)?.firstOrNull()?.wasForceStopped()
        } else {
            null
        },
    )
}

/**
 * [reason] as one closed token. `user-stopped` is Android's
 * `REASON_USER_STOPPED`, a stop of the device user Haven ran as; the Task
 * Manager's "Stop" and a force stop both read `user-requested`, and from
 * Android 14 so does an update's kill when the replace broadcast's force stop
 * reaches the process first ([isUpdateKill]).
 */
fun exitReasonToken(reason: Int): String = when (reason) {
    ApplicationExitInfo.REASON_LOW_MEMORY -> "low-memory"
    ApplicationExitInfo.REASON_USER_STOPPED -> "user-stopped"
    ApplicationExitInfo.REASON_USER_REQUESTED -> "user-requested"
    ApplicationExitInfo.REASON_CRASH, ApplicationExitInfo.REASON_CRASH_NATIVE -> "crash"
    ApplicationExitInfo.REASON_ANR -> "anr"
    ApplicationExitInfo.REASON_SIGNALED -> "signaled"
    ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE -> "excessive-resource-usage"
    ApplicationExitInfo.REASON_PERMISSION_CHANGE -> "permission-change"
    ApplicationExitInfo.REASON_PACKAGE_UPDATED,
    ApplicationExitInfo.REASON_PACKAGE_STATE_CHANGE -> "package-updated"
    ApplicationExitInfo.REASON_FREEZER -> "freezer"
    ApplicationExitInfo.REASON_EXIT_SELF -> "exit-self"
    else -> "other"
}

/** Whole seconds from [thenMs] to [nowMs], never negative (a clock set back). */
fun ageSecs(nowMs: Long, thenMs: Long): Long = ((nowMs - thenMs) / 1000).coerceAtLeast(0)
