package cc.westness.redstart

import android.graphics.Bitmap
import android.graphics.Canvas
import android.util.LruCache
import com.caverock.androidsvg.SVG
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import kotlin.math.sqrt
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import org.json.JSONObject

internal data class HostSvgProvider(
    val hostKey: String,
    val export: suspend (
        kind: String,
        source: String,
        isDark: Boolean,
        maxWidthDp: Int?,
        format: DiagramExportFormat,
        backdrop: DiagramExportBackdrop,
    ) -> ByteArray? = { _, _, _, _, _, _ -> null },
    val fetch: suspend (kind: String, source: String, isDark: Boolean, maxWidthDp: Int?) -> HostSvgFetchResult,
)

internal enum class HostSvgFetchStatus { OK, UNSUPPORTED, TRANSIENT_ERROR }

internal data class HostSvgFetchResult(
    val status: HostSvgFetchStatus,
    val svgXml: String? = null,
)

internal object HostSvgClient {
    private const val MAX_SVG_SOURCE_CHARS = 32 * 1024
    private const val MAX_SVG_BYTES = 256 * 1024

    fun fetchRenderedSvg(
        wsUrl: String,
        token: String?,
        kind: String,
        source: String,
        isDark: Boolean,
        maxWidthDp: Int? = null,
    ): HostSvgFetchResult {
        if (wsUrl.isBlank() || source.isBlank() || source.length > MAX_SVG_SOURCE_CHARS) {
            return HostSvgFetchResult(HostSvgFetchStatus.UNSUPPORTED)
        }
        val payload = JSONObject().apply {
            put("kind", kind)
            put("source", source)
            put("theme", if (isDark) "dark" else "light")
            if (maxWidthDp != null && maxWidthDp > 0) put("max_width", maxWidthDp)
        }.toString().toByteArray(Charsets.UTF_8)
        for (url in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/render/svg")) {
            val res = fetchOnce(url, token, payload)
            if (res.status != HostSvgFetchStatus.TRANSIENT_ERROR) return res
        }
        return HostSvgFetchResult(HostSvgFetchStatus.TRANSIENT_ERROR)
    }

    private fun fetchOnce(url: String, token: String?, body: ByteArray): HostSvgFetchResult {
        val conn = runCatching {
            (URL(url).openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                doOutput = true
                connectTimeout = 3500
                readTimeout = 6000
                instanceFollowRedirects = false
                setRequestProperty("Content-Type", "application/json")
                setRequestProperty("Accept", "image/svg+xml")
                if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
            }
        }.getOrNull() ?: return HostSvgFetchResult(HostSvgFetchStatus.TRANSIENT_ERROR)
        return try {
            conn.outputStream.use { it.write(body) }
            val code = conn.responseCode
            if (code in listOf(400, 401, 403, 413, 422)) {
                runCatching { conn.errorStream?.close() }
                return HostSvgFetchResult(HostSvgFetchStatus.UNSUPPORTED)
            }
            if (code !in 200..299) {
                runCatching { conn.errorStream?.close() }
                return HostSvgFetchResult(HostSvgFetchStatus.TRANSIENT_ERROR)
            }
            val ct = conn.contentType?.lowercase().orEmpty()
            if (!ct.startsWith("image/svg+xml")) {
                return HostSvgFetchResult(HostSvgFetchStatus.UNSUPPORTED)
            }
            val raw = conn.inputStream.use { readBounded(it, MAX_SVG_BYTES) }
                ?: return HostSvgFetchResult(HostSvgFetchStatus.UNSUPPORTED)
            val xml = String(raw, Charsets.UTF_8)
            if (!isSafeHostSvg(xml)) {
                return HostSvgFetchResult(HostSvgFetchStatus.UNSUPPORTED)
            }
            HostSvgFetchResult(HostSvgFetchStatus.OK, xml)
        } catch (ce: CancellationException) {
            throw ce
        } catch (_: Throwable) {
            HostSvgFetchResult(HostSvgFetchStatus.TRANSIENT_ERROR)
        } finally {
            conn.disconnect()
        }
    }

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

internal object HostSvgCache {
    private const val MAX_CACHE_KB = 12 * 1024
    private const val MAX_NEGATIVE_ENTRIES = 128
    private val bitmapCache = object : LruCache<String, Bitmap>(MAX_CACHE_KB) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            (value.allocationByteCount / 1024).coerceAtLeast(1)
    }
    private val negativeCache = LruCache<String, Boolean>(MAX_NEGATIVE_ENTRIES)
    private val renderSemaphore = Semaphore(permits = 2)
    private val inFlight = HashMap<String, CompletableDeferred<Bitmap?>>()

