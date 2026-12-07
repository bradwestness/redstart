package cc.westness.redstart

import android.util.LruCache
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.resume
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import org.json.JSONObject

internal fun spanStyleForSemanticToken(kind: Int, palette: SyntaxPalette): SpanStyle? = when (kind) {
    SemanticTokenKind.KEYWORD -> SpanStyle(color = palette.keyword, fontWeight = FontWeight.Medium)
    SemanticTokenKind.TYPE -> SpanStyle(color = palette.typeName)
    SemanticTokenKind.STRING -> SpanStyle(color = palette.string)
    SemanticTokenKind.COMMENT -> SpanStyle(color = palette.comment, fontStyle = FontStyle.Italic)
    SemanticTokenKind.NUMBER -> SpanStyle(color = palette.number)
    SemanticTokenKind.ANNOTATION -> SpanStyle(color = palette.annotation)
    SemanticTokenKind.PROPERTY -> SpanStyle(color = palette.property)
    SemanticTokenKind.FUNCTION -> SpanStyle(color = palette.function)
    SemanticTokenKind.OPERATOR -> SpanStyle(color = palette.operator)
    SemanticTokenKind.DIFF_ADD -> SpanStyle(color = palette.diffAdd, fontWeight = FontWeight.Bold)
    SemanticTokenKind.DIFF_DEL -> SpanStyle(color = palette.diffDel, fontWeight = FontWeight.Bold)
    SemanticTokenKind.DIFF_HUNK -> SpanStyle(color = palette.diffHunk, fontWeight = FontWeight.SemiBold)
    SemanticTokenKind.DIFF_META -> SpanStyle(color = palette.diffMeta, fontWeight = FontWeight.Medium)
    else -> null
}

private fun AnnotatedString.Builder.applyIntralineOverlay(
    textLen: Int,
    shiftUtf16: Int,
    intraline: List<IntralineRange>?,
    intralineBg: Color?,
) {
    if (intraline.isNullOrEmpty() || intralineBg == null) return
    val bgStyle = SpanStyle(background = intralineBg)
    for (range in intraline) {
        val s = (range.start - shiftUtf16).coerceIn(0, textLen)
        val e = (range.start - shiftUtf16 + range.length).coerceIn(s, textLen)
        if (e > s) addStyle(bgStyle, s, e)
    }
}

internal fun applySemanticHighlightLine(
    line: String,
    spans: List<SemanticSpan>?,
    isDark: Boolean,
    defaultColor: Color? = null,
    shiftUtf16: Int = 0,
    intraline: List<IntralineRange>? = null,
    intralineBg: Color? = null,
): AnnotatedString {
    val palette = SyntaxPalette.forTheme(isDark)
    val baseColor = defaultColor ?: palette.defaultText
    val baseStyle = SpanStyle(color = baseColor)
    if (line.isEmpty() || (spans.isNullOrEmpty() && intraline.isNullOrEmpty())) {
        return buildAnnotatedString { withStyle(baseStyle) { append(line) } }
    }
    val n = line.length
    return buildAnnotatedString {
        var cursor = 0
        for (sp in spans.orEmpty()) {
            val adjStart = sp.start - shiftUtf16
            val adjEnd = adjStart + sp.length
            if (adjEnd <= 0 || adjStart >= n) continue
            val s = maxOf(cursor, adjStart.coerceAtLeast(0))
            val e = adjEnd.coerceAtMost(n)
            if (e <= s) continue
            if (s > cursor) {
                withStyle(baseStyle) { append(line.substring(cursor, s)) }
            }
            val style = spanStyleForSemanticToken(sp.kind, palette) ?: baseStyle
            withStyle(style) { append(line.substring(s, e)) }
            cursor = e
        }
        if (cursor < n) {
            withStyle(baseStyle) { append(line.substring(cursor)) }
        }
        applyIntralineOverlay(n, shiftUtf16, intraline, intralineBg)
    }
}

