package cc.westness.redstart

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.Base64
import android.util.LruCache
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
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
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.BrokenImage
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.CheckBox
import androidx.compose.material.icons.filled.CheckBoxOutlineBlank
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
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
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.net.HttpURLConnection
import java.net.URL
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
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
) {
    val blocks = remember(markdown) { parseMarkdownBlocks(markdown) }
    val codeBg = MaterialTheme.colorScheme.surfaceVariant
    val primaryColor = MaterialTheme.colorScheme.primary
    val settledBlockCount = remember { blocks.size }
    val caretAlpha = rememberStreamingCaretAlpha(active = isStreaming)

    SelectionContainer {
        Column(
            modifier = modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            blocks.forEachIndexed { idx, block ->
                val isTailStreamingBlock = isStreaming && idx == blocks.lastIndex
                val shouldAnimateBlock = isStreaming && idx >= settledBlockCount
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
            val baseAnnotated = remember(block.text, codeBg, primaryColor, workspaceFileHandler, context) {
                renderInlineMarkdown(
                    text = block.text,
                    codeBg = codeBg,
                    primaryColor = primaryColor,
                    onWorkspaceFile = workspaceFileHandler,
                ) { safeUrl ->
                    runCatching {
                        val intent = android.content.Intent(
                            android.content.Intent.ACTION_VIEW,
                            android.net.Uri.parse(safeUrl),
                        )
                        context.startActivity(intent)
                    }
                }
            }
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
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        is MdBlock.CodeBlock -> {
            val lang = block.language.lowercase()
            if (lang == "mermaid" || lang == "svg") {
                HostSvgCard(kind = lang, source = block.code, isComplete = block.closed)
            } else {
                CodeBlockCard(language = block.language, code = block.code)
            }
        }
        is MdBlock.MathBlock -> HostSvgCard(kind = "math", source = block.latex, isComplete = block.closed)
        is MdBlock.TableBlock -> MarkdownTableCard(
            table = block,
            codeBg = codeBg,
            primaryColor = primaryColor,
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
private fun MarkdownTableCard(
    table: MdBlock.TableBlock,
    codeBg: Color,
    primaryColor: Color,
) {
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val borderColor = if (isDark) Color(0xFF1E293B) else Color(0xFFD0D7DE)
    val headerBg = if (isDark) Color(0xFF132036) else Color(0xFFEFF2F5)
    val stripeBg = if (isDark) Color(0xFF0D1626) else Color(0xFFF8FAFC)
    val colCount = table.headers.size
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

    Surface(
        shape = RoundedCornerShape(8.dp),
        border = BorderStroke(1.dp, borderColor),
        color = Color.Transparent,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.horizontalScroll(rememberScrollState()),
        ) {
            // Header row
            Row(
                modifier = Modifier
                    .background(headerBg)
                    .padding(vertical = 6.dp),
            ) {
                table.headers.forEachIndexed { c, cell ->
                    val align = when (table.alignments.getOrElse(c) { TableAlign.LEFT }) {
                        TableAlign.CENTER -> TextAlign.Center
                        TableAlign.RIGHT -> TextAlign.End
                        TableAlign.LEFT -> TextAlign.Start
                    }
                    val formatted = remember(cell, codeBg, primaryColor, workspaceFileHandler) {
                        buildAnnotatedString {
                            withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) {
                                appendFormattedRuns(cell, codeBg, primaryColor, openUrl, workspaceFileHandler)
                            }
                        }
                    }
                    Text(
                        text = formatted,
                        style = MaterialTheme.typography.bodySmall,
                        textAlign = align,
                        modifier = Modifier
                            .widthIn(min = 96.dp, max = 240.dp)
                            .padding(horizontal = 10.dp),
                    )
                }
            }
            HorizontalDivider(color = borderColor)

            // Data rows
            table.rows.forEachIndexed { r, row ->
                val bg = if (r % 2 == 1) stripeBg else Color.Transparent
                Row(
                    modifier = Modifier
                        .background(bg)
                        .padding(vertical = 6.dp),
                ) {
                    for (c in 0 until colCount) {
                        val cell = row.getOrElse(c) { "" }
                        val align = when (table.alignments.getOrElse(c) { TableAlign.LEFT }) {
                            TableAlign.CENTER -> TextAlign.Center
                            TableAlign.RIGHT -> TextAlign.End
                            TableAlign.LEFT -> TextAlign.Start
                        }
                        val formatted = remember(cell, codeBg, primaryColor, workspaceFileHandler) {
                            buildAnnotatedString {
                                appendFormattedRuns(cell, codeBg, primaryColor, openUrl, workspaceFileHandler)
                            }
                        }
                        Text(
                            text = formatted,
                            style = MaterialTheme.typography.bodySmall,
                            textAlign = align,
                            modifier = Modifier
                                .widthIn(min = 96.dp, max = 240.dp)
                                .padding(horizontal = 10.dp),
                        )
                    }
                }
                if (r < table.rows.lastIndex) {
                    HorizontalDivider(color = borderColor.copy(alpha = 0.55f))
                }
            }
        }
    }
}

@Composable
private fun MarkdownImageCard(alt: String, url: String) {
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
    val baseAnnotated = remember(text, codeBg, primaryColor, workspaceFileHandler) {
        renderInlineMarkdown(text, codeBg, primaryColor, onWorkspaceFile = workspaceFileHandler)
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
            style = MaterialTheme.typography.bodyMedium.copy(fontStyle = FontStyle.Italic),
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
            val annotated = remember(item.text, item.checked, codeBg, primaryColor, workspaceFileHandler) {
                buildAnnotatedString {
                    if (item.checked) {
                        withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) {
                            appendFormattedRuns(item.text, codeBg, primaryColor, openUrl, workspaceFileHandler)
                        }
                    } else {
                        appendFormattedRuns(item.text, codeBg, primaryColor, openUrl, workspaceFileHandler)
                    }
                }
            }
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
                Text(
                    text = annotated,
                    style = MaterialTheme.typography.bodyMedium,
                    color = if (item.checked) {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    } else {
                        MaterialTheme.colorScheme.onSurface
                    },
                )
            }
        }
    }
}

