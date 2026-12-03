package cc.westness.redstart

import android.content.Context
import android.content.Intent
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.view.KeyEvent

/**
 * High-level voice action triggered by a Bluetooth headset / Pixel Buds media button event.
 */
enum class MediaButtonAction {
    START_LISTENING,
    STOP_LISTENING,
    INTERRUPT_SPEAKING,
    CANCEL_OR_STOP,
    IGNORE,
}

/**
 * Pure decision function mapping a headset/media key event + current voice state
 * into a Redstart voice action.
 */
internal fun resolveMediaButtonAction(
    keyCode: Int,
    isSpeaking: Boolean,
    isListening: Boolean,
): MediaButtonAction = when (keyCode) {
    KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
    KeyEvent.KEYCODE_HEADSETHOOK,
    KeyEvent.KEYCODE_MEDIA_PLAY,
    KeyEvent.KEYCODE_MEDIA_PAUSE,
    -> when {
        isSpeaking -> MediaButtonAction.INTERRUPT_SPEAKING
        isListening -> MediaButtonAction.STOP_LISTENING
        else -> MediaButtonAction.START_LISTENING
    }
    KeyEvent.KEYCODE_MEDIA_STOP -> MediaButtonAction.CANCEL_OR_STOP
    else -> MediaButtonAction.IGNORE
}

/**
 * Manages a lightweight Android [MediaSession] so Bluetooth earbuds (e.g., Pixel Buds)
 * can start/stop voice prompts or interrupt spoken replies hands-free while enabled.
 */
class MediaButtonController(
    private val context: Context,
    private val onKeyCode: (Int) -> Unit,
) {
    private var session: MediaSession? = null

    fun setEnabled(enabled: Boolean) {
        if (enabled) {
            if (session == null) {
                session = createSession()
            }
            session?.isActive = true
            updateState(isActive = false)
        } else {
            release()
        }
    }

    fun updateState(isActive: Boolean) {
        val s = session ?: return
        val actions = PlaybackState.ACTION_PLAY_PAUSE or
            PlaybackState.ACTION_PLAY or
            PlaybackState.ACTION_PAUSE or
            PlaybackState.ACTION_STOP
        val state = PlaybackState.Builder()
            .setActions(actions)
            .setState(
                if (isActive) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED,
                0L,
                1f,
            )
            .build()
        s.setPlaybackState(state)
    }

    fun release() {
        session?.let { s ->
            runCatching {
                s.isActive = false
                s.release()
            }
        }
        session = null
    }

    private fun createSession(): MediaSession = MediaSession(context, "RedstartVoice").apply {
        setCallback(
            object : MediaSession.Callback() {
                override fun onMediaButtonEvent(mediaButtonIntent: Intent): Boolean {
                    val event: KeyEvent? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                        mediaButtonIntent.getParcelableExtra(Intent.EXTRA_KEY_EVENT, KeyEvent::class.java)
                    } else {
                        @Suppress("DEPRECATION")
                        mediaButtonIntent.getParcelableExtra(Intent.EXTRA_KEY_EVENT)
                    }
                    if (event != null) {
                        if (event.action == KeyEvent.ACTION_DOWN) {
                            if (event.repeatCount == 0) {
                                onKeyCode(event.keyCode)
                            }
                            return true
                        }
                        if (event.action == KeyEvent.ACTION_UP) {
                            return true
                        }
                    }
                    return super.onMediaButtonEvent(mediaButtonIntent)
                }

                override fun onPlay() {
                    onKeyCode(KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE)
                }

                override fun onPause() {
                    onKeyCode(KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE)
                }

                override fun onStop() {
                    onKeyCode(KeyEvent.KEYCODE_MEDIA_STOP)
                }
            },
        )
    }
}
