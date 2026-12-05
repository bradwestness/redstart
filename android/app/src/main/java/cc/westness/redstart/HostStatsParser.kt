package cc.westness.redstart

import org.json.JSONObject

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
    val rawWindow = if (json.isNull("window")) null else json.optString("window").trim()
    val window = rawWindow?.takeIf { it in HOST_METRIC_WINDOWS } ?: "3m"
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
        window = window,
        charts = parseHostCharts(json),
    )
}

internal fun parseHostCharts(json: JSONObject): List<HostChartSvgUi> {
    val arr = json.optJSONArray("charts") ?: return emptyList()
    val seenIds = HashSet<String>()
    val scanLimit = minOf(arr.length(), MAX_HOST_CHARTS * 4)
    return buildList {
        for (i in 0 until scanLimit) {
            if (size >= MAX_HOST_CHARTS) break
            val obj = arr.optJSONObject(i) ?: continue
            val id = obj.optString("id").trim()
            val svg = obj.optString("svg")
            if (id.isEmpty() || id in seenIds) continue
            if (!isSafeHostSvg(svg, maxChars = MAX_HOST_CHART_SVG_CHARS)) continue
            seenIds.add(id)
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
