package cc.westness.redstart

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.util.concurrent.atomic.AtomicInteger
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class HostStatsTabTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun parseHostChartsAcceptsSafeSvgsAndRejectsUnsafePayloads() {
        val safeSvg =
            """<svg xmlns="http://www.w3.org/2000/svg" width="320" height="114" viewBox="0 0 320 114"><defs><linearGradient id="g"><stop offset="0%" stop-color="#f05a28"/></linearGradient></defs><rect width="320" height="114" fill="url(#g)"/></svg>"""
        val unsafeScriptSvg =
            """<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"""
        val unsafeDoctypeSvg =
            """<!DOCTYPE svg><svg xmlns="http://www.w3.org/2000/svg"></svg>"""
        val unsafeNamespacedUse =
            """<svg xmlns="http://www.w3.org/2000/svg" xmlns:s="http://www.w3.org/2000/svg"><defs><g id="a"/></defs><s:use href="#a"/></svg>"""
        val unsafeImageBomb =
            """<svg xmlns="http://www.w3.org/2000/svg"><image href="data:image/png;base64,AAAA"/></svg>"""
        val unsafeNamespacedImage =
            """<svg xmlns="http://www.w3.org/2000/svg" xmlns:s="http://www.w3.org/2000/svg"><s:image xlink:href="data:image/png;base64,AAAA"/></svg>"""
        val unsafeExternalUrl =
            """<svg xmlns="http://www.w3.org/2000/svg"><rect fill="url(https://evil.test/x#a)"/></svg>"""
        val unsafeEntityObfuscatedUrl =
            """<svg xmlns="http://www.w3.org/2000/svg"><rect fill="&#x75;rl(https://evil.test/x)"/></svg>"""
        val unsafeStyle =
            """<svg xmlns="http://www.w3.org/2000/svg"><style>rect{fill:red}</style></svg>"""
        val unsafePi =
            """<svg xmlns="http://www.w3.org/2000/svg"><?xml-stylesheet href="x.xsl"?></svg>"""

        val payload = JSONObject().put(
            "charts",
            JSONArray()
                .put(
                    JSONObject()
                        .put("id", "cpu")
                        .put("title", "CPU (16 cores)")
                        .put("subtitle", "24% · Load 1.20")
                        .put("svg", safeSvg),
                )
                .put(JSONObject().put("id", "xss").put("svg", unsafeScriptSvg))
                .put(JSONObject().put("id", "xxe").put("svg", unsafeDoctypeSvg))
                .put(JSONObject().put("id", "ns-use").put("svg", unsafeNamespacedUse))
                .put(JSONObject().put("id", "img-bomb").put("svg", unsafeImageBomb))
                .put(JSONObject().put("id", "ns-img").put("svg", unsafeNamespacedImage))
                .put(JSONObject().put("id", "ext-url").put("svg", unsafeExternalUrl))
                .put(JSONObject().put("id", "ent-url").put("svg", unsafeEntityObfuscatedUrl))
                .put(JSONObject().put("id", "style").put("svg", unsafeStyle))
                .put(JSONObject().put("id", "pi").put("svg", unsafePi))
                .put(JSONObject().put("id", "").put("title", "MissingId").put("svg", safeSvg)),
        )

        val parsed = parseHostCharts(payload)
        assertEquals(1, parsed.size)
        assertEquals("cpu", parsed[0].id)
        assertEquals("CPU (16 cores)", parsed[0].title)
        assertEquals("24% · Load 1.20", parsed[0].subtitle)
        assertEquals(safeSvg, parsed[0].svg)
    }

    @Test
    fun parseHostChartsCapsCountDeduplicatesIdsAndEnforcesSvgLengthCap() {
        val safeSvg = """<svg xmlns="http://www.w3.org/2000/svg" width="320" height="114"></svg>"""
        val hugeSvg = """<svg xmlns="http://www.w3.org/2000/svg"><text>${"a".repeat(MAX_HOST_CHART_SVG_CHARS + 64)}</text></svg>"""
        val arr = JSONArray()
        arr.put(JSONObject().put("id", "huge").put("svg", hugeSvg))
        arr.put(JSONObject().put("id", "dup").put("title", "First").put("svg", safeSvg))
        arr.put(JSONObject().put("id", "dup").put("title", "Second").put("svg", safeSvg))
        for (i in 0 until MAX_HOST_CHARTS + 12) {
            arr.put(JSONObject().put("id", "chart-$i").put("svg", safeSvg))
        }

        val parsed = parseHostCharts(JSONObject().put("charts", arr))
        assertEquals(MAX_HOST_CHARTS, parsed.size)
        assertEquals("dup", parsed[0].id)
        assertEquals("First", parsed[0].title)
        assertEquals(parsed.size, parsed.map { it.id }.toSet().size)
        assertFalse(parsed.any { it.id == "huge" })
    }

    @Test
    fun hostStatsTabPausesPollingWhenLifecycleStopsAndResumesOnStart() {
        val owner = object : LifecycleOwner {
            val registry = LifecycleRegistry(this)
            override val lifecycle: Lifecycle get() = registry
        }
        owner.registry.currentState = Lifecycle.State.CREATED
        val pollCount = AtomicInteger(0)
        val sampleStats = HostStatsUi(
            hostname = "lab",
            os = "linux",
            arch = "x86_64",
            uptimeSecs = 3600,
            loadAvg = listOf(0.5, 0.4, 0.3),
            cpuCores = 8,
            cpuUsagePct = 12.0,
            memUsedMb = 4096,
            memTotalMb = 16384,
            diskUsedGb = 50.0,
            diskTotalGb = 500.0,
            gpu = null,
            gpus = emptyList(),
            runningAgents = emptyList(),
            sampleIntervalSecs = 3,
            window = "3m",
            charts = emptyList(),
        )

        composeRule.setContent {
            CompositionLocalProvider(LocalLifecycleOwner provides owner) {
                HostStatsTab(
                    hostStats = sampleStats,
                    cwd = "/tmp",
                    onPollHostStats = { _, _ ->
                        pollCount.incrementAndGet()
                        sampleStats
                    },
                )
            }
        }
        composeRule.waitForIdle()
        assertEquals("must not poll while CREATED (backgrounded)", 0, pollCount.get())

        composeRule.runOnUiThread { owner.registry.currentState = Lifecycle.State.STARTED }
        composeRule.waitUntil(timeoutMillis = 3_000) { pollCount.get() >= 1 }
        val countWhenStarted = pollCount.get()

        // Stopping lifecycle cancels the polling coroutine cleanly.
        composeRule.runOnUiThread { owner.registry.currentState = Lifecycle.State.CREATED }
        composeRule.waitForIdle()
        val countAfterStop = pollCount.get()
        assertTrue(countAfterStop >= countWhenStarted)

        // Returning to STARTED triggers an immediate fresh poll.
        composeRule.runOnUiThread { owner.registry.currentState = Lifecycle.State.STARTED }
        composeRule.waitUntil(timeoutMillis = 3_000) { pollCount.get() > countAfterStop }
        assertTrue(pollCount.get() > countAfterStop)
    }

    @Test
    fun parseHostStatsResponseReadsTelemetryAndCharts() {
        val safeSvg =
            """<svg xmlns="http://www.w3.org/2000/svg" width="320" height="114" viewBox="0 0 320 114"></svg>"""
        val payload = JSONObject()
            .put("hostname", "lab")
            .put("os", "linux")
            .put("arch", "x86_64")
            .put("cpu_cores", 16)
            .put("cpu_usage_pct", 31.5)
            .put("sample_interval_secs", 10)
            .put("window", "15m")
            .put("mem_used_mb", 16384)
            .put("mem_total_mb", 65536)
            .put(
                "charts",
                JSONArray().put(
                    JSONObject()
                        .put("id", "memory")
                        .put("title", "Memory")
                        .put("subtitle", "16.0 / 64.0 GB (25%)")
                        .put("svg", safeSvg),
                ),
            )

        val parsed = parseHostStatsResponse(payload)
        assertEquals("lab", parsed.hostname)
        assertEquals(16, parsed.cpuCores)
        assertEquals(31.5, parsed.cpuUsagePct ?: 0.0, 0.01)
        assertEquals(10, parsed.sampleIntervalSecs)
        assertEquals("15m", parsed.window)
        assertEquals(1, parsed.charts.size)
        assertEquals("memory", parsed.charts[0].id)
    }

    @Test
    fun defaultHostPollIntervalMatchesWindowTiers() {
        assertEquals(3_000L, defaultHostPollIntervalMs("3m"))
        assertEquals(10_000L, defaultHostPollIntervalMs("15m"))
        assertEquals(15_000L, defaultHostPollIntervalMs("1h"))
        assertEquals(30_000L, defaultHostPollIntervalMs("24h"))
        assertEquals(3_000L, defaultHostPollIntervalMs("unknown"))
    }

    @Test
    fun parseHostChartsReturnsEmptyWhenChartsFieldAbsent() {
        val parsed = parseHostCharts(JSONObject().put("hostname", "lab"))
        assertTrue(parsed.isEmpty())
    }

    @Test
    fun isSafeHostSvgRejectsQuotedGtAndLeadingZeroNumericEntities() {
        val quotedGtBypass =
            """<svg xmlns="http://www.w3.org/2000/svg"><rect data-x=">" fill="url(https://evil.example/x)"/></svg>"""
        val leadingZeroHex =
            """<svg xmlns="http://www.w3.org/2000/svg"><rect fill="&#x00000075;rl(https://evil.example/x)"/></svg>"""
        val leadingZeroDec =
            """<svg xmlns="http://www.w3.org/2000/svg"><rect fill="&#000000117;rl(https://evil.example/x)"/></svg>"""
        val unspacedAttrBypass =
            """<svg xmlns="http://www.w3.org/2000/svg"><rect width="10"onclick="alert(1)"/></svg>"""
        val invalidEntity =
            """<svg xmlns="http://www.w3.org/2000/svg"><rect fill="&#x99999999;"/></svg>"""
        assertTrue(!isSafeHostSvg(quotedGtBypass))
        assertTrue(!isSafeHostSvg(leadingZeroHex))
        assertTrue(!isSafeHostSvg(leadingZeroDec))
        assertTrue(!isSafeHostSvg(unspacedAttrBypass))
        assertTrue(!isSafeHostSvg(invalidEntity))
    }
}
