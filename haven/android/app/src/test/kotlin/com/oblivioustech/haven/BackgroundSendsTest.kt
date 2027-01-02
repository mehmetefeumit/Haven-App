package com.oblivioustech.haven

import android.Manifest
import android.content.ContextWrapper
import android.content.SharedPreferences
import com.oblivioustech.haven.background_sends.BackgroundSendsPlugin
import com.pravera.flutter_foreground_task.models.ForegroundServiceAction
import com.pravera.flutter_foreground_task.models.ForegroundServiceStatus
import io.flutter.embedding.engine.plugins.FlutterPlugin
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.StandardMethodCodec
import java.nio.ByteBuffer
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** "May the background send?": exactly while the user's choices let sharing start again by itself. */
class BackgroundSendsTest {
    /** Everything allowed: the one kind of input that permits. */
    private fun permitted(
        stop: StopVerdict = StopVerdict.NONE,
        serviceStopped: Boolean = false,
        sharingOn: Boolean = true,
        disclosureCurrent: Boolean = true,
        locationGranted: Boolean = true,
        backgroundRequired: Boolean = true,
        backgroundGranted: Boolean = true,
    ) = backgroundSendsPermitted(
        stop = stop,
        serviceStopped = serviceStopped,
        sharingOn = sharingOn,
        disclosureCurrent = disclosureCurrent,
        locationGranted = locationGranted,
        backgroundRequired = backgroundRequired,
        backgroundGranted = backgroundGranted,
    )

    @Test
    fun everyChoiceAllowingPermits() {
        assertTrue(permitted())
        // Android 10 has no "Allow all the time" to grant.
        assertTrue(permitted(backgroundRequired = false, backgroundGranted = false))
    }

    @Test
    fun eachChoiceWithdrawnAloneForbids() {
        assertFalse(permitted(serviceStopped = true))
        assertFalse(permitted(sharingOn = false))
        assertFalse(permitted(disclosureCurrent = false))
        assertFalse(permitted(locationGranted = false))
        assertFalse(permitted(backgroundGranted = false))
    }

    @Test
    fun onlyAStopVerdictOfNonePermits() {
        for (stop in StopVerdict.entries) {
            assertEquals("$stop", stop == StopVerdict.NONE, permitted(stop = stop))
        }
    }

    private val fine = Manifest.permission.ACCESS_FINE_LOCATION
    private val coarse = Manifest.permission.ACCESS_COARSE_LOCATION
    private val background = Manifest.permission.ACCESS_BACKGROUND_LOCATION
    private val allPrefs = mapOf<String, Any>(
        HavenPrefs.SHARING to true,
        HavenPrefs.DISCLOSURE_FOREGROUND to true,
        HavenPrefs.DISCLOSURE_BACKGROUND to true,
        HavenPrefs.DISCLOSURE_BACKGROUND_VERSION to HavenPrefs.BACKGROUND_DISCLOSURE_VERSION,
    )

    /** The reader over raw reads that allow everything: Android 14, the service killed by the system. */
    private fun read(
        stop: () -> StopRead = { StopRead(StopVerdict.NONE, latched = false) },
        service: () -> ForegroundServiceStatus = {
            ForegroundServiceStatus(ForegroundServiceAction.API_START)
        },
        prefs: () -> SharedPreferences = { FakePrefs(allPrefs) },
        sdk: Int = 34,
        granted: (String) -> Boolean = { it in setOf(fine, background) },
    ) = BackgroundSends.permitted(stop, service, prefs, sdk, granted)

    @Test
    fun theReaderPermitsWhatEveryChoiceAllows() {
        assertTrue(read())
        assertTrue(read(granted = { it in setOf(coarse, background) }))
        // Below Android 11 there is no background grant to ask for.
        assertTrue(read(sdk = 29, granted = { it == fine }))
    }

    @Test
    fun theReaderForbidsAfterTheUsersStopAndWhereItCannotTell() {
        for (verdict in listOf(StopVerdict.STOPPED, StopVerdict.UNKNOWN)) {
            for (latched in listOf(true, false)) {
                assertFalse("$verdict/$latched", read(stop = { StopRead(verdict, latched) }))
            }
        }
    }

    @Test
    fun theReaderForbidsWithoutEachStoredChoice() {
        for (key in allPrefs.keys) {
            assertFalse(key, read(prefs = { FakePrefs(allPrefs - key) }))
        }
        assertFalse(read(prefs = { FakePrefs(allPrefs + (HavenPrefs.SHARING to false)) }))
        val older = HavenPrefs.BACKGROUND_DISCLOSURE_VERSION - 1
        assertFalse(
            read(prefs = { FakePrefs(allPrefs + (HavenPrefs.DISCLOSURE_BACKGROUND_VERSION to older)) }),
        )
    }

    @Test
    fun theReaderForbidsWithoutEachGrant() {
        assertFalse(read(granted = { it == background }))
        // While Using, from the first Android that has "Allow all the time".
        assertFalse(read(granted = { it == fine }))
        assertFalse(read(sdk = 30, granted = { it == fine }))
    }

