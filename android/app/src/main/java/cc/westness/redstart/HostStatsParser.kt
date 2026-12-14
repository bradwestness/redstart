package cc.westness.redstart

import org.json.JSONObject
import uniffi.redstart_core.CoreGpuStats
import uniffi.redstart_core.CoreHostChartSvg
import uniffi.redstart_core.CoreHostStats
import uniffi.redstart_core.coreParseHostStats

internal val HOST_METRIC_WINDOWS = listOf("3m", "15m", "1h", "24h")
internal const val MAX_HOST_CHARTS = 16

data class HostChartSvgUi(
    val id: String,
    val title: String,
    val subtitle: String,
    val svg: String,
)

internal fun defaultHostPollIntervalMs(window: String): Long = when (window) {
    "15m" -> 10_000L
    "1h" -> 15_000L
    "24h" -> 30_000L
    else -> 3_000L
}

private fun CoreGpuStats.toUi(): GpuStatsUi = GpuStatsUi(
    name = name,
    tempC = tempC,
    utilPct = utilPct,
    memUsedMb = memUsedMb,
    memTotalMb = memTotalMb,
)

private fun filterSafeHostCharts(candidates: List<CoreHostChartSvg>): List<HostChartSvgUi> {
    val seenIds = HashSet<String>()
    return buildList {
        for (c in candidates) {
            if (size >= MAX_HOST_CHARTS) break
            val id = c.id.trim()
            if (id.isEmpty() || id in seenIds) continue
            if (!isSafeHostSvg(c.svg, maxChars = MAX_HOST_CHART_SVG_CHARS)) continue
            seenIds.add(id)
            add(HostChartSvgUi(id = id, title = c.title, subtitle = c.subtitle, svg = c.svg))
        }
    }
}

internal fun CoreHostStats.toUi(): HostStatsUi = HostStatsUi(
    hostname = hostname,
    os = os,
    arch = arch,
    uptimeSecs = uptimeSecs,
    loadAvg = loadAvg,
    cpuCores = cpuCores,
    cpuUsagePct = cpuUsagePct,
    memUsedMb = memUsedMb,
    memTotalMb = memTotalMb,
    diskUsedGb = diskUsedGb,
    diskTotalGb = diskTotalGb,
    gpu = gpu?.toUi(),
    gpus = gpus.map(CoreGpuStats::toUi),
    runningAgents = runningAgents,
    sampleIntervalSecs = sampleIntervalSecs,
    window = window,
    charts = filterSafeHostCharts(charts),
)

internal fun parseHostCharts(json: JSONObject): List<HostChartSvgUi> =
    parseHostStatsResponse(json).charts

internal fun parseHostStatsResponse(json: JSONObject): HostStatsUi =
    coreParseHostStats(json.toString())?.toUi()
        ?: HostStatsUi(
            hostname = "workstation",
            os = "",
            arch = "",
            uptimeSecs = null,
            loadAvg = emptyList(),
            cpuCores = 1,
            memUsedMb = null,
            memTotalMb = null,
            diskUsedGb = null,
            diskTotalGb = null,
            gpu = null,
            runningAgents = emptyList(),
        )
