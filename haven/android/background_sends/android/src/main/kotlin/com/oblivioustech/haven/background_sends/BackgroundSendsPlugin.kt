package com.oblivioustech.haven.background_sends

import io.flutter.embedding.engine.plugins.FlutterPlugin
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/**
 * `haven.app/background_sends` on every engine of the process, the
 * WorkManager worker's private one included. One method,
 * `backgroundSendsPermitted`, answering a bare boolean. A channel of its own:
 * an engine keeps one handler per name, and `haven.app/background_location`
 * has the app's.
 */
class BackgroundSendsPlugin : FlutterPlugin, MethodChannel.MethodCallHandler {
    private var channel: MethodChannel? = null

    override fun onAttachedToEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        channel = MethodChannel(binding.binaryMessenger, "haven.app/background_sends")
            .also { it.setMethodCallHandler(this) }
    }

    override fun onDetachedFromEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        channel?.setMethodCallHandler(null)
        channel = null
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        if (call.method != "backgroundSendsPermitted") return result.notImplemented()
        result.success(permitted?.invoke() == true)
    }

    companion object {
        /**
         * The app's reader, asked afresh at every call: this module cannot see
         * the app's classes. Set in `Application.onCreate`, before any engine
         * exists; without one the answer is no.
         */
        @Volatile
        var permitted: (() -> Boolean)? = null
    }
}
