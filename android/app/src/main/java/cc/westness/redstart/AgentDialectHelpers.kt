package cc.westness.redstart

import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.SessionInfo

/**
 * Pure agent-agnostic UI state helpers shared by [RedstartViewModel].
 * All agent dialect normalization (per-cwd session fan-out, legacy RPC fallbacks,
 * config option canonicalization) is handled on `redstart-server`.
 */
internal object AgentDialectHelpers {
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