internal fun applySemanticHighlightBlock(
    code: String,
    highlight: SemanticHighlightUi?,
    isDark: Boolean,
    defaultColor: Color? = null,
): AnnotatedString {
    val palette = SyntaxPalette.forTheme(isDark)
    val baseStyle = SpanStyle(color = defaultColor ?: palette.defaultText)
    if (highlight == null || highlight.lines.isEmpty()) {
        return buildAnnotatedString { withStyle(baseStyle) { append(code) } }
    }
    val addIntraBg = if (isDark) Color(0x6B2EA043) else Color(0x613FB950)
    val delIntraBg = if (isDark) Color(0x6BF85149) else Color(0x66FF8182)
    val rawLines = code.split('\n')
    return buildAnnotatedString {
        rawLines.forEachIndexed { idx, rawLine ->
            if (idx > 0) append('\n')
            val clean = rawLine.removeSuffix("\r")
            val spans = highlight.lines.getOrNull(idx)
            val intra = highlight.intraline.getOrNull(idx)
            val intraBg = when {
                clean.startsWith('+') -> addIntraBg
                clean.startsWith('-') -> delIntraBg
                else -> null
            }
            append(applySemanticHighlightLine(clean, spans, isDark, defaultColor, 0, intra, intraBg))
        }
    }
}

internal data class HostHighlightProvider(
    val hostKey: String,
    val fetch: suspend (code: String, language: String?, path: String?, isDiff: Boolean) -> SemanticHighlightUi?,
)

internal val LocalHostHighlightFetcher = compositionLocalOf<HostHighlightProvider?> { null }

