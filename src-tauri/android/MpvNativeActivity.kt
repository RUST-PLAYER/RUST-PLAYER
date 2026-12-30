package com.pulse.rustplayer

import android.app.NativeActivity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.drawable.ColorDrawable
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.KeyEvent
import android.view.WindowManager
import android.window.OnBackInvokedDispatcher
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
    private var shuttingDown: Boolean = false

    private val controlReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                ACTION_STOP -> shutdownPlayer()
                ACTION_FULLSCREEN -> {
                    updateFullscreen(intent.getBooleanExtra(EXTRA_FULLSCREEN, fullscreen))
                }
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
        val launchFullscreen = intent?.getBooleanExtra(EXTRA_FULLSCREEN, false) ?: false
        fullscreen = launchFullscreen || !embedded || boundsWidth <= 0 || boundsHeight <= 0
        applyWindowMode(fullscreen)
        ContextCompat.registerReceiver(
            this,
            controlReceiver,
            IntentFilter().apply {
                addAction(ACTION_STOP)
                addAction(ACTION_FULLSCREEN)
                addAction(ACTION_QUERY_STATUS)
            },
            ContextCompat.RECEIVER_NOT_EXPORTED
        )
        if (Build.VERSION.SDK_INT >= 33) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT
            ) {
                handleBack()
            }
        }
        reportStatus(sessionId, "starting", "Opening native player")
    }

    private fun handleBack() {
        if (fullscreen) {
            updateFullscreen(false)
        }
        // In PiP, back keeps the channel playing while the channel list remains
        // available underneath; playback only changes when another channel is chosen.
    }

    private fun applyWindowMode(useFullscreen: Boolean) {
        val w = window ?: return
        w.setFormat(PixelFormat.OPAQUE)
        w.setBackgroundDrawable(ColorDrawable(Color.BLACK))
        val lp = w.attributes
        if (useFullscreen) {
            lp.flags = lp.flags and WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL.inv()
            lp.flags = lp.flags and WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE.inv()
            lp.width = WindowManager.LayoutParams.MATCH_PARENT
            lp.height = WindowManager.LayoutParams.MATCH_PARENT
            lp.x = 0
            lp.y = 0
        } else {
            // Keep the player over the WebView's video placeholder while allowing
            // touches outside the player window to reach the app underneath and
            // keeping remote/key focus on the channel list.
            val metrics = resources.displayMetrics
            lp.flags = lp.flags or WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
            lp.flags = lp.flags or WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
            lp.gravity = Gravity.TOP or Gravity.START
            lp.width = if (boundsWidth > 0) boundsWidth else metrics.widthPixels
            lp.height = if (boundsHeight > 0) boundsHeight else metrics.heightPixels
            lp.x = boundsX.coerceAtLeast(0)
            lp.y = boundsY.coerceAtLeast(0)
        }
        w.attributes = lp
        w.decorView.requestLayout()
    }

    private fun updateFullscreen(useFullscreen: Boolean) {
        val changed = fullscreen != useFullscreen
        fullscreen = useFullscreen
        runOnUiThread { applyWindowMode(useFullscreen) }
        if (changed) {
            sendBroadcast(
                Intent(ACTION_FULLSCREEN_STATE)
                    .setPackage(packageName)
                    .putExtra(EXTRA_FULLSCREEN, useFullscreen)
            )
        }
    }

    @Keep
    fun setPlayerFullscreen(useFullscreen: Boolean) {
        updateFullscreen(useFullscreen)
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

    private fun shutdownPlayer() {
        if (shuttingDown) return
        shuttingDown = true
        if (!closed) {
            reportStatus(sessionId, "closed", "Native player closed")
        }
        try {
            unregisterReceiver(controlReceiver)
        } catch (_: IllegalArgumentException) {
        }
        // MpvNativeActivity runs in the dedicated :player process. Kill it
        // directly so a stopped activity cannot leave the NativeActivity/winit
        // event loop alive and freeze the next channel launch.
        Handler(Looper.getMainLooper()).postDelayed({
            android.os.Process.killProcess(android.os.Process.myPid())
        }, 60)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.keyCode == KeyEvent.KEYCODE_BACK) {
            if (event.action == KeyEvent.ACTION_UP) {
                handleBack()
            }
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        handleBack()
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
    }

    companion object {
        const val ACTION_STOP = "com.pulse.rustplayer.STOP_PLAYER"
        const val ACTION_FULLSCREEN = "com.pulse.rustplayer.SET_PLAYER_FULLSCREEN"
        const val EXTRA_FULLSCREEN = "rust_player.fullscreen"
        const val ACTION_FULLSCREEN_STATE = "com.pulse.rustplayer.PLAYER_FULLSCREEN_STATE"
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
