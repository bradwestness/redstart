package cc.westness.redstart

import uniffi.redstart_core.CorePanelActionOutcome
import uniffi.redstart_core.CoreSessionPanel
import uniffi.redstart_core.coreDismissSessionPanel
import uniffi.redstart_core.coreFetchSessionPanels
import uniffi.redstart_core.coreInvokePanelAction
import uniffi.redstart_core.coreTogglePanelChecklist

/**
 * Thin UniFFI facade for Dynamic Agent Panels (`/api/sessions/{id}/panels*`).
 * All HTTP transport, URL validation, and JSON parsing live in `redstart-core`.
 */
internal object DynamicPanelsApi {
    fun fetchSessionPanels(
        wsUrl: String,
        token: String?,
        sessionId: String,
        cwd: String?,
    ): List<CoreSessionPanel>? = runCatching {
        coreFetchSessionPanels(
            wsUrl = wsUrl,
            token = token,
            sessionId = sessionId,
            cwd = cwd,
        )
    }.getOrNull()

    @Suppress("LongParameterList")
    fun toggleChecklist(
        wsUrl: String,
        token: String?,
        sessionId: String,
        panelId: String,
        checklistId: String,
        itemId: String,
        checked: Boolean,
        agentId: String?,
        cwd: String?,
    ): CorePanelActionOutcome? = runCatching {
        coreTogglePanelChecklist(
            wsUrl = wsUrl,
            token = token,
            sessionId = sessionId,
            panelId = panelId,
            checklistId = checklistId,
            itemId = itemId,
            checked = checked,
            agentId = agentId,
            cwd = cwd,
        )
    }.getOrNull()

    @Suppress("LongParameterList")
    fun invokeAction(
        wsUrl: String,
        token: String?,
        sessionId: String,
        panelId: String,
        actionId: String,
        value: String?,
        agentId: String?,
        cwd: String?,
    ): CorePanelActionOutcome? = runCatching {
        coreInvokePanelAction(
            wsUrl = wsUrl,
            token = token,
            sessionId = sessionId,
            panelId = panelId,
            actionId = actionId,
            value = value,
            agentId = agentId,
            cwd = cwd,
        )
    }.getOrNull()

    fun dismissPanel(
        wsUrl: String,
        token: String?,
        sessionId: String,
        panelId: String,
    ): Boolean = runCatching {
        coreDismissSessionPanel(
            wsUrl = wsUrl,
            token = token,
            sessionId = sessionId,
            panelId = panelId,
        )
    }.getOrDefault(false)
}