internal object HostHighlightClient {
    private const val MAX_CODE_BYTES = 256 * 1024
    private const val MAX_RESPONSE_BYTES = 2 * 1024 * 1024
    private const val CONNECT_TIMEOUT_MS = 3_000
    internal const val READ_TIMEOUT_MS = 8_000
    private val TERMINAL_HTTP_STATUSES = setOf(400, 401, 403, 413, 422, 429, 503)
    private val ioScope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(8))
    private val disconnectScope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(4))

    private sealed interface FetchOutcome {
        data class Ok(val highlight: SemanticHighlightUi) : FetchOutcome
        data object StopRetry : FetchOutcome
        data object RetryNextCandidate : FetchOutcome
    }

    suspend fun fetchHighlight(
        wsUrl: String,
        token: String?,
        code: String,
        language: String? = null,
        path: String? = null,
        isDiff: Boolean = false,
    ): SemanticHighlightUi? {
        if (wsUrl.isBlank() || code.isEmpty() || code.toByteArray(Charsets.UTF_8).size > MAX_CODE_BYTES) {
            return null
        }
        val payload = JSONObject().apply {
            put("code", code)
            if (!language.isNullOrBlank()) put("language", language)
            if (!path.isNullOrBlank()) put("path", path)
            put("is_diff", isDiff)
        }.toString().toByteArray(Charsets.UTF_8)
        for (url in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/highlight")) {
            currentCoroutineContext().ensureActive()
            when (val outcome = fetchOnce(url, token, payload)) {
                is FetchOutcome.Ok -> return outcome.highlight
                FetchOutcome.StopRetry -> return null
                FetchOutcome.RetryNextCandidate -> continue
            }
        }
        return null
    }

    private suspend fun fetchOnce(url: String, token: String?, body: ByteArray): FetchOutcome =
        suspendCancellableCoroutine { cont ->
            val connRef = AtomicReference<HttpURLConnection?>(null)
            val cancelled = AtomicBoolean(false)
            cont.invokeOnCancellation {
                cancelled.set(true)
                val activeConn = connRef.getAndSet(null)
                if (activeConn != null) {
                    disconnectScope.launch { runCatching { activeConn.disconnect() } }
                }
            }
            ioScope.launch {
                if (cancelled.get() || !cont.isActive) return@launch
                val outcome = executeBlocking(url, token, body, connRef, cancelled)
                if (cont.isActive) {
                    cont.resume(outcome)
                }
            }
        }

    private fun executeBlocking(
        url: String,
        token: String?,
        body: ByteArray,
        connRef: AtomicReference<HttpURLConnection?>,
        cancelled: AtomicBoolean,
    ): FetchOutcome {
        val conn = openConnection(url, token) ?: return FetchOutcome.RetryNextCandidate
        connRef.set(conn)
        if (cancelled.get()) {
            connRef.compareAndSet(conn, null)
            runCatching { conn.disconnect() }
            return FetchOutcome.StopRetry
        }
        return try {
            conn.outputStream.use { it.write(body) }
            val code = conn.responseCode
            if (code in TERMINAL_HTTP_STATUSES) {
                runCatching { conn.errorStream?.close() }
                return FetchOutcome.StopRetry
            }
            if (code !in 200..299) {
                runCatching { conn.errorStream?.close() }
                return FetchOutcome.RetryNextCandidate
            }
            val raw = conn.inputStream.use { readBounded(it, MAX_RESPONSE_BYTES) }
                ?: return FetchOutcome.StopRetry
            val parsed = parseSemanticHighlightJson(JSONObject(String(raw, Charsets.UTF_8)))
            if (parsed != null) FetchOutcome.Ok(parsed) else FetchOutcome.StopRetry
        } catch (_: Throwable) {
            if (cancelled.get()) FetchOutcome.StopRetry else FetchOutcome.RetryNextCandidate
        } finally {
            connRef.compareAndSet(conn, null)
            runCatching { conn.disconnect() }
        }
    }

    private fun openConnection(url: String, token: String?): HttpURLConnection? = runCatching {
        (URL(url).openConnection() as HttpURLConnection).apply {
            requestMethod = "POST"
            doOutput = true
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = READ_TIMEOUT_MS
            instanceFollowRedirects = false
            setRequestProperty("Content-Type", "application/json")
            setRequestProperty("Accept", "application/json")
            if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
        }
    }.getOrNull()

    private fun readBounded(stream: java.io.InputStream, maxBytes: Int): ByteArray? {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        while (true) {
            val n = stream.read(buf)
            if (n <= 0) break
            total += n
            if (total > maxBytes) return null
            out.write(buf, 0, n)
        }
        return out.toByteArray()
    }
}

internal object HostHighlightCache {
    private const val MAX_CACHE_KB = 4 * 1024
    private const val MAX_FAILED_ENTRIES = 128
    private const val ERROR_TTL_MS = 30_000L

    private val lock = Any()
    private val cache = object : LruCache<String, SemanticHighlightUi>(MAX_CACHE_KB) {
        override fun sizeOf(key: String, value: SemanticHighlightUi): Int = estimateHighlightKb(value)
    }
    private val inFlight = HashMap<String, CompletableDeferred<SemanticHighlightUi?>>()
    private val failedAt = LruCache<String, Long>(MAX_FAILED_ENTRIES)
    private val semaphore = Semaphore(4)

    private fun estimateHighlightKb(hl: SemanticHighlightUi): Int {
        val spanCount = hl.lines.sumOf { it.size }
        val bytes = 128 + hl.language.length * 2 + hl.lines.size * 32 + spanCount * 24 + hl.folds.size * 16
        return ((bytes + 1023) / 1024).coerceAtLeast(1)
    }

