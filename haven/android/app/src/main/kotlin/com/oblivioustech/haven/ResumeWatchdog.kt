package com.oblivioustech.haven

import android.content.Context
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.PeriodicWorkRequest
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Restarts background sharing that should be running and is not, by the boot
 * path's rule ([BootResume.watch]): after a kill Android does not follow with
 * a restart. A user's stop is honoured, never undone: Android 13+'s Task
 * Manager "Stop" gives Haven no callback and keeps this job, so the first run
 * of any Haven component that reads the stop ([UserStop]) latches it and
 * cancels this work and the background catch-up; this run then posts nothing.
 * Where Haven cannot tell whether the user stopped it, it starts nothing
 * either and leaves the notice to the next boot or update run.
 *
 * Periodic work at WorkManager's 15-minute minimum and with no constraint: the
 * restart needs none, and one would only delay it. Armed at every start of the
 * sharing task ([BackgroundLocation.ServiceEngine]); cancelled by the opt-out's
 * and the identity deletion's `Workmanager().cancelAll()`, by a latched stop
 * verdict, and by its own run once sharing is off or the plugin status reads
 * API_STOP (a stop Haven made, the gate's refusal of a system start included).
 * From the background, Android 12+ lets it start the service only with the
 * battery-optimization exemption; without it the run posts the resume notice,
 * once until sharing next starts. A force stop removes its job with every
 * other, by design. Logs nothing (Security Rule 15).
 */
class ResumeWatchdog(context: Context, params: WorkerParameters) :
    CoroutineWorker(context, params) {

    // The decision reads main-looper state (UiVisibility, the plugin's running
    // flag), as the boot receiver does; CoroutineWorker otherwise runs it on
    // Dispatchers.Default.
    override suspend fun doWork(): Result = withContext(Dispatchers.Main) {
        if (!BootResume.watch(applicationContext)) {
            WorkManager.getInstance(applicationContext).cancelUniqueWork(UNIQUE_NAME)
        }
        Result.success()
    }

    companion object {
        const val UNIQUE_NAME = "haven.resume_watchdog"

        /**
         * UPDATE, not KEEP: registers again a job WorkManager lost to a kill
         * mid-schedule, without moving the next run.
         */
        fun arm(context: Context) {
            WorkManager.getInstance(context).enqueueUniquePeriodicWork(
                UNIQUE_NAME,
                ExistingPeriodicWorkPolicy.UPDATE,
                PeriodicWorkRequest.Builder(
                    ResumeWatchdog::class.java,
                    PeriodicWorkRequest.MIN_PERIODIC_INTERVAL_MILLIS,
                    TimeUnit.MILLISECONDS,
                ).build(),
            )
        }
    }
}
