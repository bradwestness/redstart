package cc.westness.redstart

import android.graphics.Bitmap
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
import androidx.compose.material.icons.filled.BrokenImage
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.Movie
import androidx.compose.material.icons.filled.MusicNote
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
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import cc.westness.redstart.ui.theme.LocalChatTypography
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
internal fun tryRenderWorkspaceMediaCard(alt: String, url: String): Boolean {
    val mediaCtx = LocalWorkspaceMediaContext.current ?: return false
    val target = remember(url, mediaCtx.cwd) { resolveMarkdownWorkspaceMedia(url, mediaCtx.cwd) } ?: return false
    MarkdownWorkspaceMediaCard(alt = alt, target = target, mediaCtx = mediaCtx)
    return true
}

@Composable
internal fun MarkdownWorkspaceMediaCard(
    alt: String,
    target: WorkspaceMediaTarget,
    mediaCtx: WorkspaceMediaContext,
    modifier: Modifier = Modifier,
) {
    val caption = alt.trim().ifEmpty { target.fileName }
    var badgeDetail by remember(mediaCtx.wsUrl, target.cacheKey) { mutableStateOf(target.badgeLabel) }

    Surface(
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.65f)),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column {
            WorkspaceMediaHeaderBar(
                caption = caption,
                badge = badgeDetail,
                kind = target.kind,
                fileName = target.fileName,
                onDownload = { mediaCtx.onDownload(target.fetchPath, target.fetchCwd) },
            )
            when (target.kind) {
                WorkspaceMediaKind.IMAGE, WorkspaceMediaKind.SVG -> WorkspaceImageBody(
                    caption = caption,
                    target = target,
                    mediaCtx = mediaCtx,
                    onDimensionsReady = { w, h -> badgeDetail = "${w}×${h} · ${target.badgeLabel}" },
                )
                WorkspaceMediaKind.AUDIO -> WorkspaceAudioPlayerBody(
                    target = target,
                    mediaCtx = mediaCtx,
                )
                WorkspaceMediaKind.VIDEO -> WorkspaceVideoPlayerBody(
                    target = target,
                    mediaCtx = mediaCtx,
                )
            }
        }
    }
}

@Composable
private fun WorkspaceMediaHeaderBar(
    caption: String,
    badge: String,
    kind: WorkspaceMediaKind,
    fileName: String,
    onDownload: () -> Unit,
) {
    val icon = when (kind) {
        WorkspaceMediaKind.AUDIO -> Icons.Default.MusicNote
        WorkspaceMediaKind.VIDEO -> Icons.Default.Movie
        WorkspaceMediaKind.IMAGE, WorkspaceMediaKind.SVG -> Icons.Default.Image
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f))
            .padding(start = 10.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            modifier = Modifier.weight(1f),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(15.dp),
            )
            Text(
                text = caption,
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Row(
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = badge,
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.8f),
            )
            IconButton(
                onClick = onDownload,
                modifier = Modifier.size(28.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.Download,
                    contentDescription = "Download $fileName",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }
}

private sealed interface WorkspaceImageLoadState {
    data object Loading : WorkspaceImageLoadState
    data class Ready(val bitmap: Bitmap) : WorkspaceImageLoadState
    data object Failed : WorkspaceImageLoadState
}

