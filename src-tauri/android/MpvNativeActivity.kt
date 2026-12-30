package com.pulse.rustplayer

import android.app.NativeActivity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Bundle
import androidx.annotation.Keep
import androidx.core.content.ContextCompat

class MpvNativeActivity : NativeActivity() {
    // Runs in the ":player" process: winit allows one event loop per process,
    // so the process is ended with the activity to make the next playback work.
    private var sessionId: String = ""
    private var lastStatus: String = "starting"
    private var lastDetail: String = ""
    private var closed = false

    private val controlReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                ACTION_STOP -> finish()
                ACTION_QUERY_STATUS -> {
                    val requested = intent.getStringExtra(EXTRA_SESSION)
                    if (requested == null || requested == sessionId) {
                        reportStatus(sessionId, lastStatus, lastDetail)
                    }
                }
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        sessionId = intent?.getStringExtra(EXTRA_SESSION).orEmpty()
        ContextCompat.registerReceiver(
            this,
            controlReceiver,
            IntentFilter().apply {
                addAction(ACTION_STOP)
                addAction(ACTION_QUERY_STATUS)
            },
            ContextCompat.RECEIVER_NOT_EXPORTED
        )
        reportStatus(sessionId, "starting", "Opening native player")
    }

    @Keep
    fun reportStatus(session: String, status: String, detail: String) {
        if (closed) return
        lastStatus = status
        lastDetail = detail
        if (status == "closed") {
            closed = true
        }
        sendBroadcast(
            Intent(ACTION_STATUS)
                .setPackage(packageName)
                .putExtra(EXTRA_SESSION, session)
                .putExtra(EXTRA_STATUS, status)
                .putExtra(EXTRA_DETAIL, detail)
        )
    }

    override fun onDestroy() {
        if (!closed) {
            reportStatus(sessionId, "closed", "Native player closed")
        }
        try {
            unregisterReceiver(controlReceiver)
        } catch (_: IllegalArgumentException) {
        }
        super.onDestroy()
        android.os.Process.killProcess(android.os.Process.myPid())
    }

    companion object {
        const val ACTION_STOP = "com.pulse.rustplayer.STOP_PLAYER"
        const val ACTION_STATUS = "com.pulse.rustplayer.PLAYER_STATUS"
        const val ACTION_QUERY_STATUS = "com.pulse.rustplayer.QUERY_PLAYER_STATUS"
        const val EXTRA_URL = "rust_player.url"
        const val EXTRA_USER_AGENT = "rust_player.user_agent"
        const val EXTRA_REFERER = "rust_player.referer"
        const val EXTRA_TITLE = "rust_player.title"
        const val EXTRA_MUTED = "rust_player.muted"
        const val EXTRA_IS_LIVE = "rust_player.is_live"
        const val EXTRA_ALLOW_LOCAL = "rust_player.allow_local"
        const val EXTRA_ALLOW_HTTP = "rust_player.allow_http"
        const val EXTRA_SESSION = "rust_player.session"
        const val EXTRA_SLOT = "rust_player.slot"
        const val EXTRA_STATUS = "rust_player.status"
        const val EXTRA_DETAIL = "rust_player.detail"
    }
}
