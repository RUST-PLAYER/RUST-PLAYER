package com.pulse.rustplayer

import android.app.NativeActivity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.drawable.ColorDrawable
import android.os.Bundle
import android.view.Gravity
import android.view.WindowManager
import androidx.annotation.Keep
import androidx.core.content.ContextCompat

class MpvNativeActivity : NativeActivity() {
    // Runs in the ":player" process: winit allows one event loop per process,
    // so the process is ended with the activity to make the next playback work.
    private var sessionId: String = ""
    private var lastStatus: String = "starting"
    private var lastDetail: String = ""
    private var closed = false
    private var embedded: Boolean = true
    private var boundsX: Int = 0
    private var boundsY: Int = 0
    private var boundsWidth: Int = 0
    private var boundsHeight: Int = 0
    private var fullscreen: Boolean = false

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
        embedded = intent?.getBooleanExtra(EXTRA_EMBEDDED, true) ?: true
        boundsX = intent?.getIntExtra(EXTRA_BOUNDS_X, 0) ?: 0
        boundsY = intent?.getIntExtra(EXTRA_BOUNDS_Y, 0) ?: 0
        boundsWidth = intent?.getIntExtra(EXTRA_BOUNDS_WIDTH, 0) ?: 0
        boundsHeight = intent?.getIntExtra(EXTRA_BOUNDS_HEIGHT, 0) ?: 0
        fullscreen = !embedded || boundsWidth <= 0 || boundsHeight <= 0
        applyWindowMode(fullscreen)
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

    private fun applyWindowMode(useFullscreen: Boolean) {
        val w = window ?: return
        w.setFormat(PixelFormat.TRANSLUCENT)
        w.setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
        val lp = w.attributes
        if (useFullscreen) {
            lp.flags = lp.flags and WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL.inv()
            lp.width = WindowManager.LayoutParams.MATCH_PARENT
            lp.height = WindowManager.LayoutParams.MATCH_PARENT
            lp.x = 0
            lp.y = 0
        } else {
            // Keep the player over the WebView's video placeholder while allowing
            // touches outside the player window to reach the app underneath.
            lp.flags = lp.flags or WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
            lp.gravity = Gravity.TOP or Gravity.START
            lp.width = boundsWidth.coerceAtLeast(1)
            lp.height = boundsHeight.coerceAtLeast(1)
            lp.x = boundsX
            lp.y = boundsY
        }
        w.attributes = lp
        w.decorView.requestLayout()
    }

    @Keep
    fun setPlayerFullscreen(useFullscreen: Boolean) {
        runOnUiThread {
            fullscreen = useFullscreen
            applyWindowMode(useFullscreen)
        }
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
        const val EXTRA_EMBEDDED = "rust_player.embedded"
        const val EXTRA_BOUNDS_X = "rust_player.bounds_x"
        const val EXTRA_BOUNDS_Y = "rust_player.bounds_y"
        const val EXTRA_BOUNDS_WIDTH = "rust_player.bounds_width"
        const val EXTRA_BOUNDS_HEIGHT = "rust_player.bounds_height"
        const val EXTRA_STATUS = "rust_player.status"
        const val EXTRA_DETAIL = "rust_player.detail"
    }
}
