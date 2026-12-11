package cc.westness.redstart

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AudioFile
import androidx.compose.material.icons.filled.BrokenImage
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.Movie
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private const val MAX_TOOL_PREVIEW_DIM = 1024
private const val TOOL_PREVIEW_CACHE_KB = 8 * 1024 // 8 MB

private data class DecodedToolBitmap(
    val bitmap: Bitmap,
    val originalWidth: Int,
    val originalHeight: Int,
)

private object ToolMediaBitmapCache {
    private val cache = object : LruCache<String, DecodedToolBitmap>(TOOL_PREVIEW_CACHE_KB) {
        override fun sizeOf(key: String, value: DecodedToolBitmap): Int =
            (value.bitmap.allocationByteCount / 1024).coerceAtLeast(1)
    }

    fun get(key: String): DecodedToolBitmap? = cache.get(key)
    fun put(key: String, value: DecodedToolBitmap) {
        cache.put(key, value)
    }
}

private fun decodeBoundedToolBitmap(bytes: ByteArray): DecodedToolBitmap? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    val origW = bounds.outWidth
    val origH = bounds.outHeight
    if (origW <= 0 || origH <= 0) return null

    var sample = 1
    while ((origW / sample) > MAX_TOOL_PREVIEW_DIM || (origH / sample) > MAX_TOOL_PREVIEW_DIM) {
        sample *= 2
    }
    val opts = BitmapFactory.Options().apply { inSampleSize = sample }
    val bmp = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts) ?: return null
    return DecodedToolBitmap(bmp, origW, origH)
}

@Composable
internal fun ToolMediaPreviewCard(
    target: ToolMediaTarget,
    fallbackDetail: String,
    loadMediaBytes: (suspend (cwd: String, path: String) -> ByteArray?)?,
    modifier: Modifier = Modifier,
) {
    val cacheKey = "${LocalWorkspaceMediaContext.current?.wsUrl?.let(ServerUrlResolver::canonicalHostBaseUrl).orEmpty()}\u0000${target.fetchCwd}/${target.fetchPath}"
    var decoded by remember(cacheKey) { mutableStateOf(ToolMediaBitmapCache.get(cacheKey)) }
    var loading by remember(cacheKey) { mutableStateOf(false) }
    var failed by remember(cacheKey) { mutableStateOf(false) }
    var showFullscreen by remember(cacheKey) { mutableStateOf(false) }

    LaunchedEffect(cacheKey, target.isRenderableImage) {
        if (!target.isRenderableImage || decoded != null || failed || loadMediaBytes == null) return@LaunchedEffect
        loading = true
        val result = withContext(Dispatchers.IO) {
            for ((candCwd, candPath) in target.allCandidates) {
                val bytes = runCatching { loadMediaBytes(candCwd, candPath) }.getOrNull() ?: continue
                val bmp = decodeBoundedToolBitmap(bytes)
                if (bmp != null) return@withContext bmp
            }
            null
        }
        if (result != null) {
            ToolMediaBitmapCache.put(cacheKey, result)
            decoded = result
        } else {
            failed = true
        }
        loading = false
    }

    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.7f)),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            when {
                target.isRenderableImage && decoded != null -> {
                    val item = decoded!!
                    Image(
                        bitmap = item.bitmap.asImageBitmap(),
                        contentDescription = target.fileName,
                        contentScale = ContentScale.Fit,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 320.dp)
                            .clip(RoundedCornerShape(6.dp))
                            .background(Color(0xFF0B0F17))
                            .clickable { showFullscreen = true },
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = target.fileName,
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            text = "${item.originalWidth}×${item.originalHeight} · ${target.badgeLabel}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.8f),
                        )
                    }
                }
                target.isRenderableImage && loading -> {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(110.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(18.dp),
                                strokeWidth = 2.dp,
                            )
                            Text(
                                text = "Loading ${target.fileName}…",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
                else -> {
                    val icon = when {
                        target.mimeType.startsWith("image/") -> if (failed) Icons.Default.BrokenImage else Icons.Default.Image
                        target.mimeType.startsWith("audio/") -> Icons.Default.AudioFile
                        target.mimeType.startsWith("video/") -> Icons.Default.Movie
                        else -> Icons.Default.Description
                    }
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.padding(4.dp),
                    ) {
                        Icon(
                            imageVector = icon,
                            contentDescription = target.mimeType,
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(20.dp),
                        )
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = target.fileName,
                                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.onSurface,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = if (failed) {
                                    "Preview unavailable (${target.mimeType})"
                                } else {
                                    fallbackDetail.ifBlank { target.mimeType }
                                },
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
        }
    }

    if (showFullscreen && decoded != null) {
        Dialog(
            onDismissRequest = { showFullscreen = false },
            properties = DialogProperties(usePlatformDefaultWidth = false),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color.Black.copy(alpha = 0.94f))
                    .clickable { showFullscreen = false }
                    .padding(16.dp),
            ) {
                Image(
                    bitmap = decoded!!.bitmap.asImageBitmap(),
                    contentDescription = target.fileName,
                    contentScale = ContentScale.Fit,
                    modifier = Modifier
                        .fillMaxSize()
                        .align(Alignment.Center),
                )
                Surface(
                    color = Color.Black.copy(alpha = 0.65f),
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier
                        .align(Alignment.TopStart)
                        .padding(top = 8.dp),
                ) {
                    Text(
                        text = "${target.fileName} (${decoded!!.originalWidth}×${decoded!!.originalHeight})",
                        style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                        color = Color.White,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                    )
                }
                IconButton(
                    onClick = { showFullscreen = false },
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(top = 4.dp),
                ) {
                    Icon(
                        imageVector = Icons.Default.Close,
                        contentDescription = "Close preview",
                        tint = Color.White,
                    )
                }
            }
        }
    }
}
