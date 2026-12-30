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
class FullscreenArgs {
    var fullscreen: Boolean = false
}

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
    var fullscreen: Boolean = false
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
    private var closingSession: String? = null
    private var pendingSession: String? = null
    private var pendingIntent: Intent? = null
    private var pendingStart: Runnable? = null
    private var stopRetry: Runnable? = null
    private var fullscreenRetry: Runnable? = null
    private var fullscreenValue: Boolean? = null
    private val mainHandler = Handler(Looper.getMainLooper())

    private fun cancelStopRetries() {
        stopRetry?.let { mainHandler.removeCallbacks(it) }
        stopRetry = null
    }

    private fun cancelFullscreenRetries() {
        fullscreenRetry?.let { mainHandler.removeCallbacks(it) }
        fullscreenRetry = null
    }

    private fun startFullscreenRetries(value: Boolean) {
        cancelFullscreenRetries()
        fullscreenValue = value
        var attempts = 10
        val run = object : Runnable {
            override fun run() {
                if (fullscreenValue != value || attempts-- <= 0) {
                    if (fullscreenValue == value) fullscreenValue = null
                    fullscreenRetry = null
                    return
                }
                activity.sendBroadcast(
                    Intent(MpvNativeActivity.ACTION_FULLSCREEN)
                        .setPackage(activity.packageName)
                        .putExtra(MpvNativeActivity.EXTRA_FULLSCREEN, value)
                )
                mainHandler.postDelayed(this, 120)
            }
        }
        fullscreenRetry = run
        run.run()
    }

    private fun startStopRetries() {
        cancelStopRetries()
        var attempts = 12
        val run = object : Runnable {
            override fun run() {
                if (attempts-- <= 0) {
                    stopRetry = null
                    return
                }
                activity.sendBroadcast(
                    Intent(MpvNativeActivity.ACTION_STOP).setPackage(activity.packageName)
                )
                mainHandler.postDelayed(this, 120)
            }
        }
        stopRetry = run
        run.run()
    }

    private fun cancelPendingStart() {
        pendingStart?.let { mainHandler.removeCallbacks(it) }
        pendingStart = null
        pendingSession = null
        pendingIntent = null
        cancelStopRetries()
    }

    private fun endActiveSession(
        session: String,
        status: String,
        detail: String,
        requestStop: Boolean = false
    ): Boolean {
        if (activeSession != session) return false
        val slot = activeSlot
        activeSession = null
        playerActive = false
        lastStatus = status
        nativeStatus(session, slot, status, detail)
        if (requestStop) {
            activity.sendBroadcast(
                Intent(MpvNativeActivity.ACTION_STOP).setPackage(activity.packageName)
            )
        }
        return true
    }

    private fun launchPending() {
        val session = pendingSession ?: return
        val intent = pendingIntent ?: return
        pendingStart?.let { mainHandler.removeCallbacks(it) }
        pendingStart = null
        pendingSession = null
        pendingIntent = null
        cancelStopRetries()
        if (activeSession != session) return
        try {
            activity.startActivity(intent)
        } catch (error: Exception) {
            endActiveSession(
                session,
                "error",
                "Could not start native Android player: ${error.message ?: "unknown error"}"
            )
        }
    }

    private val statusReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == MpvNativeActivity.ACTION_FULLSCREEN_STATE) {
                if (activeSession == null) return
                val fullscreen = intent.getBooleanExtra(MpvNativeActivity.EXTRA_FULLSCREEN, false)
                cancelFullscreenRetries()
                fullscreenValue = null
                nativeFullscreen(fullscreen)
                return
            }
            if (intent.action != MpvNativeActivity.ACTION_STATUS) return
            val session = intent.getStringExtra(MpvNativeActivity.EXTRA_SESSION) ?: return
            val status = intent.getStringExtra(MpvNativeActivity.EXTRA_STATUS) ?: return
            val detail = intent.getStringExtra(MpvNativeActivity.EXTRA_DETAIL).orEmpty()
            if (session == closingSession && status == "closed") {
                // The previous player process has fully shut down; only now is it
                // safe to start a new native activity in the :player process.
                closingSession = null
                cancelStopRetries()
                lastReplyAt = SystemClock.elapsedRealtime()
                nativeStatus(session, activeSlot, status, detail)
                // Let the old :player process finish exiting so the replacement
                // launches in a fresh process rather than racing the killProcess.
                mainHandler.postDelayed({ launchPending() }, 250)
                return
            }
            if (session != activeSession) return
            lastReplyAt = SystemClock.elapsedRealtime()
            if (status == "closed") {
                cancelStopRetries()
                endActiveSession(session, status, detail)
                return
            }
            if (status == "error") {
                // A failed native player must not leave its transparent window
                // covering the WebView and blocking taps. The error has already
                // been forwarded to the app UI above.
                endActiveSession(session, status, detail, requestStop = true)
                return
            }
            lastStatus = status
            nativeStatus(session, activeSlot, status, detail)
        }
    }

    override fun load(webView: WebView) {
        if (!receiverRegistered) {
            ContextCompat.registerReceiver(
                activity,
                statusReceiver,
                IntentFilter().apply {
                    addAction(MpvNativeActivity.ACTION_STATUS)
                    addAction(MpvNativeActivity.ACTION_FULLSCREEN_STATE)
                },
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
        mainHandler.postDelayed({
            if (activeSession == session && lastStatus != "closed" && lastReplyAt < pingAt) {
                endActiveSession(session, "closed", "Native player closed")
            }
        }, 600)
    }

    override fun onDestroy(activity: AppCompatActivity) {
        cancelPendingStart()
        cancelFullscreenRetries()
        closingSession = null
        if (receiverRegistered) {
            try {
                activity.unregisterReceiver(statusReceiver)
            } catch (_: IllegalArgumentException) {
            }
            receiverRegistered = false
        }
        activeSession = null
        playerActive = false
        lastStatus = "closed"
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
        val previous = if (pendingSession != null) closingSession else activeSession
        cancelPendingStart()
        activeSession = session
        activeSlot = slot
        playerActive = true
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
            putExtra(MpvNativeActivity.EXTRA_FULLSCREEN, args.fullscreen)
            putExtra(MpvNativeActivity.EXTRA_BOUNDS_X, args.boundsX)
            putExtra(MpvNativeActivity.EXTRA_BOUNDS_Y, args.boundsY)
            putExtra(MpvNativeActivity.EXTRA_BOUNDS_WIDTH, args.boundsWidth)
            putExtra(MpvNativeActivity.EXTRA_BOUNDS_HEIGHT, args.boundsHeight)
        }
        invoke.resolve(JSObject().put("session", session))
        if (previous != null) {
            // Stop the old :player activity and wait for its closed status before
            // launching the replacement, otherwise two NativeActivities can share
            // one process and the new one never gets a window (ANR).
            closingSession = previous
            pendingSession = session
            pendingIntent = intent
            val fallback = Runnable {
                if (pendingSession == session) {
                    closingSession = null
                    launchPending()
                }
            }
            pendingStart = fallback
            mainHandler.postDelayed(fallback, 900)
            startStopRetries()
        } else {
            pendingSession = session
            pendingIntent = intent
            launchPending()
        }
    }

    @Command
    fun setFullscreen(invoke: Invoke) {
        val args = invoke.parseArgs(FullscreenArgs::class.java)
        startFullscreenRetries(args.fullscreen)
        invoke.resolve(JSObject())
    }

    @Command
    fun stopPlayer(invoke: Invoke) {
        cancelPendingStart()
        cancelFullscreenRetries()
        fullscreenValue = null
        closingSession = null
        if (activeSession == null) playerActive = false
        startStopRetries()
        invoke.resolve(JSObject())
    }

    @Keep
    private external fun nativeStatus(session: String, slot: String, status: String, detail: String)

    @Keep
    private external fun nativeFullscreen(fullscreen: Boolean)

    companion object {
        @Volatile
        var playerActive: Boolean = false
    }
}
