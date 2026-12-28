package com.pulse.rustplayer

import android.app.NativeActivity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import androidx.core.content.ContextCompat
import android.os.Bundle

class MpvNativeActivity : NativeActivity() {
    // Runs in the ":player" process: winit allows one event loop per process,
    // so the process is ended with the activity to make the next playback work.
    private val stopReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = finish()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        ContextCompat.registerReceiver(
            this, stopReceiver, IntentFilter(ACTION_STOP), ContextCompat.RECEIVER_NOT_EXPORTED
        )
    }

    override fun onDestroy() {
        unregisterReceiver(stopReceiver)
        super.onDestroy()
        android.os.Process.killProcess(android.os.Process.myPid())
    }

    companion object {
        const val ACTION_STOP = "com.pulse.rustplayer.STOP_PLAYER"
        const val EXTRA_URL = "rust_player.url"
        const val EXTRA_USER_AGENT = "rust_player.user_agent"
        const val EXTRA_REFERER = "rust_player.referer"
        const val EXTRA_TITLE = "rust_player.title"
        const val EXTRA_MUTED = "rust_player.muted"
        const val EXTRA_IS_LIVE = "rust_player.is_live"
    }
}
