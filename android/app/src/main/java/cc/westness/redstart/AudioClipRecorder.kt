package cc.westness.redstart

import android.content.Context
import android.media.MediaRecorder
import android.os.Build
import android.util.Base64
import uniffi.redstart_core.PromptAudioAttachment
import java.io.File

data class RecordedAudioClip(
    val attachment: PromptAudioAttachment,
    val durationMs: Long,
)

/**
 * Lightweight push-to-talk audio recorder that captures compact AAC/M4A clips (`audio/mp4`)
 * for ACP agents advertising `promptCapabilities.audio`.
 */
class AudioClipRecorder(
    private val context: Context,
) {
    private val lock = Any()
    private var recorder: MediaRecorder? = null
    private var outputFile: File? = null
    private var startedAtMs: Long = 0L
    private var nextToken: Long = 1L
    private var activeToken: Long = 0L

    fun start(): Long? = synchronized(lock) {
        cancelLocked()
        val file = File(context.cacheDir, "redstart-ptt-${System.currentTimeMillis()}.m4a")
        val rec = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            MediaRecorder(context)
        } else {
            @Suppress("DEPRECATION")
            MediaRecorder()
        }
        runCatching {
            rec.setAudioSource(MediaRecorder.AudioSource.MIC)
            rec.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4)
            rec.setAudioEncoder(MediaRecorder.AudioEncoder.AAC)
            rec.setAudioEncodingBitRate(64_000)
            rec.setAudioSamplingRate(16_000)
            rec.setOutputFile(file.absolutePath)
            rec.prepare()
            rec.start()
            val token = nextToken++
            recorder = rec
            outputFile = file
            startedAtMs = System.currentTimeMillis()
            activeToken = token
            token
        }.getOrElse {
            runCatching { rec.release() }
            file.delete()
            null
        }
    }

    fun stop(expectedToken: Long? = null): RecordedAudioClip? {
        val (file, durationMs, stoppedOk) = synchronized(lock) {
            val rec = recorder ?: return null
            if (expectedToken != null && activeToken != expectedToken) return null
            val outFile = outputFile
            val elapsed = (System.currentTimeMillis() - startedAtMs).coerceAtLeast(0L)
            recorder = null
            outputFile = null
            activeToken = 0L
            val ok = runCatching {
                rec.stop()
                true
            }.getOrDefault(false)
            runCatching { rec.release() }
            Triple(outFile, elapsed, ok)
        }

        if (!stoppedOk || file == null || !file.exists() || durationMs < 250L) {
            file?.delete()
            return null
        }

        return runCatching {
            val fileLen = file.length()
            if (fileLen <= 0L || fileLen > MAX_CLIP_BYTES.toLong()) {
                null
            } else {
                val bytes = file.readBytes()
                if (bytes.isEmpty() || bytes.size > MAX_CLIP_BYTES) {
                    null
                } else {
                    RecordedAudioClip(
                        attachment = PromptAudioAttachment(
                            mimeType = "audio/mp4",
                            dataBase64 = Base64.encodeToString(bytes, Base64.NO_WRAP),
                        ),
                        durationMs = durationMs,
                    )
                }
            }
        }.getOrNull().also {
            file.delete()
        }
    }

    fun cancel(expectedToken: Long? = null) {
        synchronized(lock) {
            if (expectedToken != null && activeToken != expectedToken) return
            cancelLocked()
        }
    }

    private fun cancelLocked() {
        val rec = recorder
        val file = outputFile
        recorder = null
        outputFile = null
        activeToken = 0L
        if (rec != null) {
            runCatching { rec.stop() }
            runCatching { rec.release() }
        }
        file?.delete()
    }

    companion object {
        private const val MAX_CLIP_BYTES = 4 * 1024 * 1024
    }
}