internal data class DiffSummary(
    val added: Int,
    val removed: Int,
)

internal fun isUnifiedDiff(language: String, code: String): Boolean {
    if (language.equals("diff", ignoreCase = true) || language.equals("patch", ignoreCase = true)) {
        return true
    }
    val hasHeader = (code.startsWith("--- ") || code.contains("\n--- ")) &&
        (code.startsWith("+++ ") || code.contains("\n+++ "))
    val hasHunk = code.startsWith("@@ ") || code.contains("\n@@ ")
    return hasHeader || hasHunk
}

internal fun summarizeDiff(code: String): DiffSummary {
    var added = 0
    var removed = 0
    for (line in code.lines()) {
        when {
            line.startsWith("+") && !line.startsWith("+++") -> added++
            line.startsWith("-") && !line.startsWith("---") -> removed++
        }
    }
    return DiffSummary(added = added, removed = removed)
}

@Composable
fun CodeBlockCard(
    language: String,
    code: String,
    modifier: Modifier = Modifier,
    syntaxHint: String = language,
    softWrap: Boolean = false,
) {
    val context = LocalContext.current
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val isDiff = remember(language, code) { isUnifiedDiff(language, code) }
    val highlightLang = remember(syntaxHint, language, code) {
        val fromHint = resolveHighlightLanguage(syntaxHint, code)
        if (fromHint != HighlightLanguage.PLAIN) fromHint else resolveHighlightLanguage(language, code)
    }
    val diffStats = remember(code, isDiff) { if (isDiff) summarizeDiff(code) else null }
    val lines = remember(code) { code.lines() }
    var showAllDiffLines by remember(code) { mutableStateOf(false) }
    var copied by remember { mutableStateOf(false) }

    val cardBg = if (isDark) Color(0xFF0B1220) else Color(0xFFF6F8FA)
    val headerBg = if (isDark) Color(0xFF111B2E) else Color(0xFFEFF2F5)
    val borderColor = if (isDark) Color(0xFF1E293B) else Color(0xFFD0D7DE)
    val mutedColor = if (isDark) Color(0xFF94A3B8) else Color(0xFF57606A)
    val subtleColor = if (isDark) Color(0xFF64748B) else Color(0xFF6E7781)
    val addedFg = if (isDark) Color(0xFF4ADE80) else Color(0xFF1A7F37)
    val removedFg = if (isDark) Color(0xFFF87171) else Color(0xFFCF222E)
    val hunkFg = if (isDark) Color(0xFF60A5FA) else Color(0xFF0969DA)
    val addedBg = if (isDark) Color(0x2622C55E) else Color(0xFFE6FFEC)
    val removedBg = if (isDark) Color(0x26EF4444) else Color(0xFFFFEBE9)
    val hunkBg = if (isDark) Color(0x243B82F6) else Color(0xFFDDF4FF)
    val addedCodeDefault = if (isDark) Color(0xFFD1FAE5) else Color(0xFF24292F)
    val removedCodeDefault = if (isDark) Color(0xFFFEE2E2) else Color(0xFF24292F)

    LaunchedEffect(copied) {
        if (copied) {
            delay(1500)
            copied = false
        }
    }

    Surface(
        color = cardBg,
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, borderColor),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(headerBg)
                    .padding(start = 10.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = language.ifBlank { if (isDiff) "diff" else "code" },
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        color = mutedColor,
                    )
                    if (diffStats != null && (diffStats.added > 0 || diffStats.removed > 0)) {
                        Text(
                            text = "+${diffStats.added}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = addedFg,
                        )
                        Text(
                            text = "-${diffStats.removed}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = removedFg,
                        )
                    } else if (lines.size > 1) {
                        Text(
                            text = "${lines.size} lines",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = subtleColor,
                        )
                    }
                }
                IconButton(
                    onClick = {
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                        cm?.setPrimaryClip(ClipData.newPlainText("code", code))
                        copied = true
                    },
                    modifier = Modifier.size(30.dp),
                ) {
                    Icon(
                        imageVector = if (copied) Icons.Default.Check else Icons.Default.ContentCopy,
                        contentDescription = if (copied) "Copied code" else "Copy code",
                        tint = if (copied) addedFg else mutedColor,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
            if (isDiff) {
                val visibleLines = if (showAllDiffLines || lines.size <= 250) lines else lines.take(250)
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(vertical = 6.dp),
                ) {
                    visibleLines.forEach { line ->
                        val isAdded = line.startsWith("+") && !line.startsWith("+++")
                        val isRemoved = line.startsWith("-") && !line.startsWith("---")
                        val isHunk = line.startsWith("@@")
                        val isFileHeader = line.startsWith("---") || line.startsWith("+++")
                        val bg = when {
                            isAdded -> addedBg
                            isRemoved -> removedBg
                            isHunk -> hunkBg
                            else -> Color.Transparent
                        }
                        val annotatedLine = remember(line, highlightLang, isDark) {
                            buildAnnotatedString {
                                when {
                                    isHunk -> withStyle(SpanStyle(color = hunkFg)) { append(line) }
                                    isFileHeader -> withStyle(SpanStyle(color = mutedColor, fontWeight = FontWeight.Medium)) { append(line) }
                                    isAdded -> {
                                        withStyle(SpanStyle(color = addedFg, fontWeight = FontWeight.Bold)) { append("+") }
                                        append(highlightCodeLine(line.drop(1), highlightLang, isDark = isDark, defaultColor = addedCodeDefault))
                                    }
                                    isRemoved -> {
                                        withStyle(SpanStyle(color = removedFg, fontWeight = FontWeight.Bold)) { append("-") }
                                        append(highlightCodeLine(line.drop(1), highlightLang, isDark = isDark, defaultColor = removedCodeDefault))
                                    }
                                    else -> {
                                        append(highlightCodeLine(line.ifEmpty { " " }, highlightLang, isDark = isDark))
                                    }
                                }
                            }
                        }
                        Text(
                            text = annotatedLine,
                            softWrap = false,
                            style = MaterialTheme.typography.bodySmall.copy(
                                fontFamily = FontFamily.Monospace,
                                lineHeight = 18.sp,
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(bg)
                                .padding(horizontal = 10.dp, vertical = 1.dp),
                        )
                    }
                    if (!showAllDiffLines && lines.size > 250) {
                        Text(
                            text = "Show remaining ${lines.size - 250} lines…",
                            style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                            color = hunkFg,
                            modifier = Modifier
                                .clickable { showAllDiffLines = true }
                                .padding(horizontal = 10.dp, vertical = 8.dp),
                        )
                    }
                }
            } else {
                val highlighted = remember(code, highlightLang, isDark) {
                    highlightCodeBlock(code, highlightLang, isDark = isDark)
                }
                val textModifier = if (softWrap) {
                    Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 10.dp, vertical = 8.dp)
                } else {
                    Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 10.dp, vertical = 8.dp)
                }
                Text(
                    text = highlighted,
                    softWrap = softWrap,
                    style = MaterialTheme.typography.bodySmall.copy(
                        fontFamily = FontFamily.Monospace,
                        lineHeight = 18.sp,
                    ),
                    modifier = textModifier,
                )
            }
        }
    }
}

