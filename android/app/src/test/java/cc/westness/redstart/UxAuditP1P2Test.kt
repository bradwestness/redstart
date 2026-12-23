package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Test

class UxAuditP1P2Test {
    @Test
    fun stripScheduleMarkdownPreviewPreservesSnakeCaseIdentifiers() {
        val raw = "# Weekly Digest\n\n| Crate | File |\n|---|---|\n| **redstart_server** | `web_schedules_cron.rs` |\n"
        assertEquals(
            "Weekly Digest · Crate File · redstart_server web_schedules_cron.rs",
            stripScheduleMarkdownPreview(raw),
        )
    }

    @Test
    fun formatAgentHubDisplayNameMapsLocalAndRemoteIds() {
        assertEquals("Antigravity", formatAgentHubDisplayName("agy"))
        assertEquals("Qwen Code", formatAgentHubDisplayName("qwen"))
        assertEquals("Claude Code", formatAgentHubDisplayName("remote_mac_claude-code_deadbeef"))
        assertEquals("custom-agent", formatAgentHubDisplayName("custom-agent"))
    }

    @Test
    fun mergeRecentCwdsDeduplicatesVarHomeAliases() {
        val merged = HostProfileStore.mergeRecentCwds(
            "/home/brad/source/repos/",
            listOf("/var/home/brad/source/repos", "/var/home/brad/source/repos/redstart"),
        )
        assertEquals(
            listOf("/home/brad/source/repos/", "/var/home/brad/source/repos/redstart"),
            merged,
        )
    }
}
