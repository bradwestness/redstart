package cc.westness.redstart

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.Base64
import android.util.LruCache
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.BrokenImage
import androidx.compose.material.icons.filled.CheckBox
import androidx.compose.material.icons.filled.CheckBoxOutlineBlank
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalChatTypography
import java.net.HttpURLConnection
import java.net.URL
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private object MarkdownImageCache {
    // 24 MB memory-bounded LRU cache keyed by URL (sized in kilobytes).
    private const val MAX_CACHE_KB = 24 * 1024
    private val cache = object : LruCache<String, Bitmap>(MAX_CACHE_KB) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            (value.allocationByteCount / 1024).coerceAtLeast(1)
    }

    fun get(url: String): Bitmap? = synchronized(cache) { cache.get(url) }
    fun put(url: String, bmp: Bitmap) = synchronized(cache) { cache.put(url, bmp) }
}

private const val MAX_MARKDOWN_IMAGE_BYTES = 8 * 1024 * 1024
private const val MAX_MARKDOWN_IMAGE_DIM = 1600

private fun decodeBoundedBitmap(bytes: ByteArray, maxDim: Int): Bitmap? = runCatching {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return@runCatching null
    val sample = ImageAttachmentEncoder.computeInSampleSize(bounds.outWidth, bounds.outHeight, maxDim)
    val opts = BitmapFactory.Options().apply { inSampleSize = sample }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
}.getOrNull()

private suspend fun loadMarkdownBitmap(url: String): Bitmap? = withContext(Dispatchers.IO) {
    MarkdownImageCache.get(url)?.let { return@withContext it }
    val bytes = runCatching {
        if (url.startsWith("data:image/", ignoreCase = true)) {
            val comma = url.indexOf(',')
            if (comma < 0) return@runCatching null
            val encoded = url.substring(comma + 1)
            if (encoded.length > MAX_MARKDOWN_IMAGE_BYTES * 2) return@runCatching null
            Base64.decode(encoded, Base64.DEFAULT)
        } else if (url.startsWith("https://", ignoreCase = true) || url.startsWith("http://", ignoreCase = true)) {
            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                connectTimeout = 6000
                readTimeout = 8000
                instanceFollowRedirects = false
                setRequestProperty("User-Agent", "Redstart/1.0")
            }
            try {
                if (conn.responseCode !in 200..299) return@runCatching null
                conn.inputStream.use { stream ->
                    val out = java.io.ByteArrayOutputStream()
                    val buf = ByteArray(8192)
                    var total = 0
                    while (true) {
                        val n = stream.read(buf)
                        if (n <= 0) break
                        total += n
                        if (total > MAX_MARKDOWN_IMAGE_BYTES) return@runCatching null
                        out.write(buf, 0, n)
                    }
                    out.toByteArray()
                }
            } finally {
                conn.disconnect()
            }
        } else {
            null
        }
    }.getOrNull() ?: return@withContext null

    if (bytes.isEmpty() || bytes.size > MAX_MARKDOWN_IMAGE_BYTES) return@withContext null
    val bmp = decodeBoundedBitmap(bytes, MAX_MARKDOWN_IMAGE_DIM) ?: return@withContext null
    MarkdownImageCache.put(url, bmp)
    bmp
}

@Composable
fun MarkdownText(
    markdown: String,
    modifier: Modifier = Modifier,
    isStreaming: Boolean = false,
    snapInitial: Boolean = false,
) {
    val smoothed = rememberSmoothedStreamingState(
        text = markdown,
        isStreaming = isStreaming,
        snapInitial = snapInitial,
    )
    val smoothedMarkdown = smoothed.text
    val effectiveStreaming = isStreaming || smoothed.isDraining
    val displayMarkdown = remember(smoothedMarkdown, effectiveStreaming) {
        if (effectiveStreaming) healStreamingMarkdown(smoothedMarkdown) else smoothedMarkdown
    }
    val blocks = rememberStreamingMarkdownBlocks(displayMarkdown, effectiveStreaming)
    val codeBg = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.62f)
    val primaryColor = MaterialTheme.colorScheme.primary
    val settledBlockCount = remember { blocks.size }
    val caretAlpha = rememberStreamingCaretAlpha(active = effectiveStreaming)

    SelectionContainer {
        Column(
            modifier = modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            blocks.forEachIndexed { idx, block ->
                val isTailStreamingBlock = effectiveStreaming && idx == blocks.lastIndex
                val shouldAnimateBlock = effectiveStreaming && idx >= settledBlockCount
                StreamingBlockReveal(animateEntrance = shouldAnimateBlock) {
                    MarkdownBlockItem(
                        block = block,
                        codeBg = codeBg,
                        primaryColor = primaryColor,
                        caretAlpha = if (isTailStreamingBlock) caretAlpha else 0f,
                    )
                }
            }
        }
    }
}

