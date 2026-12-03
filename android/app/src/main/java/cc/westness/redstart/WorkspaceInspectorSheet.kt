package cc.westness.redstart

import android.graphics.BitmapFactory
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.CallSplit
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.AudioFile
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WorkspaceInspectorBottomSheet(
    cwd: String,
    gitStatus: GitStatusUi?,
    files: List<String>,
    fileQuery: String,
    hostStats: HostStatsUi?,
    activePreview: FilePreviewUi?,
    isLoading: Boolean,
    initialTab: Int = 0,
    onRefresh: () -> Unit,
    onSearchFiles: (String) -> Unit,
    onOpenDiff: (String) -> Unit,
    onOpenFile: (String) -> Unit,
    onClosePreview: () -> Unit,
    onAttachFile: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var selectedTab by remember(initialTab) { mutableIntStateOf(initialTab) }

    ModalBottomSheet(
        onDismissRequest = {
            onClosePreview()
            onDismiss()
        },
        sheetState = sheetState,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 420.dp, max = 660.dp)
                .padding(bottom = 24.dp),
        ) {
            if (activePreview != null) {
                FilePreviewPane(
                    preview = activePreview,
                    onBack = onClosePreview,
                    onAttach = {
                        onAttachFile(activePreview.path)
                        onDismiss()
                    },
                )
            } else {
                // Header
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 20.dp, end = 12.dp, top = 2.dp, bottom = 6.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Workspace",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = cwd,
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    IconButton(onClick = onRefresh) {
                        Icon(Icons.Default.Refresh, contentDescription = "Refresh workspace")
                    }
                }

                if (isLoading) {
                    LinearProgressIndicator(
                        modifier = Modifier.fillMaxWidth(),
                        color = MaterialTheme.colorScheme.primary,
                    )
                }

                // Tab bar: Changes / Files / Host
                val changeCount = gitStatus?.files?.size ?: 0
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    FilterChip(
                        selected = selectedTab == 0,
                        onClick = { selectedTab = 0 },
                        label = {
                            Text(if (changeCount > 0) "Changes ($changeCount)" else "Changes")
                        },
                    )
                    FilterChip(
                        selected = selectedTab == 1,
                        onClick = { selectedTab = 1 },
                        label = { Text("Files") },
                    )
                    FilterChip(
                        selected = selectedTab == 2,
                        onClick = { selectedTab = 2 },
                        label = { Text("Host") },
                    )
                }
                HorizontalDivider()

                when (selectedTab) {
                    0 -> GitChangesTab(
                        gitStatus = gitStatus,
                        onOpenDiff = onOpenDiff,
                    )
                    1 -> WorkspaceFilesTab(
                        files = files,
                        query = fileQuery,
                        onSearchChange = onSearchFiles,
                        onOpenFile = onOpenFile,
                        onAttachFile = { path ->
                            onAttachFile(path)
                            onDismiss()
                        },
                    )
                    else -> HostStatsTab(hostStats = hostStats)
                }
            }
        }
    }
}