private val HEADING_REGEX = Regex("""^(#{1,6})\s+(.*)$""")
private val ORDERED_LIST_REGEX = Regex("""^(\d+)\.\s+(.*)$""")

internal fun renderInlineMarkdown(
    text: String,
    codeBg: Color,
    primaryColor: Color,
    onWorkspaceFile: ((String) -> Unit)? = null,
    onOpenUrl: ((String) -> Unit)? = null,
): AnnotatedString = buildAnnotatedString {
    val lines = text.lines()
    lines.forEachIndexed { lineIdx, rawLine ->
        val trimmed = rawLine.trimStart()
        val indent = rawLine.length - trimmed.length
        val headingMatch = HEADING_REGEX.matchEntire(trimmed)
        val orderedMatch = if (headingMatch == null) ORDERED_LIST_REGEX.matchEntire(trimmed) else null
        if (headingMatch != null) {
            val level = headingMatch.groupValues[1].length
            val content = headingMatch.groupValues[2]
            val size = when (level) {
                1 -> 20.sp
                2 -> 18.sp
                3 -> 16.sp
                4 -> 15.sp
                else -> 14.sp
            }
            withStyle(SpanStyle(fontWeight = FontWeight.Bold, fontSize = size)) {
                appendFormattedRuns(content, codeBg, primaryColor, onOpenUrl, onWorkspaceFile)
            }
        } else if (trimmed.startsWith("- ") || trimmed.startsWith("* ") || trimmed.startsWith("+ ")) {
            val prefixSpaces = " ".repeat((indent / 2).coerceAtMost(4) * 2)
            append("$prefixSpaces• ")
            appendFormattedRuns(trimmed.drop(2), codeBg, primaryColor, onOpenUrl, onWorkspaceFile)
        } else if (orderedMatch != null) {
            val prefixSpaces = " ".repeat((indent / 2).coerceAtMost(4) * 2)
            withStyle(SpanStyle(fontWeight = FontWeight.Medium)) {
                append("$prefixSpaces${orderedMatch.groupValues[1]}. ")
            }
            appendFormattedRuns(orderedMatch.groupValues[2], codeBg, primaryColor, onOpenUrl, onWorkspaceFile)
        } else {
            appendFormattedRuns(rawLine, codeBg, primaryColor, onOpenUrl, onWorkspaceFile)
        }

        if (lineIdx < lines.lastIndex) append('\n')
    }
}

