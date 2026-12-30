package com.pulse.rustplayer

import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.webkit.WebView
import androidx.annotation.Keep
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.util.UUID

@InvokeArg
class PlayArgs {
    lateinit var url: String
    var userAgent: String? = null
    var referer: String? = null
    var title: String? = null
    var muted: Boolean = false
    var isLive: Boolean = true
    var slot: String? = null
    var allowLocal: Boolean = false
    var allowHttp: Boolean = false
    var embedded: Boolean = true
    var boundsX: Int = 0
    var boundsY: Int = 0
    var boundsWidth: Int = 0
    var boundsHeight: Int = 0
}

@TauriPlugin
class MpvPlugin(private val activity: Activity) : Plugin(activity) {
    private var receiverRegistered = false
    private var activeSession: String? = null
    private var activeSlot: String = "main"
    private var lastStatus: String = "closed"
    private var lastReplyAt: Long = 0L

    private val statusReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action != MpvNativeActivity.ACTION_STATUS) return
            val session = intent.getStringExtra(MpvNativeActivity.EXTRA_SESSION) ?: return
            if (session != activeSession) return
            lastReplyAt = SystemClock.elapsedRealtime()
            val status = intent.getStringExtra(MpvNativeActivity.EXTRA_STATUS) ?: return
            val detail = intent.getStringExtra(MpvNativeActivity.EXTRA_DETAIL).orEmpty()
            val slot = activeSlot
            lastStatus = status
            if (status == "closed") {
                activeSession = null
            }
            nativeStatus(session, slot, status, detail)
        }
    }

    override fun load(webView: WebView) {
        if (!receiverRegistered) {
            ContextCompat.registerReceiver(
                activity,
                statusReceiver,
                IntentFilter(MpvNativeActivity.ACTION_STATUS),
                ContextCompat.RECEIVER_NOT_EXPORTED
            )
            receiverRegistered = true
        }
    }

    override fun onResume(activity: AppCompatActivity) {
        val session = activeSession ?: return
        if (lastStatus == "closed") return
        val pingAt = SystemClock.elapsedRealtime()
        activity.sendBroadcast(
            Intent(MpvNativeActivity.ACTION_QUERY_STATUS)
                .setPackage(activity.packageName)
                .putExtra(MpvNativeActivity.EXTRA_SESSION, session)
        )
        Handler(Looper.getMainLooper()).postDelayed({
            if (activeSession == session && lastStatus != "closed" && lastReplyAt < pingAt) {
                val slot = activeSlot
                activeSession = null
                lastStatus = "closed"
                nativeStatus(session, slot, "closed", "Native player closed")
            }
        }, 600)
    }

    override fun onDestroy(activity: AppCompatActivity) {
        if (receiverRegistered) {
            try {
                activity.unregisterReceiver(statusReceiver)
            } catch (_: IllegalArgumentException) {
            }
            receiverRegistered = false
        }
        activeSession = null
    }

    @Command
    fun openPlayer(invoke: Invoke) {
        val args = invoke.parseArgs(PlayArgs::class.java)
        if (args.url.isBlank()) {
            invoke.reject("A stream URL is required")
            return
        }
        val session = UUID.randomUUID().toString()
        val slot = args.slot?.takeIf { it.isNotBlank() } ?: "main"
        activeSession = session
        activeSlot = slot
        lastStatus = "starting"
        lastReplyAt = SystemClock.elapsedRealtime()
        val intent = Intent(activity, MpvNativeActivity::class.java).apply {
            putExtra(MpvNativeActivity.EXTRA_URL, args.url)
            putExtra(MpvNativeActivity.EXTRA_USER_AGENT, args.userAgent.orEmpty())
            putExtra(MpvNativeActivity.EXTRA_REFERER, args.referer.orEmpty())
            putExtra(MpvNativeActivity.EXTRA_TITLE, args.title.orEmpty())
            putExtra(MpvNativeActivity.EXTRA_MUTED, args.muted)
            putExtra(MpvNativeActivity.EXTRA_IS_LIVE, args.isLive)
            putExtra(MpvNativeActivity.EXTRA_ALLOW_LOCAL, args.allowLocal)
            putExtra(MpvNativeActivity.EXTRA_ALLOW_HTTP, args.allowHttp)
            putExtra(MpvNativeActivity.EXTRA_SESSION, session)
            putExtra(MpvNativeActivity.EXTRA_SLOT, slot)
            putExtra(MpvNativeActivity.EXTRA_EMBEDDED, args.embedded)
            putExtra(MpvNativeActivity.EXTRA_BOUNDS_X, args.boundsX)
            putExtra(MpvNativeActivity.EXTRA_BOUNDS_Y, args.boundsY)
            putExtra(MpvNativeActivity.EXTRA_BOUNDS_WIDTH, args.boundsWidth)
            putExtra(MpvNativeActivity.EXTRA_BOUNDS_HEIGHT, args.boundsHeight)
        }
        try {
            activity.startActivity(intent)
        } catch (error: Exception) {
            activeSession = null
            lastStatus = "error"
            invoke.reject("Could not start native Android player: ${error.message ?: "unknown error"}")
            return
        }
        invoke.resolve(JSObject().put("session", session))
    }

    @Command
    fun stopPlayer(invoke: Invoke) {
        activity.sendBroadcast(
            Intent(MpvNativeActivity.ACTION_STOP).setPackage(activity.packageName)
        )
        invoke.resolve(JSObject())
    }

    @Keep
    private external fun nativeStatus(session: String, slot: String, status: String, detail: String)
}
