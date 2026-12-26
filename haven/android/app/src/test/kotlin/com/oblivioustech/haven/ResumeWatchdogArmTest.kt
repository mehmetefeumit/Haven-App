package com.oblivioustech.haven

import android.annotation.SuppressLint
import android.app.job.JobInfo
import android.app.job.JobScheduler
import android.content.Context
import android.os.Looper
import androidx.work.Clock
import androidx.work.Configuration
import androidx.work.WorkInfo
import androidx.work.Worker
import androidx.work.WorkerFactory
import androidx.work.WorkerParameters
import androidx.work.impl.StartStopToken
import androidx.work.impl.WorkDatabase
import androidx.work.impl.WorkLauncherImpl
import androidx.work.impl.WorkManagerImpl
import androidx.work.impl.background.systemjob.SystemJobScheduler
import androidx.work.impl.model.WorkGenerationalId
import androidx.work.impl.model.WorkSpec
import androidx.work.impl.utils.taskexecutor.WorkManagerTaskExecutor
import java.util.concurrent.Executor
import java.util.concurrent.TimeUnit
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/**
 * The watchdog is armed at every start of the sharing task, so a task start
 * must leave it with a JobScheduler job even when a kill took the last one,
 * and must not push a healthy one's next run back.
 *
 * A real WorkManager 2.11.2 on Robolectric's JobScheduler: the kill this
 * guards against lands between two of its transactions (CI run 51654857302),
 * which no fake of WorkManager would reproduce. GreedyScheduler is left out:
 * it only runs work inside a live process, and what the kill loses is the
 * JobScheduler job, which is all that brings the watchdog back after one.
 * Android 13: from 14 WorkManager schedules into a JobScheduler namespace,
 * and Robolectric's shadow keeps no namespace's jobs past the call that made
 * them; nothing this test reads differs below 14.
 */
@SuppressLint("RestrictedApi")
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
class ResumeWatchdogArmTest {
    private val context: Context = RuntimeEnvironment.getApplication()
    private var nowMs = 1_800_000_000_000L
    private val direct = Executor { it.run() }
    private val configuration = Configuration.Builder()
        .setClock(Clock { nowMs })
        .setExecutor(direct)
        .setTaskExecutor(direct)
        // BootResume.watch reads platform state this test does not model;
        // only the body of a run is replaced, never how WorkManager runs it.
        .setWorkerFactory(object : WorkerFactory() {
            override fun createWorker(
                appContext: Context,
                workerClassName: String,
                workerParameters: WorkerParameters,
            ) = object : Worker(appContext, workerParameters) {
                override fun doWork() = Result.success()
            }
        })
        .build()
    private val taskExecutor = WorkManagerTaskExecutor(direct)
    private val database = WorkDatabase.create(context, taskExecutor.serialTaskExecutor, configuration.clock, true)
    private lateinit var workManager: WorkManagerImpl

    /** What a new app process does: open the database its last one left, run WorkManager's own start-up repair. */
    private fun startProcess() {
        workManager = WorkManagerImpl(
            context,
            configuration,
            taskExecutor,
            database,
            schedulersCreator = { ctx, cfg, _, db, _, _ -> listOf(SystemJobScheduler(ctx, db, cfg)) },
        )
        WorkManagerImpl.setDelegate(workManager)
    }

    @After
    fun tearDown() {
        WorkManagerImpl.setDelegate(null)
        database.close()
    }

    private fun watchdog(): WorkSpec {
        val dao = database.workSpecDao()
        val id = dao.getWorkSpecIdAndStatesForName(ResumeWatchdog.UNIQUE_NAME).single().id
        return dao.getWorkSpec(id)!!
    }

    private fun systemId(spec: WorkSpec) =
        database.systemIdInfoDao().getSystemIdInfo(WorkGenerationalId(spec.id, spec.generation))

    // WorkManager's own extras (SystemJobInfoConverter), so a job counts only
    // if it would start this generation of the work.
    private fun jobsFor(spec: WorkSpec): List<JobInfo> =
        context.getSystemService(JobScheduler::class.java)
            .allPendingJobs
            .filter {
                it.extras.getString("EXTRA_WORK_SPEC_ID") == spec.id &&
                    it.extras.getInt("EXTRA_WORK_SPEC_GENERATION") == spec.generation
            }

    @Test
    fun aTaskStartRegistersAgainAWatchdogJobThatAKillMidRescheduleLost() {
        startProcess()
        ResumeWatchdog.arm(context)
        val armed = watchdog()
        assertEquals(1, jobsFor(armed).size)

        // A post-run reschedule first cancels the job, dropping its
        // SystemIdInfo, then commits the work as schedule-requested in one
        // transaction and writes the new SystemIdInfo and job in a second.
        // The kill lands between the two, which is where this leaves it.
        workManager.schedulers.forEach { it.cancel(armed.id) }
        startProcess()

        val orphan = watchdog()
        assertEquals(WorkInfo.State.ENQUEUED, orphan.state)
        assertNotEquals(WorkSpec.SCHEDULE_NOT_REQUESTED_YET, orphan.scheduleRequestedAt)
        assertNull(systemId(orphan))
        assertTrue("WorkManager's start-up repair left the orphan alone", jobsFor(orphan).isEmpty())

        ResumeWatchdog.arm(context)

        val rearmed = watchdog()
        assertEquals(orphan.id, rearmed.id)
        assertEquals(WorkInfo.State.ENQUEUED, rearmed.state)
        assertNotNull(systemId(rearmed))
        assertEquals(1, jobsFor(rearmed).size)
    }

    @Test
    fun aTaskStartLeavesAHealthyWatchdogsNextRunWhereItWas() {
        startProcess()
        ResumeWatchdog.arm(context)
        val first = watchdog()
        // One period, through WorkManager's own run and reschedule, so the
        // next run is a full period out rather than due at once.
        WorkLauncherImpl(workManager.processor, workManager.workTaskExecutor)
            .startWork(StartStopToken(WorkGenerationalId(first.id, first.generation)))
        shadowOf(Looper.getMainLooper()).idle()
        val ran = watchdog()
        assertEquals(1, ran.periodCount)
        val nextRunMs = ran.calculateNextRunTime()
        val registeredAtMs = nowMs
        assertEquals(registeredAtMs + TimeUnit.MINUTES.toMillis(15), nextRunMs)
        val healthy = jobsFor(ran).single()

        nowMs += TimeUnit.MINUTES.toMillis(7)
        ResumeWatchdog.arm(context)

        val rearmed = watchdog()
        assertEquals(ran.id, rearmed.id)
        assertEquals(ran.lastEnqueueTime, rearmed.lastEnqueueTime)
        assertEquals(ran.periodCount, rearmed.periodCount)
        assertEquals(nextRunMs, rearmed.calculateNextRunTime())
        // A job's latency counts from when it was registered: the job left in
        // place from the run's end, one registered again from now.
        val job = jobsFor(rearmed).single()
        val firesAtMs = if (job === healthy) registeredAtMs + job.minLatencyMillis else nowMs + job.minLatencyMillis
        assertEquals(nextRunMs, firesAtMs)
    }
}
