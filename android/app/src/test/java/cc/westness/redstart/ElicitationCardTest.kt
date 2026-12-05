package cc.westness.redstart

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.ElicitationFieldInfo
import uniffi.redstart_core.ElicitationOptionInfo

@RunWith(RobolectricTestRunner::class)
class ElicitationCardTest {
    @Test
    fun validatesSafeElicitationUris() {
        assertTrue(isSafeElicitationUri("https://github.com/login/device"))
        assertTrue(isSafeElicitationUri("http://127.0.0.1:8080/callback"))
        assertFalse(isSafeElicitationUri("javascript:alert(1)"))
        assertFalse(isSafeElicitationUri("file:///etc/passwd"))
        assertFalse(isSafeElicitationUri("  "))
        assertFalse(isSafeElicitationUri(null))
    }

    @Test
    fun serializesTypedElicitationFormContentJson() {
        val fields = listOf(
            ElicitationFieldInfo(
                name = "strategy",
                title = "Strategy",
                description = null,
                fieldType = "enum",
                required = true,
                options = listOf(ElicitationOptionInfo("balanced", "Balanced", null)),
                defaultValue = "balanced",
            ),
            ElicitationFieldInfo(
                name = "dry_run",
                title = "Dry Run",
                description = null,
                fieldType = "boolean",
                required = false,
                options = emptyList(),
                defaultValue = "true",
            ),
            ElicitationFieldInfo(
                name = "retries",
                title = "Retries",
                description = null,
                fieldType = "integer",
                required = false,
                options = emptyList(),
                defaultValue = null,
            ),
            ElicitationFieldInfo(
                name = "targets",
                title = "Targets",
                description = null,
                fieldType = "multi_enum",
                required = false,
                options = listOf(
                    ElicitationOptionInfo("web", "Web", null),
                    ElicitationOptionInfo("android", "Android", null),
                ),
                defaultValue = null,
            ),
        )
        val raw = buildElicitationContentJson(
            fields = fields,
            textValues = mapOf("strategy" to "balanced", "retries" to "3"),
            boolValues = mapOf("dry_run" to true),
            multiValues = mapOf("targets" to linkedSetOf("web", "android")),
        )
        val obj = JSONObject(raw)
        assertEquals("balanced", obj.getString("strategy"))
        assertTrue(obj.getBoolean("dry_run"))
        assertEquals(3L, obj.getLong("retries"))
        assertEquals(2, obj.getJSONArray("targets").length())
    }

    @Test
    fun formatsCompactionLabelAndParsesSnapshotInlineCommands() {
        assertEquals(
            "Context compacted · freed 12k tok",
            ElicitationStateReducers.formatCompactionLabel("Context compacted", 12_400u),
        )
        assertEquals(
            "Context compacted",
            ElicitationStateReducers.formatCompactionLabel("Context compacted", null),
        )
        val snap = SessionHostApi.parseSnapshotJson(
            JSONObject(
                """{"session_id":"s-1","items":[],"plan":[],"config_options":[],"available_commands":[{"name":"compact","description":"Compact context"}]}""",
            ),
            "s-1",
        )
        assertEquals(1, snap.availableCommands.size)
        assertEquals("/compact", snap.availableCommands[0].name)
    }

    @Test
    fun upsertsSubagentItemsInPlacePreservingId() {
        val list = mutableListOf<TimelineItem>()
        ElicitationStateReducers.upsertSubagentItem(
            list,
            "sa-first",
            uniffi.redstart_core.RedstartEvent.SubagentUpdated(
                sessionId = "s-1",
                subagentId = "tc-1",
                role = "Security Auditor",
                agentType = "research",
                model = "pro",
                status = "running",
                summary = "Auditing auth",
                toolCount = 0u,
            ),
        )
        ElicitationStateReducers.upsertSubagentItem(
            list,
            "sa-second",
            uniffi.redstart_core.RedstartEvent.SubagentUpdated(
                sessionId = "s-1",
                subagentId = "tc-1",
                role = "Security Auditor",
                agentType = "research",
                model = "pro",
                status = "completed",
                summary = "All checks passed",
                toolCount = 3u,
            ),
        )
        assertEquals(1, list.size)
        val sa = list[0] as TimelineItem.Subagent
        assertEquals("sa-first", sa.id)
        assertEquals("completed", sa.status)
        assertEquals(3, sa.toolCount)
    }
}
