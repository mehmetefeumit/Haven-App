package com.oblivioustech.haven

import android.content.ContextWrapper
import com.oblivioustech.haven.background_sends.BackgroundSendsPlugin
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
        sharingOn: Boolean = true,
        disclosureCurrent: Boolean = true,
        locationGranted: Boolean = true,
        backgroundRequired: Boolean = true,
        backgroundGranted: Boolean = true,
    ) = backgroundSendsPermitted(
        stop = stop,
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

    @Test
    fun aReadThatThrowsForbids() {
        // android.jar's stubs throw at every call, as a platform read can.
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
            for (bits in 0 until (1 shl 5)) {
                val bit = { i: Int -> bits and (1 shl i) != 0 }
                val boot = decideResume(
                    uiVisible = false,
                    serviceRunning = false,
                    serviceStopped = false,
                    userStopped = stop == StopVerdict.STOPPED,
                    stopUnknown = stop == StopVerdict.UNKNOWN,
                    sharingOn = bit(0),
                    disclosureCurrent = bit(1),
                    locationGranted = bit(2),
                    backgroundRequired = bit(3),
                    backgroundGranted = bit(4),
                )
                val expected = stop == StopVerdict.NONE && bit(0) && bit(1) && bit(2) && (!bit(3) || bit(4))
                assertEquals("$stop/$bits", expected, permitted(stop, bit(0), bit(1), bit(2), bit(3), bit(4)))
                assertEquals("$stop/$bits", expected, boot == ResumeDecision.START)
            }
        }
    }
}