@Composable
private fun WorkspaceImageBody(
    caption: String,
    target: WorkspaceMediaTarget,
    mediaCtx: WorkspaceMediaContext,
    onDimensionsReady: (Int, Int) -> Unit,
) {
    val hostCacheKey = remember(mediaCtx.wsUrl, target.cacheKey) { target.hostCacheKey(mediaCtx.wsUrl) }
    val cached = remember(hostCacheKey) { WorkspaceMediaBitmapCache.get(hostCacheKey) }
    val loadState by produceState<WorkspaceImageLoadState>(
        initialValue = if (cached != null) WorkspaceImageLoadState.Ready(cached) else WorkspaceImageLoadState.Loading,
        hostCacheKey,
        mediaCtx.token,
    ) {
        if (cached != null) {
            value = WorkspaceImageLoadState.Ready(cached)
            return@produceState
        }
        value = WorkspaceImageLoadState.Loading
        val bmp = withContext(Dispatchers.IO) {
            if (target.kind == WorkspaceMediaKind.SVG) {
                fetchWorkspaceSanitizedSvgBitmap(mediaCtx.wsUrl, mediaCtx.token, target.fetchCwd, target.fetchPath)
            } else {
                fetchWorkspaceRasterBitmap(mediaCtx.wsUrl, mediaCtx.token, target.fetchCwd, target.fetchPath)
            }
        }
        if (bmp != null) {
            WorkspaceMediaBitmapCache.put(hostCacheKey, bmp)
            value = WorkspaceImageLoadState.Ready(bmp)
        } else {
            value = WorkspaceImageLoadState.Failed
        }
    }

    var zoomed by remember { mutableStateOf(false) }

    when (val state = loadState) {
        WorkspaceImageLoadState.Loading -> Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(100.dp),
            contentAlignment = Alignment.Center,
        ) {
            CircularProgressIndicator(modifier = Modifier.size(22.dp), strokeWidth = 2.dp)
        }
        WorkspaceImageLoadState.Failed -> Row(
            modifier = Modifier.padding(10.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.Default.BrokenImage,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(18.dp),
            )
            Text(
                text = "Preview unavailable (${target.fileName})",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        is WorkspaceImageLoadState.Ready -> {
            LaunchedEffect(state.bitmap) {
                onDimensionsReady(state.bitmap.width, state.bitmap.height)
            }
            Image(
                bitmap = state.bitmap.asImageBitmap(),
                contentDescription = caption,
                contentScale = ContentScale.Fit,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 320.dp)
                    .padding(8.dp)
                    .clip(RoundedCornerShape(6.dp))
                    .clickable { zoomed = true },
            )
            if (zoomed) {
                WorkspaceMediaZoomDialog(
                    bitmap = state.bitmap,
                    caption = caption,
                    onDownload = { mediaCtx.onDownload(target.fetchPath, target.fetchCwd) },
                    onDismiss = { zoomed = false },
                )
            }
        }
    }
}

@Composable
private fun WorkspaceMediaZoomDialog(
    bitmap: Bitmap,
    caption: String,
    onDownload: () -> Unit,
    onDismiss: () -> Unit,
) {
    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(Color.Black.copy(alpha = 0.92f))
                .clickable(onClick = onDismiss),
        ) {
            Image(
                bitmap = bitmap.asImageBitmap(),
                contentDescription = caption,
                contentScale = ContentScale.Fit,
                modifier = Modifier
                    .fillMaxSize()
                    .padding(16.dp),
            )
            Row(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(14.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                IconButton(onClick = onDownload) {
                    Icon(Icons.Default.Download, contentDescription = "Download", tint = Color.White)
                }
                IconButton(onClick = onDismiss) {
                    Icon(Icons.Default.Close, contentDescription = "Close", tint = Color.White)
                }
            }
        }
    }
}

@Composable
internal fun MarkdownTaskItemContent(
    item: TaskListItem,
    codeBg: Color,
    primaryColor: Color,
    openUrl: (String) -> Unit,
    workspaceFileHandler: ((String) -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val chatTypography = LocalChatTypography.current
    val textColor = if (item.checked) {
        MaterialTheme.colorScheme.onSurfaceVariant
    } else {
        MaterialTheme.colorScheme.onSurface
    }
    val segments = remember(item.text) { splitLineWithInlineImages(item.text) { MdBlock.TextBlock(it) } }
    if (segments == null) {
        val annotated = remember(item.text, item.checked, codeBg, primaryColor, workspaceFileHandler, chatTypography.codeFontFamily) {
            buildAnnotatedString {
                if (item.checked) {
                    withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) {
                        appendFormattedRuns(
                            item.text, codeBg, primaryColor, openUrl, workspaceFileHandler, chatTypography.codeFontFamily,
                        )
                    }
                } else {
                    appendFormattedRuns(
                        item.text, codeBg, primaryColor, openUrl, workspaceFileHandler, chatTypography.codeFontFamily,
                    )
                }
            }
        }
        Text(
            text = annotated,
            style = chatTypography.bodyStyle,
            color = textColor,
            modifier = modifier,
        )
        return
    }
    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        segments.forEach { seg ->
            when (seg) {
                is MdBlock.ImageBlock -> MarkdownImageCard(alt = seg.alt, url = seg.url)
                is MdBlock.TextBlock -> {
                    val annotated = remember(seg.text, item.checked, codeBg, primaryColor, workspaceFileHandler, chatTypography.codeFontFamily) {
                        buildAnnotatedString {
                            if (item.checked) {
                                withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) {
                                    appendFormattedRuns(
                                        seg.text, codeBg, primaryColor, openUrl, workspaceFileHandler, chatTypography.codeFontFamily,
                                    )
                                }
                            } else {
                                appendFormattedRuns(
                                    seg.text, codeBg, primaryColor, openUrl, workspaceFileHandler, chatTypography.codeFontFamily,
                                )
                            }
                        }
                    }
                    Text(
                        text = annotated,
                        style = chatTypography.bodyStyle,
                        color = textColor,
                    )
                }
                else -> Unit
            }
        }
    }
}
