package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp

@Composable
internal fun HostStatsTab(hostStats: HostStatsUi?) {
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
        HostSummaryCard(hostStats)
        HostMemoryCard(hostStats)
        HostDiskCard(hostStats)
        hostStats.gpus.forEach { gpu -> GpuStatsCard(gpu) }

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
private fun HostSummaryCard(hostStats: HostStatsUi) {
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
}

@Composable
private fun HostMemoryCard(hostStats: HostStatsUi) {
    val used = hostStats.memUsedMb ?: return
    val total = hostStats.memTotalMb ?: return
    if (total <= 0) return
    val ratio = (used.toFloat() / total.toFloat()).coerceIn(0f, 1f)
    StatBarCard(
        label = "Memory",
        valueText = String.format("%.1f / %.1f GB", used / 1024.0, total / 1024.0),
        progress = ratio,
    )
}

@Composable
private fun HostDiskCard(hostStats: HostStatsUi) {
    val used = hostStats.diskUsedGb ?: return
    val total = hostStats.diskTotalGb ?: return
    if (total <= 0.0) return
    val ratio = (used / total).toFloat().coerceIn(0f, 1f)
    StatBarCard(
        label = "Disk",
        valueText = String.format("%.0f / %.0f GB", used, total),
        progress = ratio,
    )
}

@Composable
private fun GpuStatsCard(gpu: GpuStatsUi) {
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
