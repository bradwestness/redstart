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
        assertFalse(isSafeElicitationUri("https://evil.com:443\\@github.com"))
        assertFalse(isSafeElicitationUri("https://github.com:443@evil.com/login"))
        assertFalse(isSafeElicitationUri("https://example.com/\u202Emoc.buhtig"))
        assertFalse(isSafeElicitationUri("  "))
        assertFalse(isSafeElicitationUri(null))
    }

    @Test
    fun rejectsNonFiniteNumbersAndInvalidRequiredFieldsWithoutCrashing() {
        val numField = ElicitationFieldInfo(
            name = "threshold",
            title = "Threshold",
            description = null,
            fieldType = "number",
            required = true,
            options = emptyList(),
            defaultValue = null,
        )
        val intField = ElicitationFieldInfo(
            name = "count",
            title = "Count",
            description = null,
            fieldType = "integer",
            required = true,
            options = emptyList(),
            defaultValue = null,
        )
        assertFalse(isValidElicitationField(numField, "NaN", null))
        assertFalse(isValidElicitationField(numField, "Infinity", null))
        assertFalse(isValidElicitationField(numField, "1e999", null))
        assertTrue(isValidElicitationField(numField, "0.75", null))
        assertFalse(isValidElicitationField(intField, "12.5", null))
        assertFalse(isValidElicitationField(intField, "abc", null))
        assertTrue(isValidElicitationField(intField, "42", null))

        // Must NOT throw JSONException on NaN/Infinity!
        val json = buildElicitationContentJson(
            fields = listOf(numField, intField),
            textValues = mapOf("threshold" to "NaN", "count" to "abc"),
            boolValues = emptyMap(),
            multiValues = emptyMap(),
        )
        assertEquals("{}", json)
    }

    @Test
    fun snapshotAppendLiveDeltasPreservesElicitationAndRunningTools() {
        val liveTool = TimelineItem.Tool(
            id = "t-1",
            toolCallId = "tc-1",
            title = "cargo test",
            kind = "execute",
            status = "in_progress",
            detail = null,
        )
        val liveElicit = TimelineItem.Elicitation(
            id = "el-1",
            requestIdJson = "43",
            mode = "form",
            message = "Pick option",
            elicitationId = null,
            url = null,
            fields = emptyList(),
        )
        val merged = SessionHostApi.appendLiveDeltas(
            base = listOf(TimelineItem.Chat("u-1", "You", "Run checks")),
            deltas = listOf(liveTool, liveElicit),
        )
        assertEquals(3, merged.size)
        assertEquals("in_progress", (merged[1] as TimelineItem.Tool).status)
        assertTrue(merged[2] is TimelineItem.Elicitation)
    }

    @Test
    fun dedupesQueuedPromptAndReplacesDuplicateSubagentToolCard() {
        val list = mutableListOf<TimelineItem>(
            TimelineItem.Chat("u-1", "You", "Pivot to tests"),
            TimelineItem.Tool("t-sa", "tc-sa", "invoke_subagent", null, "in_progress", null),
        )
        ElicitationStateReducers.dedupeAndAppendQueuedPrompt(list, "u-2", "Pivot to tests")
        assertEquals(2, list.size)

        ElicitationStateReducers.upsertSubagentItem(
            list,
            "sa-1",
            uniffi.redstart_core.RedstartEvent.SubagentUpdated(
                sessionId = "s-1",
                subagentId = "tc-sa",
                role = "Auditor",
                agentType = "research",
                model = "pro",
                status = "running",
                summary = "Checking",
                toolCount = 1u,
            ),
        )
        assertEquals(2, list.size)
        assertTrue(list[1] is TimelineItem.Subagent)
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

    @Test
    fun composerReplyAnswersSingleAndMultiQuestionElicitations() {
        val multi = TimelineItem.Elicitation(
            id = "el-1",
            requestIdJson = "\"1\"",
            mode = "form",
            message = "The agent has a question.",
            elicitationId = null,
            url = null,
            fields = listOf(
                ElicitationFieldInfo(
                    name = "q1", title = "Target?", description = null, fieldType = "enum", required = false,
                    options = listOf(
                        ElicitationOptionInfo("1", "(Recommended) Alpha", null),
                        ElicitationOptionInfo("2", "Internal", null),
                    ),
                    defaultValue = null,
                ),
                ElicitationFieldInfo("q1_other", "Other", null, "string", false, emptyList(), null),
                ElicitationFieldInfo(
                    name = "q2", title = "Trigger?", description = null, fieldType = "enum", required = false,
                    options = listOf(
                        ElicitationOptionInfo("1", "(Recommended) Both", null),
                        ElicitationOptionInfo("2", "Tags only", null),
                    ),
                    defaultValue = null,
                ),
                ElicitationFieldInfo("q2_other", "Other", null, "string", false, emptyList(), null),
            ),
        )
        val numbered = JSONObject(
            ElicitationReplyHelper.buildComposerElicitationContentJson(
                multi,
                "1. (Recommended) Alpha\n2. Tags only",
            )!!,
        )
        assertEquals("1", numbered.getString("q1"))
        assertEquals("2", numbered.getString("q2"))

        val recommended = JSONObject(
            ElicitationReplyHelper.buildComposerElicitationContentJson(multi, "All recommended")!!,
        )
        assertEquals("1", recommended.getString("q1"))
        assertEquals("1", recommended.getString("q2"))

        val freeform = JSONObject(
            ElicitationReplyHelper.buildComposerElicitationContentJson(multi, "Use custom staging track")!!,
        )
        assertEquals("Use custom staging track", freeform.getString("q1_other"))

        val snap = SessionHostApi.parseSnapshotJson(
            JSONObject(
                """{"session_id":"s-el","items":[],"plan":[],"config_options":[],"pending_elicitations":[{"jsonrpc":"2.0","id":"1","method":"elicitation/create","params":{"sessionId":"s-el","mode":"form","message":"Pick one","requestedSchema":{"type":"object","properties":{"q1":{"type":"string","oneOf":[{"const":"1","title":"A"}]}}}}}]}""",
            ),
            "s-el",
        )
        assertEquals(1, snap.items.size)
        assertTrue(snap.items[0] is TimelineItem.Elicitation)
        assertEquals(
            "Reply to agent's question…",
            ElicitationReplyHelper.composerPlaceholder(RedstartUiState(isGenerating = true, items = snap.items)),
        )

        val permQ = TimelineItem.Permission(
            id = "p-7",
            requestId = 7u,
            title = "AskUserQuestion",
            options = listOf(uniffi.redstart_core.PermissionOption("allow", "Submit", "allow_once")),
            questions = listOf(
                uniffi.redstart_core.UserQuestionInfo(
                    question = "Which build tool?",
                    header = "Build tool",
                    options = listOf(
                        uniffi.redstart_core.UserQuestionOptionInfo("cargo", "Rust"),
                        uniffi.redstart_core.UserQuestionOptionInfo("npm", "Node"),
                    ),
                    multiSelect = false,
                ),
            ),
        )
        val permReply = ElicitationReplyHelper.resolveComposerReply(listOf(permQ), "1", emptyList(), emptyList(), null)
        assertTrue(permReply is ComposerQuestionReply.PermissionAnswer)
        assertEquals("cargo", (permReply as ComposerQuestionReply.PermissionAnswer).answers["0"])
    }
}