    fun makeKey(hostKey: String, code: String, language: String?, path: String?, isDiff: Boolean): String {
        val digest = MessageDigest.getInstance("SHA-256")
        digest.update(hostKey.toByteArray(Charsets.UTF_8))
        digest.update(0)
        digest.update(if (isDiff) 1 else 0)
        digest.update(0)
        digest.update(language.orEmpty().trim().lowercase().toByteArray(Charsets.UTF_8))
        digest.update(0)
        digest.update(path.orEmpty().trim().toByteArray(Charsets.UTF_8))
        digest.update(0)
        digest.update(code.toByteArray(Charsets.UTF_8))
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    fun get(key: String): SemanticHighlightUi? = synchronized(lock) { cache.get(key) }

    internal fun failedCacheSizeForTests(): Int = synchronized(lock) { failedAt.size() }

    private sealed interface LookupSlot {
        data class Hit(val value: SemanticHighlightUi?) : LookupSlot
        data class Wait(val deferred: CompletableDeferred<SemanticHighlightUi?>) : LookupSlot
        data class Lead(val deferred: CompletableDeferred<SemanticHighlightUi?>) : LookupSlot
    }

    private fun acquireSlot(key: String, now: Long): LookupSlot = synchronized(lock) {
        cache.get(key)?.let { return LookupSlot.Hit(it) }
        val failTs = failedAt.get(key)
        if (failTs != null) {
            if ((now - failTs) < ERROR_TTL_MS) return LookupSlot.Hit(null)
            failedAt.remove(key)
        }
        val existing = inFlight[key]
        if (existing != null && !existing.isCancelled) {
            return LookupSlot.Wait(existing)
        }
        val own = CompletableDeferred<SemanticHighlightUi?>()
        inFlight[key] = own
        LookupSlot.Lead(own)
    }

    private fun releaseInFlight(key: String, deferred: CompletableDeferred<SemanticHighlightUi?>) {
        synchronized(lock) {
            if (inFlight[key] === deferred) inFlight.remove(key)
        }
    }

    suspend fun getOrFetch(
        key: String,
        fetcher: suspend () -> SemanticHighlightUi?,
    ): SemanticHighlightUi? {
        while (true) {
            when (val slot = acquireSlot(key, System.currentTimeMillis())) {
                is LookupSlot.Hit -> return slot.value
                is LookupSlot.Wait -> {
                    try {
                        return slot.deferred.await()
                    } catch (_: CancellationException) {
                        currentCoroutineContext().ensureActive()
                    }
                }
                is LookupSlot.Lead -> return fetchAsLeader(key, slot.deferred, fetcher)
            }
        }
    }

    private fun recordOutcome(
        key: String,
        deferred: CompletableDeferred<SemanticHighlightUi?>,
        fetched: SemanticHighlightUi?,
    ) {
        synchronized(lock) {
            if (inFlight[key] === deferred) inFlight.remove(key)
            if (fetched != null) {
                failedAt.remove(key)
                cache.put(key, fetched)
            } else {
                failedAt.put(key, System.currentTimeMillis())
            }
        }
    }

    private suspend fun fetchAsLeader(
        key: String,
        deferred: CompletableDeferred<SemanticHighlightUi?>,
        fetcher: suspend () -> SemanticHighlightUi?,
    ): SemanticHighlightUi? {
        var completedResult: SemanticHighlightUi? = null
        return try {
            val fetched = semaphore.withPermit {
                withContext(Dispatchers.IO) {
                    fetcher().also { res ->
                        if (res != null) completedResult = res
                    }
                }
            }
            recordOutcome(key, deferred, fetched)
            deferred.complete(fetched)
            fetched
        } catch (ce: CancellationException) {
            val salvaged = completedResult
            if (salvaged != null) {
                recordOutcome(key, deferred, salvaged)
                deferred.complete(salvaged)
            } else {
                releaseInFlight(key, deferred)
                deferred.cancel(ce)
            }
            throw ce
        } catch (_: Throwable) {
            recordOutcome(key, deferred, null)
            deferred.complete(null)
            null
        } finally {
            releaseInFlight(key, deferred)
        }
    }

    internal fun clearForTests() {
        synchronized(lock) {
            cache.evictAll()
            inFlight.clear()
            failedAt.evictAll()
        }
    }
}

internal enum class DiffLineRole {
    ADD,
    DEL,
    HUNK,
    FILE_HEADER,
    CONTEXT,
}

private val HUNK_HEADER_REGEX = Regex("""^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@""")
private val HUNK_HEADER_PREFIX_REGEX = Regex("""^@{2,}(?: |$)""")
private val HUNK_HEADER_SPACE_REGEX = Regex("""^@{2,} """)

internal fun isDiffFileBoundary(line: String): Boolean =
    line.startsWith("diff --git ") ||
        line.startsWith("diff --cc ") ||
        line.startsWith("diff --combined ")

internal fun parseDiffFileBoundaryPath(line: String): String = when {
    line.startsWith("diff --git ") -> parseGitDiffBoundaryPath(line.removePrefix("diff --git "))
    line.startsWith("diff --cc ") ->
        line.removePrefix("diff --cc ").trim().ifEmpty { "diff" }
    line.startsWith("diff --combined ") ->
        line.removePrefix("diff --combined ").trim().ifEmpty { "diff" }
    else -> line.trim().ifEmpty { "diff" }
}

internal fun isDiffHunkHeader(line: String): Boolean = HUNK_HEADER_PREFIX_REGEX.containsMatchIn(line)

internal fun isDiffHunkHeaderWithSpace(line: String): Boolean = HUNK_HEADER_SPACE_REGEX.containsMatchIn(line)

internal fun parseDiffHunkCounts(line: String): Pair<Int, Int>? {
    val m = HUNK_HEADER_REGEX.find(line) ?: return null
    val oldCount = m.groupValues[2].takeIf { it.isNotEmpty() }?.toIntOrNull() ?: 1
    val newCount = m.groupValues[4].takeIf { it.isNotEmpty() }?.toIntOrNull() ?: 1
    return oldCount to newCount
}

internal fun isDiffFileHeaderTransition(lines: List<String>, idx: Int): Boolean =
    idx + 2 < lines.size &&
        lines[idx].startsWith("--- ") &&
        lines[idx + 1].startsWith("+++ ") &&
        isDiffHunkHeaderWithSpace(lines[idx + 2])

private fun decrementRemaining(rem: Int): Int =
    if (rem > 0 && rem != Int.MAX_VALUE) rem - 1 else rem

internal class DiffHunkTracker {
    private var oldRem = 0
    private var newRem = 0

