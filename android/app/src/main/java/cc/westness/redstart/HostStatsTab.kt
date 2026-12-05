package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import org.json.JSONObject

private const val HOST_CHART_ASPECT_RATIO = 320f / 114f
private const val DEFAULT_POLL_INTERVAL_MS = 3_000L

data class HostChartSvgUi(
    val id: String,
    val title: String,
    val subtitle: String,
    val svg: String,
)

private fun JSONObject.optIntOrNull(key: String): Int? =
    if (isNull(key)) null else optInt(key)

private fun JSONObject.optLongOrNull(key: String): Long? =
    if (isNull(key)) null else optLong(key)

private fun JSONObject.optDoubleOrNull(key: String): Double? =
    if (isNull(key)) null else optDouble(key).takeIf { it.isFinite() }

private fun parseGpuStats(g: JSONObject): GpuStatsUi = GpuStatsUi(
    name = g.optString("name", "GPU"),
    tempC = g.optIntOrNull("temp_c"),
    utilPct = g.optIntOrNull("util_pct"),
    memUsedMb = g.optLongOrNull("mem_used_mb"),
    memTotalMb = g.optLongOrNull("mem_total_mb"),
)

internal fun parseHostStatsResponse(json: JSONObject): HostStatsUi {
    val loadArr = json.optJSONArray("load_avg")
    val loads = buildList {
        if (loadArr != null) {
            for (i in 0 until loadArr.length()) add(loadArr.optDouble(i, 0.0))
        }
    }
    val gpusArr = json.optJSONArray("gpus")
    val gpus = buildList {
        if (gpusArr != null) {
            for (i in 0 until gpusArr.length()) {
                gpusArr.optJSONObject(i)?.let { add(parseGpuStats(it)) }
            }
        }
    }
    val gpu = gpus.firstOrNull() ?: json.optJSONObject("gpu")?.let(::parseGpuStats)
    val resolvedGpus = if (gpus.isNotEmpty()) gpus else listOfNotNull(gpu)
    val agentsArr = json.optJSONArray("running_agents")
    val runningAgents = buildList {
        if (agentsArr != null) {
            for (i in 0 until agentsArr.length()) {
                agentsArr.optString(i).takeIf { it.isNotBlank() }?.let(::add)
            }
        }
    }
    return HostStatsUi(
        hostname = json.optString("hostname", "workstation"),
        os = json.optString("os", ""),
        arch = json.optString("arch", ""),
        uptimeSecs = json.optLongOrNull("uptime_secs"),
        loadAvg = loads,
        cpuCores = json.optInt("cpu_cores", 1),
        cpuUsagePct = json.optDoubleOrNull("cpu_usage_pct"),
        memUsedMb = json.optLongOrNull("mem_used_mb"),
        memTotalMb = json.optLongOrNull("mem_total_mb"),
        diskUsedGb = json.optDoubleOrNull("disk_used_gb"),
        diskTotalGb = json.optDoubleOrNull("disk_total_gb"),
        gpu = gpu,
        gpus = resolvedGpus,
        runningAgents = runningAgents,
        sampleIntervalSecs = json.optIntOrNull("sample_interval_secs"),
        charts = parseHostCharts(json),
    )
}

internal fun parseHostCharts(json: JSONObject): List<HostChartSvgUi> {
    val arr = json.optJSONArray("charts") ?: return emptyList()
    return buildList {
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            val id = obj.optString("id").trim()
            val svg = obj.optString("svg")
            if (id.isEmpty() || !isSafeHostSvg(svg)) continue
            add(
                HostChartSvgUi(
                    id = id,
                    title = obj.optString("title", id),
                    subtitle = obj.optString("subtitle", ""),
                    svg = svg,
                ),
            )
        }
    }
}

@Composable
internal fun HostStatsTab(
    hostStats: HostStatsUi?,
    cwd: String = "",
    onPollHostStats: ((isDark: Boolean) -> HostStatsUi?)? = null,
) {
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    var liveStats by remember { mutableStateOf(hostStats) }
    val latestPoll by rememberUpdatedState(onPollHostStats)

    LaunchedEffect(hostStats) {
        if (hostStats != null && (liveStats == null || hostStats.charts.isNotEmpty())) {
            liveStats = hostStats
        }
    }

    LaunchedEffect(cwd, isDark, onPollHostStats != null) {
        val poll = latestPoll ?: return@LaunchedEffect
        while (isActive) {
            val fresh = withContext(Dispatchers.IO) { poll(isDark) }
            if (fresh != null) {
                liveStats = fresh
            }
            val intervalMs = ((fresh?.sampleIntervalSecs ?: 3).coerceIn(2, 30)) * 1_000L
            delay(intervalMs.coerceAtLeast(DEFAULT_POLL_INTERVAL_MS))
        }
    }

    val stats = liveStats ?: hostStats
    if (stats == null) {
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
        HostSummaryCard(stats, isDark = isDark)
        if (stats.charts.isNotEmpty()) {
            stats.charts.forEach { chart ->
                HostMetricChartCard(chart = chart)
            }
        } else {
            HostMemoryCard(stats)
            stats.gpus.forEach { gpu -> GpuStatsCard(gpu) }
        }
        HostDiskCard(stats)

        if (stats.runningAgents.isNotEmpty()) {
            Text(
                text = "Running agents: ${stats.runningAgents.joinToString(", ")}",
                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 4.dp),
            )
        }
    }
}

@Composable
private fun HostSummaryCard(hostStats: HostStatsUi, isDark: Boolean) {
    val intervalSecs = hostStats.sampleIntervalSecs ?: 3
    val liveDotColor = if (isDark) Color(0xFF34D399) else Color(0xFF059669)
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
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.weight(1f),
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
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = "${hostStats.os}/${hostStats.arch}",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                    )
                }
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = liveDotColor.copy(alpha = 0.12f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Surface(
                            shape = CircleShape,
                            color = liveDotColor,
                            modifier = Modifier.size(6.dp),
                        ) {}
                        Text(
                            text = "Live · ${intervalSecs}s",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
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
private fun HostMetricChartCard(chart: HostChartSvgUi) {
    val density = LocalDensity.current.density
    var bitmap by remember(chart.id) { mutableStateOf<ImageBitmap?>(null) }

    LaunchedEffect(chart.svg, density) {
        val rendered = withContext(Dispatchers.Default) {
            rasterizeHostSvg(chart.svg, scale = density.coerceIn(1.5f, 3f))?.asImageBitmap()
        }
        if (rendered != null) {
            bitmap = rendered
        }
    }

    Surface(
        shape = MaterialTheme.shapes.medium,
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = chart.title,
                    style = MaterialTheme.typography.labelLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (chart.subtitle.isNotBlank()) {
                    Text(
                        text = chart.subtitle,
                        style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                    )
                }
            }
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .aspectRatio(HOST_CHART_ASPECT_RATIO)
                    .clip(RoundedCornerShape(8.dp)),
                contentAlignment = Alignment.Center,
            ) {
                val bmp = bitmap
                if (bmp != null) {
                    Image(
                        bitmap = bmp,
                        contentDescription = "${chart.title} live telemetry chart: ${chart.subtitle}",
                        contentScale = ContentScale.FillWidth,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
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
