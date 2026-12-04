package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.redstart_core.ConfigOptionChoice
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.SlashCommandInfo

class LocalSlashCommandsTest {

    @Test
    fun parsesAllLocalCommandsAndAliases() {
        assertEquals(LocalSlashAction.Clear, parseLocalSlashCommand("/clear"))
        assertEquals(LocalSlashAction.NewSession(null), parseLocalSlashCommand("/new"))
        assertEquals(LocalSlashAction.NewSession("/tmp/demo"), parseLocalSlashCommand("/new /tmp/demo"))
        assertEquals(LocalSlashAction.OpenUsage, parseLocalSlashCommand("/usage"))
        assertEquals(LocalSlashAction.OpenUsage, parseLocalSlashCommand("/cost"))
        assertEquals(LocalSlashAction.OpenUsage, parseLocalSlashCommand("/context"))
        assertEquals(LocalSlashAction.OpenDiff, parseLocalSlashCommand("/diff"))
        assertEquals(LocalSlashAction.OpenStatus, parseLocalSlashCommand("/status"))
        assertEquals(LocalSlashAction.Rename("Fix login bug"), parseLocalSlashCommand("/rename Fix login bug"))
        assertEquals(LocalSlashAction.Export, parseLocalSlashCommand("/export"))
        assertEquals(LocalSlashAction.Model("sonnet"), parseLocalSlashCommand("/model sonnet"))
        assertEquals(LocalSlashAction.TogglePin, parseLocalSlashCommand("/pin"))
        assertEquals(LocalSlashAction.Fork, parseLocalSlashCommand("/fork"))
        assertEquals(LocalSlashAction.OpenTasks, parseLocalSlashCommand("/tasks"))
        assertEquals(LocalSlashAction.OpenTasks, parseLocalSlashCommand("/schedules"))
        // Agent-native commands pass straight through untouched.
        assertNull(parseLocalSlashCommand("/compact"))
        assertNull(parseLocalSlashCommand("/plan"))
        assertNull(parseLocalSlashCommand("hello world"))
    }

    @Test
    fun mergesLocalAndAgentCommandsWithoutDuplicates() {
        val merged = mergeSlashCommands(
            listOf(
                SlashCommandInfo("/clear", "Agent clear"),
                SlashCommandInfo("/compact", "Compact conversation"),
            ),
        )
        assertEquals(1, merged.count { it.name == "/clear" })
        assertTrue(merged.any { it.name == "/compact" })
        assertTrue(merged.any { it.name == "/usage" })
    }

    @Test
    fun matchesModelChoicesByExactOrSubstring() {
        val opt = ConfigOptionInfo(
            id = "model",
            name = "Model",
            category = "model",
            currentValue = "gemini-4-neon-high",
            options = listOf(
                ConfigOptionChoice("gemini-4-neon-high", "Gemini 4 Neon (High)", null),
                ConfigOptionChoice("claude-sonnet-5-5-high", "Claude Sonnet 5.5 (High)", null),
            ),
        )
        assertEquals("claude-sonnet-5-5-high", matchConfigChoice(opt, "sonnet")?.value)
        assertEquals("gemini-4-neon-high", matchConfigChoice(opt, "gemini-4-neon-high")?.value)
        assertNull(matchConfigChoice(opt, "nonexistent"))
    }
}