@Composable
private fun MarkdownBlockItem(
    block: MdBlock,
    codeBg: Color,
    primaryColor: Color,
    caretAlpha: Float,
) {
    when (block) {
        is MdBlock.TextBlock -> {
            val context = LocalContext.current
            val workspaceFileHandler = LocalWorkspaceFileHandler.current
            val openUrl: (String) -> Unit = remember(context) {
                { safeUrl ->
                    runCatching {
                        val intent = android.content.Intent(
                            android.content.Intent.ACTION_VIEW,
                            android.net.Uri.parse(safeUrl),
                        )
                        context.startActivity(intent)
                    }
                }
            }
            val chatTypography = LocalChatTypography.current
            val baseAnnotated = rememberStreamingInlineMarkdown(
                text = block.text,
                isStreaming = caretAlpha > 0f,
                codeBg = codeBg,
                primaryColor = primaryColor,
                workspaceFileHandler = workspaceFileHandler,
                onOpenUrl = openUrl,
                codeFontFamily = chatTypography.codeFontFamily,
            )
            val fadedAnnotated = rememberStreamingTextFade(
                annotated = baseAnnotated,
                isStreaming = caretAlpha > 0f,
                textColor = MaterialTheme.colorScheme.onSurface,
            )
            val displayText = if (caretAlpha > 0f) {
                fadedAnnotated.withStreamingCaret(primaryColor, caretAlpha)
            } else {
                fadedAnnotated
            }
            Text(
                text = displayText,
                style = chatTypography.bodyStyle,
            )
        }
        is MdBlock.CodeBlock -> {
            val lang = block.language.lowercase()
            if (lang == "mermaid" || lang == "svg") {
                HostSvgCard(kind = lang, source = block.code, isComplete = block.closed || caretAlpha <= 0f)
            } else {
                CodeBlockCard(
                    language = block.language,
                    code = block.code,
                    isComplete = block.closed || caretAlpha <= 0f,
                )
            }
        }
        is MdBlock.MathBlock -> HostSvgCard(kind = "math", source = block.latex, isComplete = block.closed)
        is MdBlock.TableBlock -> MarkdownTableCard(
            table = block,
            codeBg = codeBg,
            primaryColor = primaryColor,
            isStreaming = caretAlpha > 0f,
        )
        is MdBlock.ImageBlock -> MarkdownImageCard(alt = block.alt, url = block.url)
        is MdBlock.BlockquoteBlock -> MarkdownBlockquoteCard(
            text = block.text,
            codeBg = codeBg,
            primaryColor = primaryColor,
            caretAlpha = caretAlpha,
        )
        is MdBlock.CalloutBlock -> MarkdownCalloutCard(
            kind = block.kind,
            text = block.text,
            codeBg = codeBg,
            primaryColor = primaryColor,
            caretAlpha = caretAlpha,
        )
        is MdBlock.TaskListBlock -> MarkdownTaskList(
            items = block.items,
            codeBg = codeBg,
            primaryColor = primaryColor,
        )
        MdBlock.HorizontalRule -> HorizontalDivider(
            color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.65f),
            modifier = Modifier.padding(vertical = 2.dp),
        )
    }
}

