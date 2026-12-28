package com.pulse.rustplayer

import android.app.Activity
import android.content.Intent
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg
class PlayArgs {
    lateinit var url: String
    var userAgent: String? = null
    var referer: String? = null
    var title: String? = null
    var muted: Boolean = false
    var isLive: Boolean = true
}

@TauriPlugin
class MpvPlugin(private val activity: Activity) : Plugin(activity) {
    @Command
    fun openPlayer(invoke: Invoke) {
        val args = invoke.parseArgs(PlayArgs::class.java)
        if (args.url.isBlank()) {
            invoke.reject("A stream URL is required")
            return
        }
        activity.startActivity(Intent(activity, MpvNativeActivity::class.java).apply {
            putExtra(MpvNativeActivity.EXTRA_URL, args.url)
            putExtra(MpvNativeActivity.EXTRA_USER_AGENT, args.userAgent.orEmpty())
            putExtra(MpvNativeActivity.EXTRA_REFERER, args.referer.orEmpty())
            putExtra(MpvNativeActivity.EXTRA_TITLE, args.title.orEmpty())
            putExtra(MpvNativeActivity.EXTRA_MUTED, args.muted)
            putExtra(MpvNativeActivity.EXTRA_IS_LIVE, args.isLive)
        })
        invoke.resolve(JSObject())
    }

    @Command
    fun stopPlayer(invoke: Invoke) {
        activity.sendBroadcast(
            Intent(MpvNativeActivity.ACTION_STOP).setPackage(activity.packageName)
        )
        invoke.resolve(JSObject())
    }
}
