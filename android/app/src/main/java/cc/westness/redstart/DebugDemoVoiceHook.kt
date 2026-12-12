package cc.westness.redstart

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ApplicationInfo
import androidx.activity.ComponentActivity
import androidx.core.content.ContextCompat
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Debug-build-only ADB broadcast bridge for scripted Hands-Free Mode promo recordings in
 * headless emulators (no-op when `ApplicationInfo.FLAG_DEBUGGABLE` is unset).
 *
 * Example:
 * `adb shell am broadcast -a cc.westness.redstart.debug.DEMO_VOICE -p cc.westness.redstart.debug --es cmd enter`
 */
internal object DebugDemoVoiceHook {
    const val ACTION_DEMO_VOICE = "cc.westness.redstart.debug.DEMO_VOICE"
    private const val STEP_MS = 40L
    private const val MIN_DURATION_MS = 200
    private const val MAX_DURATION_MS = 20_000
    private const val DEFAULT_RMS_DB = 7.5f
    private const val MAX_RMS_DB = 12f

    fun attach(activity: ComponentActivity, vm: RedstartViewModel) {
        if ((activity.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) == 0) return
        var activeJob: Job? = null
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) {
                if (intent?.action != ACTION_DEMO_VOICE) return
                val cmd = intent.getStringExtra("cmd")?.trim().orEmpty()
                activeJob?.cancel()
                activeJob = null
                when (cmd) {
                    "enter" -> {
                        vm.enterHandsFreeMode()
                        vm.setDebugVoiceVisual(listening = false, speaking = false, rmsDb = 0f)
                    }
                    "exit" -> {
                        vm.setDebugVoiceVisual(listening = false, speaking = false, rmsDb = 0f)
                        vm.exitHandsFreeMode()
                    }
                    "listen" -> {
                        val durationMs = intent.getIntExtra("duration_ms", 2400)
                            .coerceIn(MIN_DURATION_MS, MAX_DURATION_MS)
                        val transcript = intent.getStringExtra("transcript").orEmpty().trim()
                        val profile = parseRmsProfile(intent.getStringExtra("rms_csv"))
                        activeJob = activity.lifecycleScope.launch {
                            animateListening(vm, durationMs, profile)
                            if (transcript.isNotEmpty()) {
                                vm.injectDebugHandsFreeTranscript(transcript)
                            } else {
                                vm.setDebugVoiceVisual(listening = false, speaking = false, rmsDb = 0f)
                            }
                        }
                    }
                    "speak" -> {
                        val durationMs = intent.getIntExtra("duration_ms", 2600)
                            .coerceIn(MIN_DURATION_MS, MAX_DURATION_MS)
                        activeJob = activity.lifecycleScope.launch {
                            vm.setDebugVoiceVisual(listening = false, speaking = true, rmsDb = 0f)
                            delay(durationMs.toLong())
                            vm.setDebugVoiceVisual(listening = false, speaking = false, rmsDb = 0f)
                        }
                    }
                }
            }
        }
        ContextCompat.registerReceiver(
            activity,
            receiver,
            IntentFilter(ACTION_DEMO_VOICE),
            ContextCompat.RECEIVER_EXPORTED,
        )
        activity.lifecycle.addObserver(
            object : DefaultLifecycleObserver {
                override fun onDestroy(owner: LifecycleOwner) {
                    activeJob?.cancel()
                    runCatching { activity.unregisterReceiver(receiver) }
                }
            },
        )
    }

    private suspend fun animateListening(
        vm: RedstartViewModel,
        durationMs: Int,
        profile: FloatArray,
    ) {
        val steps = (durationMs / STEP_MS).toInt().coerceAtLeast(1)
        for (i in 0 until steps) {
            val rms = if (profile.isNotEmpty()) {
                val idx = ((i.toFloat() / steps) * profile.size).toInt().coerceIn(0, profile.lastIndex)
                profile[idx]
            } else {
                DEFAULT_RMS_DB
            }
            vm.setDebugVoiceVisual(listening = true, speaking = false, rmsDb = rms)
            delay(STEP_MS)
        }
    }

    internal fun parseRmsProfile(csv: String?): FloatArray {
        if (csv.isNullOrBlank()) return FloatArray(0)
        return csv.split(',')
            .mapNotNull { token -> token.trim().toFloatOrNull()?.coerceIn(0f, MAX_RMS_DB) }
            .toFloatArray()
    }
}

internal class DebugVoiceBridge(
    private val setVisualFn: (Boolean, Boolean, Float) -> Unit,
    private val injectTranscriptFn: (String) -> Unit,
) {
    fun setVisual(listening: Boolean, speaking: Boolean, rmsDb: Float) = setVisualFn(listening, speaking, rmsDb)
    fun injectTranscript(spoken: String) = injectTranscriptFn(spoken)
}