private data class InlineFormatContext(
    val codeBg: Color,
    val primaryColor: Color,
    val onOpenUrl: ((String) -> Unit)?,
    val onWorkspaceFile: ((String) -> Unit)?,
)

private fun AnnotatedString.Builder.tryAppendDelimitedSpan(
    line: String,
    start: Int,
    delimiter: String,
    style: SpanStyle,
    recursive: Boolean,
    ctx: InlineFormatContext,
): Int {
    val contentStart = start + delimiter.length
    val end = line.indexOf(delimiter, contentStart)
    if (end <= contentStart) {
        append(delimiter)
        return contentStart
    }
    val inner = line.substring(contentStart, end)
    withStyle(style) {
        if (recursive) {
            appendFormattedRuns(inner, ctx.codeBg, ctx.primaryColor, ctx.onOpenUrl, ctx.onWorkspaceFile)
        } else {
            append(inner)
        }
    }
    return end + delimiter.length
}

private fun AnnotatedString.Builder.tryAppendInlineCode(
    line: String,
    start: Int,
    codeBg: Color,
): Int {
    if (line.startsWith("``", start)) {
        val end = line.indexOf("``", start + 2)
        if (end > start + 2) {
            val raw = line.substring(start + 2, end)
            val inner = if (raw.length >= 2 && raw.startsWith(' ') && raw.endsWith(' ') && raw.isNotBlank()) {
                raw.substring(1, raw.length - 1)
            } else {
                raw
            }
            withStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = codeBg, fontSize = 13.5.sp)) {
                append(" $inner ")
            }
            return end + 2
        }
    }
    val end = line.indexOf('`', start + 1)
    if (end <= start + 1) {
        append('`')
        return start + 1
    }
    withStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = codeBg, fontSize = 13.5.sp)) {
        append(" ${line.substring(start + 1, end)} ")
    }
    return end + 1
}

