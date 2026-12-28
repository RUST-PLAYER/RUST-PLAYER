package com.pulse.rustplayer

import android.app.NativeActivity
import android.os.Bundle

class MpvNativeActivity : NativeActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        current = this
        super.onCreate(savedInstanceState)
    }

    override fun onDestroy() {
        if (current === this) current = null
        super.onDestroy()
    }

    companion object {
        const val EXTRA_URL = "rust_player.url"
        const val EXTRA_USER_AGENT = "rust_player.user_agent"
        const val EXTRA_REFERER = "rust_player.referer"
        const val EXTRA_TITLE = "rust_player.title"
        const val EXTRA_MUTED = "rust_player.muted"
        const val EXTRA_IS_LIVE = "rust_player.is_live"

        @Volatile var current: MpvNativeActivity? = null
    }
}
