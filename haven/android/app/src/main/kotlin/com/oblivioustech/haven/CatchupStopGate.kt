package com.oblivioustech.haven

import android.content.Context
import android.os.Handler
import android.os.Looper
import androidx.work.ListenableWorker
import androidx.work.WorkerFactory
import androidx.work.WorkerParameters
import dev.fluttercommunity.workmanager.BackgroundWorker

/**
 * WorkManager's worker factory ([HavenApplication]'s configuration, the
 * default initializer removed in the manifest). Every run of the plugin's
 * Dart worker — the background catch-up, its only use — is declined after the
 * user's Stop, and wherever Haven cannot tell ([UserStop.read]), before any
 * Flutter engine, Dart or Rust starts, so no relay is reached (owner-directed
 * 2026-12-12). Every other worker, and every run the read clears, gets the
 * default factory. Logs nothing (Security Rule 15).
 */
class CatchupStopGate : WorkerFactory() {
    override fun createWorker(
        appContext: Context,
        workerClassName: String,
        workerParameters: WorkerParameters,
    ): ListenableWorker? {
        declineAfterStop(workerClassName, { UserStop.read(appContext) }) {
            Handler(Looper.getMainLooper()).post { UserStop.enforce(appContext) }
        }
        return null
    }

    companion object {
        /** Twin of Dart's `kBackgroundCatchupTaskName`, the plugin's unique work name (guard 14r). */
        const val UNIQUE_NAME = "haven.background_catchup"

        /** The class every plugin WorkSpec names; a rename fails compilation here. */
        val WORKER_CLASS: String = BackgroundWorker::class.java.name
    }
}

/**
 * The documented way for a factory to refuse a run: throw, and WorkManager
 * creates no worker (a substitute worker class would break `createWorker`'s
 * contract). [enforce] is queued first, to latch the verdict and cancel the
 * work on the main looper ([UserStop.enforce]); [read] runs only for the
 * plugin's worker.
 */
fun declineAfterStop(workerClassName: String, read: () -> StopRead, enforce: () -> Unit) {
    if (workerClassName != CatchupStopGate.WORKER_CLASS || read().verdict == StopVerdict.NONE) return
    enforce()
    throw CatchupDeclined()
}

/** No message: WorkManager logs only that the plugin's worker class was not created. */
class CatchupDeclined : IllegalStateException()
