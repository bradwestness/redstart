package cc.westness.redstart

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

internal data class ActiveDownloadUi(
    val id: Int,
    val fileName: String,
    val bytesRead: Long = 0L,
    val totalBytes: Long = -1L,
    val percent: Int? = null,
)

internal data class ActiveDownloadSummary(
    val count: Int,
    val label: String,
    val percent: Int?,
    val singleDownloadId: Int?,
)

internal fun abbreviateDownloadFileName(name: String, maxChars: Int = 18): String {
    val clean = IntentSecurityHelper.sanitizeSingleLineDisplay(name).ifBlank { "file" }
    if (clean.length <= maxChars) return clean
    val dot = clean.lastIndexOf('.')
    val ext = if (dot in 1 until clean.lastIndex && clean.length - dot <= 6) clean.substring(dot) else ""
    val stemMax = (maxChars - ext.length - 1).coerceAtLeast(3)
    return "${clean.take(stemMax)}…$ext"
}

internal fun summarizeActiveDownloads(downloads: List<ActiveDownloadUi>): ActiveDownloadSummary? {
    if (downloads.isEmpty()) return null
    if (downloads.size == 1) {
        val dl = downloads.first()
        val shortName = abbreviateDownloadFileName(dl.fileName)
        val suffix = when {
            dl.percent != null -> "${dl.percent}%"
            dl.bytesRead > 0L -> formatDownloadSize(dl.bytesRead)
            else -> "…"
        }
        return ActiveDownloadSummary(
            count = 1,
            label = "$shortName · $suffix",
            percent = dl.percent,
            singleDownloadId = dl.id,
        )
    }
    val withTotal = downloads.filter { it.totalBytes > 0L }
    val aggPercent = if (withTotal.size == downloads.size) {
        val readSum = withTotal.sumOf { it.bytesRead.coerceAtLeast(0L) }
        val totalSum = withTotal.sumOf { it.totalBytes }
        computeDownloadPercent(readSum, totalSum)
    } else {
        null
    }
    val suffix = aggPercent?.let { " · $it%" }.orEmpty()
    return ActiveDownloadSummary(
        count = downloads.size,
        label = "${downloads.size} downloads$suffix",
        percent = aggPercent,
        singleDownloadId = null,
    )
}

internal object ActiveDownloadTracker {
    private val _downloads = MutableStateFlow<List<ActiveDownloadUi>>(emptyList())
    val downloads: StateFlow<List<ActiveDownloadUi>> = _downloads.asStateFlow()

    fun onStarted(id: Int, fileName: String) {
        _downloads.update { cur ->
            val filtered = cur.filterNot { it.id == id }
            filtered + ActiveDownloadUi(id = id, fileName = fileName)
        }
    }

    fun onProgress(id: Int, fileName: String, bytesRead: Long, totalBytes: Long) {
        val pct = computeDownloadPercent(bytesRead, totalBytes)
        _downloads.update { cur ->
            if (cur.none { it.id == id }) return@update cur
            val updated = ActiveDownloadUi(
                id = id,
                fileName = fileName,
                bytesRead = bytesRead,
                totalBytes = totalBytes,
                percent = pct,
            )
            cur.map { if (it.id == id) updated else it }
        }
    }

    fun onFinished(id: Int) {
        _downloads.update { cur -> cur.filterNot { it.id == id } }
    }

    fun clearAll() {
        _downloads.value = emptyList()
    }
}

@Composable
internal fun ActiveDownloadStatusChip(
    downloads: List<ActiveDownloadUi>,
    onCancel: (downloadId: Int?) -> Unit,
    modifier: Modifier = Modifier,
) {
    val summary = summarizeActiveDownloads(downloads)
    AnimatedVisibility(
        visible = summary != null,
        enter = fadeIn(tween(RedstartMotion.DUR_FAST_MS, easing = FastOutSlowInEasing)) +
            expandHorizontally(tween(RedstartMotion.DUR_MED_MS, easing = FastOutSlowInEasing)),
        exit = fadeOut(tween(RedstartMotion.DUR_FAST_MS, easing = FastOutSlowInEasing)) +
            shrinkHorizontally(tween(RedstartMotion.DUR_FAST_MS, easing = FastOutSlowInEasing)),
        modifier = modifier,
    ) {
        if (summary != null) {
            val cancelLabel = if (summary.count > 1) "Cancel all downloads" else "Cancel download"
            Surface(
                color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.72f),
                shape = MaterialTheme.shapes.small,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)),
                modifier = Modifier.widthIn(max = 176.dp),
            ) {
                Row(
                    modifier = Modifier.padding(start = 8.dp, end = 2.dp, top = 1.dp, bottom = 1.dp),
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (summary.percent != null) {
                        CircularProgressIndicator(
                            progress = { (summary.percent / 100f).coerceIn(0f, 1f) },
                            strokeWidth = 1.8.dp,
                            color = MaterialTheme.colorScheme.primary,
                            trackColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f),
                            modifier = Modifier.size(12.dp),
                        )
                    } else {
                        CircularProgressIndicator(
                            strokeWidth = 1.8.dp,
                            color = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(12.dp),
                        )
                    }
                    Text(
                        text = summary.label,
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSecondaryContainer,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    Box(
                        modifier = Modifier
                            .sizeIn(minWidth = 28.dp, minHeight = 28.dp)
                            .semantics { contentDescription = cancelLabel }
                            .clickable(
                                role = Role.Button,
                                onClick = { onCancel(summary.singleDownloadId) },
                            ),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Default.Close,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSecondaryContainer.copy(alpha = 0.85f),
                            modifier = Modifier.size(13.dp),
                        )
                    }
                }
            }
        }
    }
}
