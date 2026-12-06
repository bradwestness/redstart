package cc.westness.redstart

import android.speech.tts.TextToSpeech
import android.speech.tts.Voice
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

data class TtsVoiceOption(
    val name: String,
    val displayName: String,
    val detail: String,
    val isOffline: Boolean,
    val quality: Int,
)

internal class TtsUtteranceTracker {
    private val activeIds = ConcurrentHashMap.newKeySet<String>()

    fun register(id: String) {
        activeIds.add(id)
    }

    fun contains(id: String?): Boolean = id != null && id in activeIds

    /** Removes [id]; returns `true` only if [id] was active and no active utterances remain. */
    fun complete(id: String?): Boolean {
        if (id == null) return false
        return activeIds.remove(id) && activeIds.isEmpty()
    }

    fun clear() {
        activeIds.clear()
    }

    fun isEmpty(): Boolean = activeIds.isEmpty()
}

internal fun loadTtsVoiceOptions(engine: TextToSpeech): List<TtsVoiceOption> {
    val rawVoices = runCatching { engine.voices }.getOrNull().orEmpty()
    if (rawVoices.isEmpty()) return emptyList()

    val defaultLang = Locale.getDefault().language
    val sameLang = rawVoices.filter { it.locale?.language.equals(defaultLang, ignoreCase = true) }
    val pool = if (sameLang.isNotEmpty()) sameLang else rawVoices.toList()

    // Prefer offline / high-quality voices and sort predictably by locale + variant.
    return pool
        .sortedWith(
            compareByDescending<Voice> { !it.isNetworkConnectionRequired }
                .thenByDescending { it.quality }
                .thenBy { it.locale?.toLanguageTag().orEmpty() }
                .thenBy { it.name },
        )
        .map { voice ->
            val locale = voice.locale
            val region = locale?.displayCountry?.takeIf { it.isNotBlank() }
            val langName = locale?.displayLanguage?.takeIf { it.isNotBlank() } ?: "Voice"
            val variantCode = extractTtsVoiceVariant(voice.name)
            val qualityTag = when {
                voice.quality >= Voice.QUALITY_VERY_HIGH -> "HD+"
                voice.quality >= Voice.QUALITY_HIGH -> "HD"
                else -> "Std"
            }
            val modeTag = if (voice.isNetworkConnectionRequired) "Network" else "On-device"
            val title = if (region != null) "$langName ($region) · $variantCode" else "$langName · $variantCode"
            TtsVoiceOption(
                name = voice.name,
                displayName = title,
                detail = "$modeTag · $qualityTag",
                isOffline = !voice.isNetworkConnectionRequired,
                quality = voice.quality,
            )
        }
}

private fun extractTtsVoiceVariant(rawName: String): String {
    val parts = rawName.split("-", "_").filter { it.isNotBlank() }
    val filtered = parts.filterNot {
        it.equals("local", ignoreCase = true) ||
            it.equals("network", ignoreCase = true) ||
            it.equals("x", ignoreCase = true) ||
            it.equals("language", ignoreCase = true)
    }
    return filtered.lastOrNull()?.uppercase(Locale.US) ?: rawName
}

/**
 * Pure streaming Markdown-to-speech sentence chunker.
 * Strips fenced code blocks and Markdown syntax so Android TTS speaks clean prose sentence-by-sentence.
 */
class SpeechChunker {
    private val buffer = StringBuilder()
    private var inCodeFence = false

    fun append(chunk: String): List<String> {
        if (chunk.isEmpty()) return emptyList()
        buffer.append(chunk)
        return drain(flushAll = false)
    }

    fun flush(): List<String> {
        val out = drain(flushAll = true)
        inCodeFence = false
        return out
    }

    fun reset() {
        buffer.clear()
        inCodeFence = false
    }

    private fun drain(flushAll: Boolean): List<String> {
        val emitted = mutableListOf<String>()
        while (true) {
            val fenceIdx = buffer.indexOf("```")
            if (fenceIdx >= 0) {
                val before = buffer.substring(0, fenceIdx)
                buffer.delete(0, fenceIdx + 3)
                if (!inCodeFence) {
                    cleanMarkdownForSpeech(before).takeIf { it.isNotBlank() }?.let(emitted::add)
                    inCodeFence = true
                } else {
                    inCodeFence = false
                }
                continue
            }

            if (inCodeFence) {
                if (buffer.length > 2) {
                    buffer.delete(0, buffer.length - 2)
                }
                return emitted
            }

            val splitAt = findSentenceBoundary(buffer)
            if (splitAt >= 0) {
                val segment = buffer.substring(0, splitAt)
                buffer.delete(0, splitAt)
                emitSplitChunks(cleanMarkdownForSpeech(segment), emitted)
                continue
            }

            if (buffer.length >= MAX_UTTERANCE_CHARS) {
                val softBreak = buffer.lastIndexOf(' ', MAX_UTTERANCE_CHARS).let {
                    if (it > MAX_UTTERANCE_CHARS / 2) it + 1 else MAX_UTTERANCE_CHARS
                }
                val segment = buffer.substring(0, softBreak)
                buffer.delete(0, softBreak)
                emitSplitChunks(cleanMarkdownForSpeech(segment), emitted)
                continue
            }

            if (flushAll && buffer.isNotEmpty()) {
                val remaining = buffer.toString()
                buffer.clear()
                emitSplitChunks(cleanMarkdownForSpeech(remaining), emitted)
            }
            return emitted
        }
    }

    private fun emitSplitChunks(cleaned: String, out: MutableList<String>) {
        if (cleaned.isBlank()) return
        if (cleaned.length <= MAX_UTTERANCE_CHARS) {
            out.add(cleaned)
            return
        }
        var start = 0
        while (start < cleaned.length) {
            val hardEnd = (start + MAX_UTTERANCE_CHARS).coerceAtMost(cleaned.length)
            val end = if (hardEnd < cleaned.length) {
                val space = cleaned.lastIndexOf(' ', hardEnd)
                if (space > start + MAX_UTTERANCE_CHARS / 2) space else hardEnd
            } else {
                hardEnd
            }
            val piece = cleaned.substring(start, end).trim()
            if (piece.isNotEmpty()) out.add(piece)
            start = if (end < cleaned.length && cleaned[end] == ' ') end + 1 else end
        }
    }

    companion object {
        private const val MAX_UTTERANCE_CHARS = 1500
        internal fun findSentenceBoundary(buf: StringBuilder): Int {
            for (i in 0 until buf.length - 1) {
                val c = buf[i]
                val next = buf[i + 1]
                if ((c == '.' || c == '!' || c == '?') && (next == ' ' || next == '\n')) {
                    return i + 2
                }
                if (c == '\n' && next == '\n') {
                    return i + 2
                }
            }
            return -1
        }

        fun cleanMarkdownForSpeech(raw: String): String {
            return raw
                .replace(Regex("""\[([^\]]+)]\([^)]+\)"""), "$1")
                .replace("`", "")
                .replace(Regex("""[*_~]{1,3}"""), "")
                .replace(Regex("""(?m)^\s{0,3}(?:#{1,6}\s+|[-*+]\s+|\d+\.\s+|>\s+)"""), "")
                .replace(Regex("""\s+"""), " ")
                .trim()
        }
    }
}