    @Test
    fun aServiceHavenStoppedForbidsThoughEveryChoiceIsRestored() {
        // The grant was downgraded, the sticky restart refused and the service
        // stopped; the grant is back, but the user has not opened Haven, and no
        // boot, update or watchdog run restarts sharing either.
        val stopped = ForegroundServiceStatus(ForegroundServiceAction.API_STOP)
        assertFalse(read(service = { stopped }))
        // Opening Haven starts the service, which ends that state.
        for (action in listOf(
            ForegroundServiceAction.API_START,
            ForegroundServiceAction.API_RESTART,
            ForegroundServiceAction.API_UPDATE,
            ForegroundServiceAction.REBOOT,
            ForegroundServiceAction.RESTART,
        )) {
            assertTrue(action, read(service = { ForegroundServiceStatus(action) }))
        }
    }

    @Test
    fun aReadThatThrowsForbids() {
        assertFalse(read(stop = { throw IllegalStateException() }))
        assertFalse(read(service = { throw IllegalStateException() }))
        assertFalse(read(prefs = { throw IllegalStateException() }))
        assertFalse(read(granted = { throw SecurityException() }))
        // android.jar's stubs throw at every call.
        assertFalse(BackgroundSends.permitted(ContextWrapper(null)))
    }

    @Test
    fun thePluginGivesTheAppsAnswerAndANoWithoutOne() {
        assertEquals(true, answer { true })
        assertEquals(false, answer { false })
        assertEquals(false, answer(reader = null))
        assertEquals("not implemented", answer(method = "other") { true })
    }

    @Test
    fun thePluginStopsAnsweringOnceDetached() {
        val messenger = Messenger()
        val plugin = BackgroundSendsPlugin()
        plugin.onAttachedToEngine(messenger.binding())
        assertEquals(setOf("haven.app/background_sends"), messenger.handlers.keys)
        plugin.onDetachedFromEngine(messenger.binding())
        assertTrue(messenger.handlers.isEmpty())
    }

    @After
    fun forgetTheReader() {
        BackgroundSendsPlugin.permitted = null
    }

    /** What Dart receives for one call, over the wire format of a `MethodChannel`. */
    private fun answer(method: String = "backgroundSendsPermitted", reader: (() -> Boolean)?): Any? {
        BackgroundSendsPlugin.permitted = reader
        val messenger = Messenger()
        BackgroundSendsPlugin().onAttachedToEngine(messenger.binding())
        val codec = StandardMethodCodec.INSTANCE
        val call = codec.encodeMethodCall(MethodCall(method, null)).apply { flip() }
        var answer: Any? = "no answer"
        messenger.handlers.getValue("haven.app/background_sends").onMessage(call) { reply ->
            answer = if (reply == null) "not implemented" else codec.decodeEnvelope(reply.apply { flip() })
        }
        return answer
    }

    private class Messenger : BinaryMessenger {
        val handlers = mutableMapOf<String, BinaryMessenger.BinaryMessageHandler>()

        override fun setMessageHandler(channel: String, handler: BinaryMessenger.BinaryMessageHandler?) {
            if (handler == null) handlers -= channel else handlers[channel] = handler
        }

        override fun send(channel: String, message: ByteBuffer?): Unit = throw UnsupportedOperationException()

        override fun send(channel: String, message: ByteBuffer?, callback: BinaryMessenger.BinaryReply?): Unit =
            throw UnsupportedOperationException()

        /** By reflection: the plugin uses only this one of an engine's parts, and no JVM can make the rest. */
        fun binding() = FlutterPlugin.FlutterPluginBinding::class.java.constructors.single()
            .newInstance(null, null, this, null, null, null, null) as FlutterPlugin.FlutterPluginBinding
    }

    @Test
    fun itPermitsExactlyWhereABootWouldStartSharing() {
        // The whole truth table, against the resume rule itself: the two must
        // never disagree about what the user allowed.
        for (stop in StopVerdict.entries) {
            for (bits in 0 until (1 shl 6)) {
                val bit = { i: Int -> bits and (1 shl i) != 0 }
                val boot = decideResume(
                    uiVisible = false,
                    serviceRunning = false,
                    serviceStopped = bit(5),
                    userStopped = stop == StopVerdict.STOPPED,
                    stopUnknown = stop == StopVerdict.UNKNOWN,
                    sharingOn = bit(0),
                    disclosureCurrent = bit(1),
                    locationGranted = bit(2),
                    backgroundRequired = bit(3),
                    backgroundGranted = bit(4),
                )
                val expected = stop == StopVerdict.NONE && !bit(5) &&
                    bit(0) && bit(1) && bit(2) && (!bit(3) || bit(4))
                assertEquals(
                    "$stop/$bits",
                    expected,
                    permitted(stop, bit(5), bit(0), bit(1), bit(2), bit(3), bit(4)),
                )
                assertEquals("$stop/$bits", expected, boot == ResumeDecision.START)
            }
        }
    }
}
