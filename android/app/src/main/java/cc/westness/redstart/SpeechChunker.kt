package cc.westness.redstart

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
                cleanMarkdownForSpeech(segment).takeIf { it.isNotBlank() }?.let(emitted::add)
                continue
            }

            if (flushAll && buffer.isNotEmpty()) {
                val remaining = buffer.toString()
                buffer.clear()
                cleanMarkdownForSpeech(remaining).takeIf { it.isNotBlank() }?.let(emitted::add)
            }
            return emitted
        }
    }

    companion object {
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
