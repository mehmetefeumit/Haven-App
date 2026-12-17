package com.oblivioustech.haven

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Process
import androidx.core.content.ContextCompat

/**
 * Proof, written at a framework shutdown (power menu, low battery, an OTA
 * reboot), that the sharing task this process recorded was still running
 * then, so no Stop came before the shutdown and the next boot may resume it
 * ([stopVerdict]). A process the user stopped is dead and receives nothing;
 * an abrupt power loss sends nothing either, and the boot then starts nothing.
 *
 * Registered at every task start and unregistered at its end
 * ([BackgroundLocation.ServiceEngine]): since Android 9 `ACTION_SHUTDOWN`
 * reaches no manifest receiver. Not exported (only the system sends it); on
 * the main looper, as every other writer of [ResumeState]; at
 * `SYSTEM_HIGH_PRIORITY - 1`, so up to Android 13, where the broadcast is
 * ordered under one 10 s limit for every receiver, Haven is near the front.
 * Logs nothing (Security Rule 15).
 */
object ShutdownProof {
    private var receiver: BroadcastReceiver? = null

    fun register(context: Context, startedAtMs: Long) {
        unregister(context)
        val proof = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                if (intent.action != Intent.ACTION_SHUTDOWN) return
                val state = ResumeState.open(context)
                val own = proofIsOwn(
                    ResumeState.sharingPid(state),
                    ResumeState.sharingStartedAt(state),
                    Process.myPid(),
                    startedAtMs,
                )
                if (own) ResumeState.setAliveAtShutdown(state)
            }
        }
        val filter = IntentFilter(Intent.ACTION_SHUTDOWN).apply {
            priority = IntentFilter.SYSTEM_HIGH_PRIORITY - 1
        }
        ContextCompat.registerReceiver(context, proof, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
        receiver = proof
    }

    fun unregister(context: Context) {
        receiver?.let { context.unregisterReceiver(it) }
        receiver = null
    }
}