    val inHunk: Boolean
        get() = oldRem > 0 || newRem > 0

    fun reset() {
        oldRem = 0
        newRem = 0
    }

    fun prepareLine(lines: List<String>, idx: Int) {
        val line = lines[idx]
        if (isDiffFileBoundary(line) || (inHunk && isDiffFileHeaderTransition(lines, idx))) {
            reset()
        }
    }

    fun consume(line: String): DiffLineRole {
        if (isDiffHunkHeader(line)) {
            val counts = parseDiffHunkCounts(line)
            oldRem = counts?.first ?: Int.MAX_VALUE
            newRem = counts?.second ?: Int.MAX_VALUE
            return DiffLineRole.HUNK
        }
        if (!inHunk && (line.startsWith("--- ") || line.startsWith("+++ "))) {
            return DiffLineRole.FILE_HEADER
        }
        return consumeBodyLine(line)
    }

    private fun consumeBodyLine(line: String): DiffLineRole = when {
        line.startsWith("+") -> {
            newRem = decrementRemaining(newRem)
            DiffLineRole.ADD
        }
        line.startsWith("-") -> {
            oldRem = decrementRemaining(oldRem)
            DiffLineRole.DEL
        }
        else -> {
            if (inHunk && line.startsWith(" ")) {
                oldRem = decrementRemaining(oldRem)
                newRem = decrementRemaining(newRem)
            }
            DiffLineRole.CONTEXT
        }
    }
}

internal fun classifyDiffLines(lines: List<String>): List<DiffLineRole> {
    val tracker = DiffHunkTracker()
    return List(lines.size) { idx ->
        tracker.prepareLine(lines, idx)
        tracker.consume(lines[idx])
    }
}