private fun findClosingLinkBracket(line: String, start: Int): Int {
    var scan = start + 1
    while (scan < line.length) {
        val ch = line[scan]
        if (ch == '[') return -1
        if (ch == ']') return scan
        scan++
    }
    return -1
}

private fun AnnotatedString.Builder.tryAppendMarkdownLink(
    line: String,
    start: Int,
    ctx: InlineFormatContext,
): Int {
    val closeBracket = findClosingLinkBracket(line, start)
    val validBrackets = closeBracket > start + 1 && closeBracket + 1 < line.length && line[closeBracket + 1] == '('
    val closeParen = if (validBrackets) line.indexOf(')', closeBracket + 2) else -1
    if (closeParen <= closeBracket + 2) {
        append('[')
        return start + 1
    }
    val label = line.substring(start + 1, closeBracket)
    val url = line.substring(closeBracket + 2, closeParen).trim()
    val linkStyle = TextLinkStyles(
        style = SpanStyle(
            color = ctx.primaryColor,
            fontWeight = FontWeight.Medium,
            textDecoration = TextDecoration.Underline,
        ),
    )
    val isWebUrl = url.startsWith("https://", ignoreCase = true) ||
        url.startsWith("http://", ignoreCase = true) ||
        url.startsWith("mailto:", ignoreCase = true)
    val fileHandler = ctx.onWorkspaceFile
    when {
        url.startsWith("file:///", ignoreCase = true) && fileHandler != null -> {
            withLink(
                LinkAnnotation.Clickable(
                    tag = "workspace_file",
                    styles = linkStyle,
                    linkInteractionListener = androidx.compose.ui.text.LinkInteractionListener {
                        fileHandler(url)
                    },
                ),
            ) { append(label) }
        }
        isWebUrl -> {
            withLink(
                LinkAnnotation.Url(
                    url = url,
                    styles = linkStyle,
                    linkInteractionListener = ctx.onOpenUrl?.let { handler ->
                        androidx.compose.ui.text.LinkInteractionListener { handler(url) }
                    },
                ),
            ) { append(label) }
        }
        else -> {
            withStyle(SpanStyle(color = ctx.primaryColor, fontWeight = FontWeight.Medium)) { append(label) }
        }
    }
    return closeParen + 1
}

private fun AnnotatedString.Builder.appendFormattedRuns(
    line: String,
    codeBg: Color,
    primaryColor: Color,
    onOpenUrl: ((String) -> Unit)? = null,
    onWorkspaceFile: ((String) -> Unit)? = null,
) {
    val ctx = InlineFormatContext(codeBg, primaryColor, onOpenUrl, onWorkspaceFile)
    var i = 0
    while (i < line.length) {
        i = when {
            line.startsWith("***", i) -> tryAppendDelimitedSpan(
                line, i, "***", SpanStyle(fontWeight = FontWeight.Bold, fontStyle = FontStyle.Italic),
                recursive = false, ctx,
            )
            line.startsWith("**", i) -> tryAppendDelimitedSpan(
                line, i, "**", SpanStyle(fontWeight = FontWeight.Bold),
                recursive = true, ctx,
            )
            line.startsWith("__", i) -> tryAppendDelimitedSpan(
                line, i, "__", SpanStyle(fontWeight = FontWeight.Bold),
                recursive = true, ctx,
            )
            line.startsWith("~~", i) -> tryAppendDelimitedSpan(
                line, i, "~~", SpanStyle(textDecoration = TextDecoration.LineThrough),
                recursive = true, ctx,
            )
            line[i] == '`' -> tryAppendInlineCode(line, i, codeBg)
            line[i] == '$' && (i == 0 || line[i - 1] != '\\') -> tryAppendInlineMath(line, i)
            line[i] == '*' -> tryAppendDelimitedSpan(
                line, i, "*", SpanStyle(fontStyle = FontStyle.Italic),
                recursive = false, ctx,
            )
            line[i] == '[' -> tryAppendMarkdownLink(line, i, ctx)
            else -> {
                append(line[i])
                i + 1
            }
        }
    }
}
