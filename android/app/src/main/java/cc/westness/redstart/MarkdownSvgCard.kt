package cc.westness.redstart

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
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
import kotlinx.coroutines.delay

internal val LocalHostSvgFetcher = compositionLocalOf<HostSvgProvider?> { null }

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
        CodeBlockCard(
            language = kind,
            code = source,
            isComplete = isComplete && (failed || provider == null),
        )
        return
    }
    HostSvgRenderedSurface(
        kind = kind,
        source = source,
        bitmap = bmp,
        isDark = isDark,
        showSource = showSource,
        onToggleSource = { showSource = !showSource },
        onExport = { format, backdrop ->
            provider?.export?.invoke(kind, source, isDark, maxWidthDp, format, backdrop)
        },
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
    onExport: suspend (DiagramExportFormat, DiagramExportBackdrop) -> ByteArray?,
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
                showSource = showSource,
                headerBg = headerBg,
                mutedColor = mutedColor,
                onToggleSource = onToggleSource,
                onExport = onExport,
            )
            if (showSource) {
                val hlProvider = LocalHostHighlightFetcher.current
                val langHint = if (kind == "svg") "xml" else null
                val hlKey = remember(hlProvider?.hostKey, source, langHint) {
                    if (hlProvider != null && langHint != null) {
                        HostHighlightCache.makeKey(hlProvider.hostKey, source, langHint, null, false)
                    } else {
                        null
                    }
                }
                var sourceHl by remember(hlKey) {
                    mutableStateOf(hlKey?.let { HostHighlightCache.get(it) })
                }
                LaunchedEffect(hlKey, hlProvider) {
                    if (hlProvider == null || hlKey == null) {
                        sourceHl = null
                        return@LaunchedEffect
                    }
                    val cached = HostHighlightCache.get(hlKey)
                    if (cached != null) {
                        sourceHl = cached
                        return@LaunchedEffect
                    }
                    sourceHl = HostHighlightCache.getOrFetch(hlKey) {
                        hlProvider.fetch(source, langHint, null, false)
                    }
                }
                val highlighted = remember(source, sourceHl, isDark) {
                    applySemanticHighlightBlock(source, sourceHl, isDark = isDark)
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
    showSource: Boolean,
    headerBg: Color,
    mutedColor: Color,
    onToggleSource: () -> Unit,
    onExport: suspend (DiagramExportFormat, DiagramExportBackdrop) -> ByteArray?,
) {
    val context = LocalContext.current
    val accent = MaterialTheme.colorScheme.primary
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(copied) { if (copied) { delay(1500); copied = false } }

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
        val nudgeController = LocalNudgeController.current
        Row(
            modifier = Modifier.nudgeAnchor(NudgeId.DIAGRAM_EXPORT),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            DiagramExportMenuButton(
                kind = kind,
                mutedColor = mutedColor,
                accent = accent,
                onExport = { fmt, bg ->
                    nudgeController?.markUsed(NudgeId.DIAGRAM_EXPORT)
                    onExport(fmt, bg)
                },
            )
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
