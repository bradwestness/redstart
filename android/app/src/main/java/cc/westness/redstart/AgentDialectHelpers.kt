package cc.westness.redstart

import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.RedstartClient
import uniffi.redstart_core.SessionInfo

/**
 * Pure dialect compatibility helpers shared by [RedstartViewModel] for agents with
 * per-workspace session listing or partial tool-lifecycle updates (such as `qwen --acp`).
 */
internal object AgentDialectHelpers {
    fun isQwenAgent(agentId: String?, url: String): Boolean {
        val raw = agentId?.trim()?.lowercase().orEmpty()
        if (raw.contains("qwen")) return true
        val inferred = ServerUrlResolver.inferAgentIdFromUrl(url)?.lowercase().orEmpty()
        return inferred.contains("qwen")
    }

    fun mergeSessionLists(
        primary: List<SessionInfo>,
        secondary: List<SessionInfo>,
    ): List<SessionInfo> {
        if (secondary.isEmpty()) return primary
        if (primary.isEmpty()) return secondary
        val seen = HashSet<String>(primary.size + secondary.size)
        val out = ArrayList<SessionInfo>(primary.size + secondary.size)
        for (s in primary) {
            if (seen.add(s.id)) out.add(s)
        }
        for (s in secondary) {
            if (seen.add(s.id)) out.add(s)
        }
        return out
    }

    suspend fun fetchMergedSessions(
        client: RedstartClient,
        agentId: String?,
        url: String,
        cwd: String?,
    ): List<SessionInfo> {
        val primary = runCatching { client.listSessionsParsed() }.getOrDefault(emptyList())
        val trimmedCwd = cwd?.trim().orEmpty()
        if (!isQwenAgent(agentId, url) || trimmedCwd.isEmpty() || trimmedCwd == ".") {
            return primary
        }
        val scoped = runCatching { client.listSessionsForCwd(trimmedCwd) }.getOrDefault(emptyList())
        return mergeSessionLists(primary, scoped)
    }

    fun resolveToolCallActivity(
        existingTitle: String?,
        eventTitle: String,
        eventStatus: String,
    ): String? {
        if (eventTitle.isBlank() && eventStatus.isBlank()) return null
        val effectiveStatus = eventStatus.ifBlank { "in_progress" }
        val effectiveTitle = eventTitle.ifBlank { existingTitle?.takeIf { it.isNotBlank() } ?: "Tool call" }
        return if (effectiveStatus == "in_progress" || effectiveStatus == "pending") {
            "Running ${effectiveTitle.take(24)}…"
        } else {
            "Working…"
        }
    }

    fun applyConfigOptionValue(
        options: List<ConfigOptionInfo>,
        configId: String,
        value: String,
    ): List<ConfigOptionInfo> {
        val clean = value.trim()
        if (clean.isEmpty()) return options
        return options.map { opt ->
            val matches = opt.id == configId || (configId == "mode" && opt.category == "mode")
            if (matches) opt.copy(currentValue = clean) else opt
        }
    }

    fun applySessionTitleUpdate(
        sessions: List<SessionInfo>,
        sessionId: String,
        title: String,
        fallbackCwd: String,
    ): List<SessionInfo> {
        val updated = sessions.map { s -> if (s.id == sessionId) s.copy(title = title) else s }
        return if (updated.any { it.id == sessionId }) {
            updated
        } else {
            listOf(SessionInfo(id = sessionId, title = title, cwd = fallbackCwd)) + updated
        }
    }
}
