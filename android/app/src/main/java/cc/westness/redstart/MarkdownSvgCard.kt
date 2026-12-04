package cc.westness.redstart

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.util.LruCache
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.material.icons.filled.ContentCopy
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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.caverock.androidsvg.SVG
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import org.json.JSONObject

internal val LocalHostSvgFetcher =
    compositionLocalOf<(suspend (kind: String, source: String, isDark: Boolean) -> String?)?> { null }

internal object HostSvgClient {
    private const val MAX_SVG_BYTES = 2 * 1024 * 1024

    fun fetchRenderedSvg(
        wsUrl: String,
        token: String?,
        kind: String,
        source: String,
        isDark: Boolean,
    ): String? {
        if (wsUrl.isBlank() || source.isBlank()) return null
        val payload = JSONObject().apply {
            put("kind", kind)
            put("source", source)
            put("theme", if (isDark) "dark" else "light")
        }.toString().toByteArray(Charsets.UTF_8)
        for (url in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/render/svg")) {
            val (svg, stop) = fetchOnce(url, token, payload)
            if (svg != null) return svg
            if (stop) return null
        }
        return null
    }

    private fun fetchOnce(url: String, token: String?, body: ByteArray): Pair<String?, Boolean> {
        var stop = false
        val svg = runCatching {
            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                doOutput = true
                connectTimeout = 3500
                readTimeout = 6000
                instanceFollowRedirects = false
                setRequestProperty("Content-Type", "application/json")
                setRequestProperty("Accept", "image/svg+xml")
                if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
            }
            try {
                conn.outputStream.use { it.write(body) }
                val code = conn.responseCode
                if (code in listOf(400, 401, 403, 413, 422)) {
                    stop = true
                    return@runCatching null
                }
                if (code !in 200..299) return@runCatching null
                val raw = conn.inputStream.use { stream ->
                    val out = ByteArrayOutputStream()
                    val buf = ByteArray(8192)
                    var total = 0
                    while (true) {
                        val n = stream.read(buf)
                        if (n <= 0) break
                        total += n
                        if (total > MAX_SVG_BYTES) return@use null
                        out.write(buf, 0, n)
                    }
                    out.toByteArray()
                } ?: return@runCatching null
                String(raw, Charsets.UTF_8).takeIf { it.trimStart().startsWith("<svg") }
            } finally {
                conn.disconnect()
            }
        }.getOrNull()
        return svg to stop
    }
}

private object HostSvgBitmapCache {
    private const val MAX_CACHE_KB = 12 * 1024
    private val cache = object : LruCache<String, Bitmap>(MAX_CACHE_KB) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            (value.allocationByteCount / 1024).coerceAtLeast(1)
    }

    fun get(key: String): Bitmap? = synchronized(cache) { cache.get(key) }
    fun put(key: String, bmp: Bitmap) = synchronized(cache) { cache.put(key, bmp) }
}

private const val MAX_SVG_BITMAP_DIM = 1600

private fun rasterizeHostSvg(svgXml: String, scale: Float): Bitmap? = runCatching {
    val svg = SVG.getFromString(svgXml)
    val box = svg.documentViewBox
    val docW = svg.documentWidth.takeIf { it > 0f } ?: box?.width() ?: 480f
    val docH = svg.documentHeight.takeIf { it > 0f } ?: box?.height() ?: 240f
    val clampedScale = scale.coerceIn(1f, 3f)
    val rawW = (docW * clampedScale).toInt().coerceAtLeast(16)
    val rawH = (docH * clampedScale).toInt().coerceAtLeast(16)
    val fit = minOf(1f, MAX_SVG_BITMAP_DIM.toFloat() / maxOf(rawW, rawH).toFloat())
    val w = (rawW * fit).toInt().coerceAtLeast(16)
    val h = (rawH * fit).toInt().coerceAtLeast(16)
    svg.setDocumentWidth(w.toFloat())
    svg.setDocumentHeight(h.toFloat())
    val bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(bmp)
    svg.renderToCanvas(canvas)
    bmp
}.getOrNull()

@Composable
internal fun HostSvgCard(
    kind: String,
    source: String,
    isComplete: Boolean,
) {
    val fetcher = LocalHostSvgFetcher.current
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val density = LocalDensity.current.density
    val cacheKey = "$kind:${if (isDark) "dark" else "light"}:$source"
    var bitmap by remember(cacheKey) { mutableStateOf(HostSvgBitmapCache.get(cacheKey)) }
    var failed by remember(cacheKey) { mutableStateOf(false) }
    var showSource by remember(cacheKey) { mutableStateOf(false) }

    LaunchedEffect(cacheKey, isComplete, fetcher) {
        if (!isComplete || fetcher == null || bitmap != null || failed) return@LaunchedEffect
        val rendered = withContext(Dispatchers.IO) {
            val xml = fetcher(kind, source, isDark) ?: return@withContext null
            rasterizeHostSvg(xml, density)
        }
        if (rendered != null) {
            HostSvgBitmapCache.put(cacheKey, rendered)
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
    val context = LocalContext.current
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1500)
            copied = false
        }
    }
    val cardBg = if (isDark) Color(0xFF0D1117) else Color(0xFFFFFFFF)
    val headerBg = if (isDark) Color(0xFF161B22) else Color(0xFFEFF2F5)
    val borderColor = if (isDark) Color(0xFF30363D) else Color(0xFFD0D7DE)
    val mutedColor = if (isDark) Color(0xFF8B949E) else Color(0xFF57606A)
    val accent = MaterialTheme.colorScheme.primary

    Surface(
        shape = RoundedCornerShape(8.dp),
        color = cardBg,
        border = BorderStroke(1.dp, borderColor),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column {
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
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = if (showSource) "Diagram" else "Source",
                        style = MaterialTheme.typography.labelSmall,
                        color = accent,
                        modifier = Modifier
                            .clickable(onClick = onToggleSource)
                            .padding(horizontal = 6.dp, vertical = 4.dp),
                    )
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
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(10.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Image(
                        bitmap = bitmap.asImageBitmap(),
                        contentDescription = if (kind == "math") "Rendered math equation" else "Rendered Mermaid diagram",
                        contentScale = ContentScale.Fit,
                        modifier = Modifier.heightIn(max = 420.dp),
                    )
                }
            }
        }
    }
}
