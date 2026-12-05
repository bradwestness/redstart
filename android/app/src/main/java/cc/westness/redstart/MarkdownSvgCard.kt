package cc.westness.redstart

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.util.LruCache
import android.widget.Toast
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Image
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.caverock.androidsvg.SVG
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import kotlin.math.sqrt
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import org.json.JSONObject

internal data class HostSvgProvider(
    val hostKey: String,
    val fetch: suspend (kind: String, source: String, isDark: Boolean, maxWidthDp: Int?) -> HostSvgFetchResult,
)

internal enum class HostSvgFetchStatus { OK, UNSUPPORTED, TRANSIENT_ERROR }

internal data class HostSvgFetchResult(
    val status: HostSvgFetchStatus,
    val svgXml: String? = null,
)

internal val LocalHostSvgFetcher = compositionLocalOf<HostSvgProvider?> { null }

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

private val DISALLOWED_SVG_TOKENS = listOf("<!doctype", "<!entity", "<script", "<foreignobject", "<use")

internal fun isSafeHostSvg(xml: String): Boolean {
    val trimmed = xml.trimStart()
    if (!trimmed.startsWith("<svg")) return false
    val lower = trimmed.lowercase()
    return DISALLOWED_SVG_TOKENS.none { lower.contains(it) }
}