@Composable
internal fun MarkdownImageCard(alt: String, url: String) {
    if (tryRenderWorkspaceMediaCard(alt, url)) return
    val isInlineData = url.startsWith("data:image/", ignoreCase = true)
    var bitmap by remember(url) { mutableStateOf(MarkdownImageCache.get(url)) }
    var userApprovedLoad by remember(url) { mutableStateOf(isInlineData || bitmap != null) }
    var loading by remember(url) { mutableStateOf(false) }
    var failed by remember(url) { mutableStateOf(false) }

    LaunchedEffect(url, userApprovedLoad) {
        if (userApprovedLoad && bitmap == null && !failed) {
            loading = true
            val loaded = loadMarkdownBitmap(url)
            bitmap = loaded
            failed = loaded == null
            loading = false
        }
    }

    val hostLabel = remember(url) {
        runCatching { java.net.URI(url).host }.getOrNull()?.takeIf { it.isNotBlank() } ?: url.take(48)
    }

    Surface(
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f)),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            when {
                bitmap != null -> {
                    Image(
                        bitmap = bitmap!!.asImageBitmap(),
                        contentDescription = alt.ifBlank { "Image" },
                        contentScale = ContentScale.Fit,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 320.dp)
                            .clip(RoundedCornerShape(6.dp)),
                    )
                }
                !userApprovedLoad -> {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { userApprovedLoad = true }
                            .padding(6.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Default.BrokenImage,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(18.dp),
                        )
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = "Tap to load external image",
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.primary,
                            )
                            Text(
                                text = alt.ifBlank { hostLabel },
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
                loading -> {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(100.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(22.dp),
                            strokeWidth = 2.dp,
                        )
                    }
                }
                else -> {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.padding(4.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Default.BrokenImage,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(18.dp),
                        )
                        Text(
                            text = alt.ifBlank { url },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
            if (alt.isNotBlank() && bitmap != null) {
                Text(
                    text = alt,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun MarkdownBlockquoteCard(
    text: String,
    codeBg: Color,
    primaryColor: Color,
    caretAlpha: Float = 0f,
) {
    val workspaceFileHandler = LocalWorkspaceFileHandler.current
    val chatTypography = LocalChatTypography.current
    val baseAnnotated = remember(text, codeBg, primaryColor, workspaceFileHandler, chatTypography.codeFontFamily) {
        renderInlineMarkdown(
            text = text,
            codeBg = codeBg,
            primaryColor = primaryColor,
            onWorkspaceFile = workspaceFileHandler,
            codeFontFamily = chatTypography.codeFontFamily,
        )
    }
    val fadedAnnotated = rememberStreamingTextFade(
        annotated = baseAnnotated,
        isStreaming = caretAlpha > 0f,
        textColor = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    val annotated = if (caretAlpha > 0f) {
        fadedAnnotated.withStreamingCaret(primaryColor, caretAlpha)
    } else {
        fadedAnnotated
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(IntrinsicSize.Min)
            .clip(RoundedCornerShape(6.dp))
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f)),
    ) {
        Box(
            modifier = Modifier
                .width(3.dp)
                .fillMaxHeight()
                .background(primaryColor.copy(alpha = 0.75f)),
        )
        Text(
            text = annotated,
            style = chatTypography.bodyStyle.copy(fontStyle = FontStyle.Italic),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
        )
    }
}

@Composable
private fun MarkdownTaskList(
    items: List<TaskListItem>,
    codeBg: Color,
    primaryColor: Color,
) {
    val context = LocalContext.current
    val workspaceFileHandler = LocalWorkspaceFileHandler.current
    val openUrl: (String) -> Unit = remember(context) {
        { safeUrl ->
            runCatching {
                context.startActivity(
                    android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(safeUrl)),
                )
            }
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        items.forEach { item ->
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = (item.indentLevel * 14).dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Icon(
                    imageVector = if (item.checked) Icons.Default.CheckBox else Icons.Default.CheckBoxOutlineBlank,
                    contentDescription = if (item.checked) "Completed" else "Pending",
                    tint = if (item.checked) primaryColor else MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier
                        .padding(top = 2.dp)
                        .size(16.dp),
                )
                MarkdownTaskItemContent(
                    item = item,
                    codeBg = codeBg,
                    primaryColor = primaryColor,
                    openUrl = openUrl,
                    workspaceFileHandler = workspaceFileHandler,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}
