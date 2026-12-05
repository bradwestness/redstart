package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.redstart_core.ConfigOptionChoice
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.SessionInfo

class AgentDialectHelpersTest {
    @Test
    fun detectsQwenByAgentIdOrUrl() {
        assertTrue(AgentDialectHelpers.isQwenAgent("qwen", "wss://host.ts.net/acp"))
        assertTrue(AgentDialectHelpers.isQwenAgent("Qwen-Code", "wss://host.ts.net/acp"))
        assertTrue(AgentDialectHelpers.isQwenAgent(null, "wss://host.ts.net/acp/qwen"))
        assertFalse(AgentDialectHelpers.isQwenAgent("agy", "wss://host.ts.net/acp/agy"))
    }

    @Test
    fun mergesAndDeduplicatesSessionListsPreservingOrder() {
        val a = SessionInfo(id = "s1", title = "One", cwd = "/var/home/user/repo")
        val b = SessionInfo(id = "s2", title = "Two", cwd = "/var/home/user/repo")
        val dup = SessionInfo(id = "s2", title = "Two dup", cwd = "/var/home/user/repo")
        val c = SessionInfo(id = "s3", title = "Three", cwd = "/var/home/user/repo/redstart")
        val merged = AgentDialectHelpers.mergeSessionLists(listOf(a, b), listOf(dup, c))
        assertEquals(listOf("s1", "s2", "s3"), merged.map { it.id })
        assertEquals("Two", merged[1].title)
    }

    @Test
    fun resolveToolCallActivityPreservesExistingTitleAndIgnoresMetadataOnlyUpdates() {
        assertNull(AgentDialectHelpers.resolveToolCallActivity("ReadFile: hello.txt", "", ""))
        assertEquals(
            "Running ReadFile: hello.txt…",
            AgentDialectHelpers.resolveToolCallActivity("ReadFile: hello.txt", "", "in_progress"),
        )
        assertEquals(
            "Working…",
            AgentDialectHelpers.resolveToolCallActivity("ReadFile: hello.txt", "", "completed"),
        )
        assertEquals(
            "Running Shell: echo hi…",
            AgentDialectHelpers.resolveToolCallActivity(null, "Shell: echo hi", "pending"),
        )
    }

    @Test
    fun appliesConfigOptionAndSessionTitleUpdatesCleanly() {
        val opts = listOf(
            ConfigOptionInfo(
                id = "mode",
                name = "Mode",
                category = "mode",
                currentValue = "default",
                options = listOf(ConfigOptionChoice("default", "Default", null), ConfigOptionChoice("plan", "Plan", null)),
            ),
        )
        val updatedOpts = AgentDialectHelpers.applyConfigOptionValue(opts, "mode", "plan")
        assertEquals("plan", updatedOpts[0].currentValue)

        val sessions = listOf(SessionInfo(id = "s1", title = "Old", cwd = "/tmp"))
        val renamed = AgentDialectHelpers.applySessionTitleUpdate(sessions, "s1", "New", "/tmp")
        assertEquals("New", renamed[0].title)
        val inserted = AgentDialectHelpers.applySessionTitleUpdate(sessions, "s2", "Fresh", "/tmp")
        assertEquals(listOf("s2", "s1"), inserted.map { it.id })
    }
}
