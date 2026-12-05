package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class HostStatsTabTest {
    @Test
    fun parseHostChartsAcceptsSafeSvgsAndRejectsUnsafePayloads() {
        val safeSvg =
            """<svg xmlns="http://www.w3.org/2000/svg" width="320" height="114" viewBox="0 0 320 114"><rect width="320" height="114" fill="#0c1322"/></svg>"""
        val unsafeScriptSvg =
            """<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"""
        val unsafeDoctypeSvg =
            """<!DOCTYPE svg><svg xmlns="http://www.w3.org/2000/svg"></svg>"""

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
                .put(
                    JSONObject()
                        .put("id", "xss")
                        .put("title", "Bad")
                        .put("subtitle", "")
                        .put("svg", unsafeScriptSvg),
                )
                .put(
                    JSONObject()
                        .put("id", "xxe")
                        .put("title", "Bad2")
                        .put("subtitle", "")
                        .put("svg", unsafeDoctypeSvg),
                )
                .put(
                    JSONObject()
                        .put("id", "")
                        .put("title", "MissingId")
                        .put("svg", safeSvg),
                ),
        )

        val parsed = parseHostCharts(payload)
        assertEquals(1, parsed.size)
        assertEquals("cpu", parsed[0].id)
        assertEquals("CPU (16 cores)", parsed[0].title)
        assertEquals("24% · Load 1.20", parsed[0].subtitle)
        assertEquals(safeSvg, parsed[0].svg)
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
            .put("sample_interval_secs", 3)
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
        assertEquals(3, parsed.sampleIntervalSecs)
        assertEquals(1, parsed.charts.size)
        assertEquals("memory", parsed.charts[0].id)
    }

    @Test
    fun parseHostChartsReturnsEmptyWhenChartsFieldAbsent() {
        val parsed = parseHostCharts(JSONObject().put("hostname", "lab"))
        assertTrue(parsed.isEmpty())
    }
}