private object HostSvgCache {
    private const val MAX_CACHE_KB = 12 * 1024
    private const val MAX_NEGATIVE_ENTRIES = 128
    private val bitmapCache = object : LruCache<String, Bitmap>(MAX_CACHE_KB) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            (value.allocationByteCount / 1024).coerceAtLeast(1)
    }
    private val negativeCache = LruCache<String, Boolean>(MAX_NEGATIVE_ENTRIES)
    private val renderSemaphore = Semaphore(permits = 2)
    private val inFlightMutex = Mutex()
    private val inFlight = HashMap<String, CompletableDeferred<Bitmap?>>()

    fun getBitmap(key: String): Bitmap? = synchronized(bitmapCache) { bitmapCache.get(key) }
    fun isUnsupported(key: String): Boolean = synchronized(negativeCache) { negativeCache.get(key) == true }

    suspend fun getOrRender(
        key: String,
        kind: String,
        source: String,
        isDark: Boolean,
        density: Float,
        maxWidthDp: Int?,
        provider: HostSvgProvider,
    ): Bitmap? {
        getBitmap(key)?.let { return it }
        if (isUnsupported(key)) return null
        val (deferred, isLeader) = inFlightMutex.withLock {
            inFlight[key]?.let { it to false } ?: CompletableDeferred<Bitmap?>().also {
                inFlight[key] = it
            } to true
        }
        if (!isLeader) return deferred.await()
        return try {
            val bmp = renderSemaphore.withPermit {
                withContext(Dispatchers.IO) {
                    val fetched = provider.fetch(kind, source, isDark, maxWidthDp)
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
            deferred.complete(null)
            throw ce
        } catch (_: Throwable) {
            deferred.complete(null)
            null
        } finally {
            inFlightMutex.withLock { inFlight.remove(key) }
        }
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

@Composable
internal fun HostSvgCard(
    kind: String,
    source: String,
    isComplete: Boolean,
) {
    val provider = LocalHostSvgFetcher.current
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val density = LocalDensity.current.density
    val densityBucket = (density * 2f).toInt()
    val maxWidthDp = if (kind == "mermaid") {
        ((LocalConfiguration.current.screenWidthDp - 48).coerceIn(280, 1200) / 80) * 80
    } else {
        null
    }
    val hostKey = provider?.hostKey.orEmpty()
    val cacheKey = "$hostKey|$kind|${if (isDark) "dark" else "light"}|$densityBucket|${maxWidthDp ?: 0}|$source"
    var bitmap by remember(cacheKey) { mutableStateOf(HostSvgCache.getBitmap(cacheKey)) }
    var failed by remember(cacheKey) { mutableStateOf(HostSvgCache.isUnsupported(cacheKey)) }
    var showSource by remember(cacheKey) { mutableStateOf(false) }

    LaunchedEffect(cacheKey, isComplete, provider) {
        if (!isComplete || provider == null || bitmap != null || failed) return@LaunchedEffect
        val rendered = HostSvgCache.getOrRender(cacheKey, kind, source, isDark, density, maxWidthDp, provider)
        if (rendered != null) {
            bitmap = rendered
        } else {
            failed = true
        }
    }

    val bmp = bitmap
    if (!isComplete || bmp == null) {
        CodeBlockCard(language = kind, code = source)
        return
    }
    HostSvgRenderedSurface(
        kind = kind,
        source = source,
        bitmap = bmp,
        isDark = isDark,
        showSource = showSource,
        onToggleSource = { showSource = !showSource },
    )
}

@Composable
private fun HostSvgRenderedSurface(
    kind: String,
    source: String,
    bitmap: Bitmap,
    isDark: Boolean,
    showSource: Boolean,
    onToggleSource: () -> Unit,
) {
    val imageBitmap = remember(bitmap) { bitmap.asImageBitmap() }
    val cardBg = if (isDark) Color(0xFF0D1117) else Color(0xFFFFFFFF)
    val headerBg = if (isDark) Color(0xFF161B22) else Color(0xFFEFF2F5)
    val borderColor = if (isDark) Color(0xFF30363D) else Color(0xFFD0D7DE)
    val mutedColor = if (isDark) Color(0xFF8B949E) else Color(0xFF57606A)

    Surface(
        shape = RoundedCornerShape(8.dp),
        color = cardBg,
        border = BorderStroke(1.dp, borderColor),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column {
            HostSvgHeaderRow(
                kind = kind,
                source = source,
                bitmap = bitmap,
                isDark = isDark,
                showSource = showSource,
                headerBg = headerBg,
                mutedColor = mutedColor,
                onToggleSource = onToggleSource,
            )
            if (showSource) {
                val highlighted = remember(source, kind, isDark) {
                    highlightCodeBlock(source, resolveHighlightLanguage(kind, source), isDark = isDark)
                }
                Text(
                    text = highlighted,
                    softWrap = false,
                    style = MaterialTheme.typography.bodySmall.copy(
                        fontFamily = FontFamily.Monospace,
                        lineHeight = 18.sp,
                    ),
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 10.dp, vertical = 8.dp),
                )
            } else {
                val desc = when (kind) {
                    "math" -> "Rendered math equation"
                    "svg" -> "Rendered SVG graphic"
                    else -> "Rendered Mermaid diagram"
                }
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(10.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Image(
                        bitmap = imageBitmap,
                        contentDescription = desc,
                        contentScale = ContentScale.Fit,
                        modifier = Modifier.heightIn(max = 420.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun HostSvgHeaderRow(
    kind: String,
    source: String,
    bitmap: Bitmap,
    isDark: Boolean,
    showSource: Boolean,
    headerBg: Color,
    mutedColor: Color,
    onToggleSource: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val accent = MaterialTheme.colorScheme.primary
    var copied by remember { mutableStateOf(false) }
    var saved by remember { mutableStateOf(false) }
    LaunchedEffect(copied) { if (copied) { delay(1500); copied = false } }
    LaunchedEffect(saved) { if (saved) { delay(1500); saved = false } }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(headerBg)
            .padding(start = 10.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(
            text = kind,
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = mutedColor,
        )
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            IconButton(
                onClick = {
                    scope.launch {
                        val ok = withContext(Dispatchers.IO) {
                            saveSvgBitmapAsPng(context, bitmap, kind, isDark)
                        }
                        if (ok) {
                            saved = true
                            Toast.makeText(context, "Saved to Pictures/Redstart", Toast.LENGTH_SHORT).show()
                        } else {
                            Toast.makeText(context, "Could not save image", Toast.LENGTH_SHORT).show()
                        }
                    }
                },
                modifier = Modifier.size(28.dp),
            ) {
                Icon(
                    imageVector = if (saved) Icons.Default.Check else Icons.Default.Download,
                    contentDescription = "Save image",
                    tint = if (saved) accent else mutedColor,
                    modifier = Modifier.size(15.dp),
                )
            }
            IconButton(onClick = onToggleSource, modifier = Modifier.size(28.dp)) {
                Icon(
                    imageVector = if (showSource) Icons.Default.Image else Icons.Default.Code,
                    contentDescription = if (showSource) "View diagram" else "View source",
                    tint = if (showSource) accent else mutedColor,
                    modifier = Modifier.size(15.dp),
                )
            }
            IconButton(
                onClick = {
                    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                    cm?.setPrimaryClip(ClipData.newPlainText("code", source))
                    copied = true
                },
                modifier = Modifier.size(28.dp),
            ) {
                Icon(
                    imageVector = if (copied) Icons.Default.Check else Icons.Default.ContentCopy,
                    contentDescription = "Copy source",
                    tint = if (copied) accent else mutedColor,
                    modifier = Modifier.size(14.dp),
                )
            }
        }
    }
}