@Composable
private fun FilePreviewPane(
    preview: FilePreviewUi,
    onBack: () -> Unit,
    onAttach: () -> Unit,
) {
    val ext = preview.path.substringAfterLast('.', "").lowercase()
    val isMarkdown = !preview.isDiff && !preview.isBinary && (ext == "md" || ext == "markdown" || ext == "mdx")
    var renderMarkdown by remember(preview.path) { mutableStateOf(true) }

    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            IconButton(onClick = onBack) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
            }
            Text(
                text = preview.path,
                style = MaterialTheme.typography.titleSmall.copy(fontFamily = FontFamily.Monospace),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Button(
                onClick = onAttach,
                modifier = Modifier.padding(end = 8.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.AttachFile,
                    contentDescription = null,
                    modifier = Modifier.size(16.dp),
                )
                Text("Ask", modifier = Modifier.padding(start = 4.dp))
            }
        }
        if (isMarkdown) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                FilterChip(
                    selected = renderMarkdown,
                    onClick = { renderMarkdown = true },
                    label = { Text("Rendered") },
                )
                FilterChip(
                    selected = !renderMarkdown,
                    onClick = { renderMarkdown = false },
                    label = { Text("Source") },
                )
            }
        }
        HorizontalDivider()
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            when {
                preview.isBinary && preview.rawBytes != null && preview.mimeType.startsWith("image/") -> {
                    val bmp = remember(preview.path, preview.rawBytes) {
                        BitmapFactory.decodeByteArray(preview.rawBytes, 0, preview.rawBytes.size)
                    }
                    if (bmp != null) {
                        Surface(
                            shape = MaterialTheme.shapes.medium,
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Image(
                                bitmap = bmp.asImageBitmap(),
                                contentDescription = preview.path,
                                contentScale = ContentScale.Fit,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(max = 420.dp)
                                    .clip(MaterialTheme.shapes.medium)
                                    .padding(8.dp),
                            )
                        }
                        Text(
                            text = "${bmp.width}×${bmp.height} · ${preview.mimeType} · ${formatFileSize(preview.sizeBytes)}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        BinaryFileCard(preview)
                    }
                }
                preview.isBinary -> {
                    BinaryFileCard(preview)
                }
                isMarkdown && renderMarkdown -> {
                    Surface(
                        shape = MaterialTheme.shapes.medium,
                        color = MaterialTheme.colorScheme.surface,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        MarkdownText(
                            markdown = preview.content.ifBlank { "(empty)" },
                            modifier = Modifier.padding(14.dp),
                        )
                    }
                }
                else -> {
                    val langHint = if (preview.isDiff) "diff" else ext
                    CodeBlockCard(
                        language = langHint,
                        code = preview.content.ifBlank { "(empty)" },
                    )
                }
            }
            if (preview.truncated) {
                Text(
                    text = "Preview truncated at 128 KB.",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun BinaryFileCard(preview: FilePreviewUi) {
    val icon = when {
        preview.mimeType.startsWith("image/") -> Icons.Default.Image
        preview.mimeType.startsWith("audio/") -> Icons.Default.AudioFile
        else -> Icons.AutoMirrored.Filled.InsertDriveFile
    }
    Surface(
        shape = MaterialTheme.shapes.medium,
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(16.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(32.dp),
            )
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    text = preview.path.substringAfterLast('/'),
                    style = MaterialTheme.typography.titleSmall,
                )
                Text(
                    text = "${preview.mimeType} · ${formatFileSize(preview.sizeBytes)}",
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = "Binary file preview is not shown as text. Tap Ask to reference it in your prompt.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

private fun formatFileSize(bytes: Long): String = when {
    bytes >= 1024 * 1024 -> String.format("%.1f MB", bytes / (1024.0 * 1024.0))
    bytes >= 1024 -> String.format("%.1f KB", bytes / 1024.0)
    else -> "$bytes B"
}

@Composable
private fun GitChangesTab(
    gitStatus: GitStatusUi?,
    onOpenDiff: (String) -> Unit,
) {
    if (gitStatus == null) {
        Text(
            text = "Loading git status…",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(20.dp),
        )
        return
    }
    if (!gitStatus.isRepo) {
        Text(
            text = "This directory is not a git repository.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(20.dp),
        )
        return
    }

    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.AutoMirrored.Filled.CallSplit,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(16.dp),
            )
            Text(
                text = gitStatus.branch ?: "HEAD",
                style = MaterialTheme.typography.labelLarge.copy(fontFamily = FontFamily.Monospace),
            )
            if (gitStatus.ahead > 0) {
                Text(
                    text = "↑${gitStatus.ahead}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = Color(0xFF4ADE80),
                )
            }
            if (gitStatus.behind > 0) {
                Text(
                    text = "↓${gitStatus.behind}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = Color(0xFFF59E0B),
                )
            }
        }
        if (gitStatus.files.isEmpty()) {
            Text(
                text = "Working tree clean.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            return
        }
        LazyColumn(modifier = Modifier.fillMaxWidth()) {
            items(gitStatus.files, key = { it.path }) { file ->
                val statusColor = when (file.status) {
                    "A", "??" -> Color(0xFF4ADE80)
                    "D" -> Color(0xFFF87171)
                    else -> Color(0xFFF59E0B)
                }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onOpenDiff(file.path) }
                        .padding(horizontal = 20.dp, vertical = 10.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = file.status,
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.Bold,
                        ),
                        color = statusColor,
                    )
                    Text(
                        text = file.path,
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    if (file.added > 0) {
                        Text(
                            text = "+${file.added}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = Color(0xFF4ADE80),
                        )
                    }
                    if (file.removed > 0) {
                        Text(
                            text = "-${file.removed}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = Color(0xFFF87171),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun WorkspaceFilesTab(
    files: List<String>,
    query: String,
    onSearchChange: (String) -> Unit,
    onOpenFile: (String) -> Unit,
    onAttachFile: (String) -> Unit,
) {
    Column(modifier = Modifier.fillMaxWidth()) {
        Surface(
            shape = RoundedCornerShape(14.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 10.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.Search,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(18.dp),
                )
                TextField(
                    value = query,
                    onValueChange = onSearchChange,
                    singleLine = true,
                    placeholder = {
                        Text(
                            "Filter repo files…",
                            style = MaterialTheme.typography.bodySmall,
                        )
                    },
                    textStyle = MaterialTheme.typography.bodySmall,
                    colors = TextFieldDefaults.colors(
                        focusedContainerColor = Color.Transparent,
                        unfocusedContainerColor = Color.Transparent,
                        disabledContainerColor = Color.Transparent,
                        focusedIndicatorColor = Color.Transparent,
                        unfocusedIndicatorColor = Color.Transparent,
                        disabledIndicatorColor = Color.Transparent,
                    ),
                    modifier = Modifier.weight(1f),
                )
                if (query.isNotEmpty()) {
                    IconButton(
                        onClick = { onSearchChange("") },
                        modifier = Modifier.size(28.dp),
                    ) {
                        Icon(Icons.Default.Close, contentDescription = "Clear", modifier = Modifier.size(16.dp))
                    }
                }
            }
        }

        if (files.isEmpty()) {
            Text(
                text = "No matching files.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            return
        }

        LazyColumn(modifier = Modifier.fillMaxWidth()) {
            items(files, key = { it }) { path ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onOpenFile(path) }
                        .padding(start = 20.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = Icons.Default.Description,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = path,
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(
                        onClick = { onAttachFile(path) },
                        modifier = Modifier.size(30.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Default.AttachFile,
                            contentDescription = "Attach to prompt",
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun HostStatsTab(hostStats: HostStatsUi?) {
    if (hostStats == null) {
        Text(
            text = "Loading workstation telemetry…",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(20.dp),
        )
        return
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Surface(
            shape = MaterialTheme.shapes.medium,
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = Icons.Default.Memory,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        text = hostStats.hostname,
                        style = MaterialTheme.typography.titleSmall,
                    )
                    Text(
                        text = "${hostStats.os}/${hostStats.arch}",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                hostStats.uptimeSecs?.let { secs ->
                    val hours = secs / 3600
                    val mins = (secs % 3600) / 60
                    Text(
                        text = "Uptime: ${hours}h ${mins}m · ${hostStats.cpuCores} cores",
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (hostStats.loadAvg.size >= 3) {
                    Text(
                        text = String.format(
                            "Load avg: %.2f  %.2f  %.2f",
                            hostStats.loadAvg[0],
                            hostStats.loadAvg[1],
                            hostStats.loadAvg[2],
                        ),
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    )
                }
            }
        }

        if (hostStats.memUsedMb != null && hostStats.memTotalMb != null && hostStats.memTotalMb > 0) {
            val ratio = (hostStats.memUsedMb.toFloat() / hostStats.memTotalMb.toFloat()).coerceIn(0f, 1f)
            StatBarCard(
                label = "Memory",
                valueText = String.format(
                    "%.1f / %.1f GB",
                    hostStats.memUsedMb / 1024.0,
                    hostStats.memTotalMb / 1024.0,
                ),
                progress = ratio,
            )
        }

        if (hostStats.diskUsedGb != null && hostStats.diskTotalGb != null && hostStats.diskTotalGb > 0.0) {
            val ratio = (hostStats.diskUsedGb / hostStats.diskTotalGb).toFloat().coerceIn(0f, 1f)
            StatBarCard(
                label = "Disk",
                valueText = String.format("%.0f / %.0f GB", hostStats.diskUsedGb, hostStats.diskTotalGb),
                progress = ratio,
            )
        }

        hostStats.gpus.forEach { gpu ->
            val vramRatio = if (gpu.memUsedMb != null && gpu.memTotalMb != null && gpu.memTotalMb > 0) {
                (gpu.memUsedMb.toFloat() / gpu.memTotalMb.toFloat()).coerceIn(0f, 1f)
            } else {
                (gpu.utilPct ?: 0) / 100f
            }
            val details = buildList {
                gpu.tempC?.let { add("${it}°C") }
                gpu.utilPct?.let { add("$it%") }
                if (gpu.memUsedMb != null && gpu.memTotalMb != null) {
                    add(String.format("%.1f/%.1f GB", gpu.memUsedMb / 1024.0, gpu.memTotalMb / 1024.0))
                }
            }.joinToString(" · ")
            StatBarCard(
                label = gpu.name,
                valueText = details.ifBlank { "Active" },
                progress = vramRatio.coerceIn(0f, 1f),
            )
        }

        if (hostStats.runningAgents.isNotEmpty()) {
            Text(
                text = "Running agents: ${hostStats.runningAgents.joinToString(", ")}",
                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 4.dp),
            )
        }
    }
}

@Composable
private fun StatBarCard(
    label: String,
    valueText: String,
    progress: Float,
) {
    Surface(
        shape = MaterialTheme.shapes.medium,
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(label, style = MaterialTheme.typography.labelLarge)
                Text(
                    text = valueText,
                    style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            LinearProgressIndicator(
                progress = { progress },
                modifier = Modifier
                    .fillMaxWidth()
                    .height(6.dp),
                color = if (progress > 0.85f) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
            )
        }
    }
}