    fun getBitmap(key: String): Bitmap? = synchronized(bitmapCache) { bitmapCache.get(key) }
    fun isUnsupported(key: String): Boolean = synchronized(negativeCache) { negativeCache.get(key) == true }
    internal fun inFlightCount(): Int = synchronized(inFlight) { inFlight.size }

    internal fun clearForTests() {
        synchronized(bitmapCache) { bitmapCache.evictAll() }
        synchronized(negativeCache) { negativeCache.evictAll() }
        synchronized(inFlight) { inFlight.clear() }
    }

    private fun acquireInFlight(key: String): Pair<CompletableDeferred<Bitmap?>, Boolean> =
        synchronized(inFlight) {
            val existing = inFlight[key]
            if (existing != null && !existing.isCancelled) {
                existing to false
            } else {
                CompletableDeferred<Bitmap?>().also { inFlight[key] = it } to true
            }
        }

    private fun releaseInFlight(key: String, deferred: CompletableDeferred<Bitmap?>) {
        synchronized(inFlight) {
            if (inFlight[key] === deferred) inFlight.remove(key)
        }
    }

    suspend fun getOrRender(
        key: String,
        kind: String,
        source: String,
        isDark: Boolean,
        density: Float,
        maxWidthDp: Int?,
        provider: HostSvgProvider,
    ): Bitmap? {
        while (true) {
            getBitmap(key)?.let { return it }
            if (isUnsupported(key)) return null
            val (deferred, isLeader) = acquireInFlight(key)
            if (!isLeader) {
                try {
                    return deferred.await()
                } catch (_: CancellationException) {
                    currentCoroutineContext().ensureActive()
                    continue
                }
            }
            return renderAsLeader(key, deferred, density) {
                provider.fetch(kind, source, isDark, maxWidthDp)
            }
        }
    }

    private suspend fun renderAsLeader(
        key: String,
        deferred: CompletableDeferred<Bitmap?>,
        density: Float,
        fetchSvg: suspend () -> HostSvgFetchResult,
    ): Bitmap? = try {
        val bmp = renderSemaphore.withPermit {
            withContext(Dispatchers.IO) {
                val fetched = fetchSvg()
                when (fetched.status) {
                    HostSvgFetchStatus.OK -> fetched.svgXml?.let { rasterizeHostSvg(it, density) }
                    HostSvgFetchStatus.UNSUPPORTED -> {
                        synchronized(negativeCache) { negativeCache.put(key, true) }
                        null
                    }
                    HostSvgFetchStatus.TRANSIENT_ERROR -> null
                }
            }
        }
        if (bmp != null) {
            synchronized(bitmapCache) { bitmapCache.put(key, bmp) }
        }
        deferred.complete(bmp)
        bmp
    } catch (ce: CancellationException) {
        releaseInFlight(key, deferred)
        deferred.cancel(ce)
        throw ce
    } catch (_: Throwable) {
        deferred.complete(null)
        null
    } finally {
        releaseInFlight(key, deferred)
    }
}

private const val MAX_SVG_BITMAP_DIM = 1400
private const val MAX_SVG_BITMAP_PIXELS = 1_000_000f

internal fun rasterizeHostSvg(svgXml: String, scale: Float): Bitmap? {
    if (!isSafeHostSvg(svgXml)) return null
    return runCatching {
        SVG.setInternalEntitiesEnabled(false)
        val svg = SVG.getFromString(svgXml)
        val box = svg.documentViewBox
        val docW = svg.documentWidth.takeIf { it > 0f && it.isFinite() } ?: box?.width() ?: 480f
        val docH = svg.documentHeight.takeIf { it > 0f && it.isFinite() } ?: box?.height() ?: 240f
        val clampedScale = scale.coerceIn(1f, 3f)
        var w = (docW * clampedScale).coerceAtLeast(16f)
        var h = (docH * clampedScale).coerceAtLeast(16f)
        val dimFit = minOf(1f, MAX_SVG_BITMAP_DIM.toFloat() / maxOf(w, h))
        w *= dimFit
        h *= dimFit
        val pixels = w * h
        if (pixels > MAX_SVG_BITMAP_PIXELS) {
            val pxFit = sqrt(MAX_SVG_BITMAP_PIXELS / pixels)
            w *= pxFit
            h *= pxFit
        }
        val bw = w.toInt().coerceAtLeast(16)
        val bh = h.toInt().coerceAtLeast(16)
        svg.setDocumentWidth(bw.toFloat())
        svg.setDocumentHeight(bh.toFloat())
        val bmp = Bitmap.createBitmap(bw, bh, Bitmap.Config.ARGB_8888)
        try {
            svg.renderToCanvas(Canvas(bmp))
            bmp
        } catch (t: Throwable) {
            bmp.recycle()
            throw t
        }
    }.getOrNull()
}
