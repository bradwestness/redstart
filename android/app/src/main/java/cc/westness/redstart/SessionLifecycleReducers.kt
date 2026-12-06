package cc.westness.redstart

import uniffi.redstart_core.RedstartEvent

internal object SessionLifecycleReducers {
    fun applyAuthResult(
        current: RedstartUiState,
        success: Boolean,
        message: String,
    ): RedstartUiState = current.copy(
        pendingAuthPrompt = if (success) null else current.pendingAuthPrompt,
        bannerMessage = message,
        bannerSessionId = null,
    )

    fun applyToggleVoiceReplies(current: RedstartUiState, next: Boolean): RedstartUiState = current.copy(
        voiceRepliesEnabled = next,
        handsFreeEnabled = if (!next) false else current.handsFreeEnabled,
        speakingItemId = if (!next) null else current.speakingItemId,
    )

    fun applyCompactionFinished(
        current: RedstartUiState,
        sessionId: String,
        errorMessage: String?,
    ): RedstartUiState = if (current.sessionId == sessionId) {
        current.copy(
            isGenerating = false,
            activityLabel = null,
            bannerMessage = errorMessage ?: current.bannerMessage,
            bannerSessionId = null,
        )
    } else {
        current
    }

    fun applySteerFailed(
        current: RedstartUiState,
        sessionId: String,
        errorMessage: String,
    ): RedstartUiState = if (sessionId.isBlank() || sessionId == current.sessionId) {
        current.copy(
            isGenerating = false,
            activityLabel = null,
            bannerMessage = "Interrupt prompt failed: $errorMessage",
            bannerSessionId = null,
        )
    } else {
        current
    }

    fun applySendQueuedNowFailed(
        current: RedstartUiState,
        sessionId: String,
        updatedQueue: List<QueuedFollowUp>?,
        syncedWithServer: Boolean,
    ): RedstartUiState {
        val banner = if (syncedWithServer) {
            "Queued prompt could not be steered — synced with server"
        } else {
            "Couldn't send queued prompt — check connection and retry"
        }
        if (current.sessionId != sessionId) {
            return current.copy(bannerMessage = banner, bannerSessionId = null)
        }
        val activeTurn = current.activeTurns[sessionId]
        val keepGenerating = syncedWithServer && activeTurn != null
        val nextActivity = when {
            keepGenerating -> activeTurn?.label?.ifBlank { "Working…" }
            current.activityLabel == "Steering…" -> null
            else -> current.activityLabel
        }
        return current.copy(
            queuedPrompts = updatedQueue ?: current.queuedPrompts,
            isGenerating = if (current.activityLabel == "Steering…") keepGenerating else current.isGenerating,
            activityLabel = nextActivity,
            bannerMessage = banner,
            bannerSessionId = null,
        )
    }

    @Suppress("LongParameterList")
    fun applyConnectStart(
        current: RedstartUiState,
        trimmedUrl: String,
        cwd: String,
        token: String?,
        hostName: String,
        isAutoReconnect: Boolean,
        switchingTarget: Boolean,
        switchingHost: Boolean,
    ): RedstartUiState {
        val hostCleared = if (switchingHost) clearHostScopedState(current) else current
        val targetCleared = if (switchingTarget) {
            hostCleared.copy(isGenerating = false, activityLabel = null)
        } else {
            hostCleared
        }
        val authCleared = if (!isAutoReconnect || switchingTarget) {
            targetCleared.copy(
                authSupportsLogout = false,
                authMethods = emptyList(),
                pendingAuthPrompt = null,
            )
        } else {
            targetCleared
        }
        return authCleared.copy(
            url = trimmedUrl,
            cwd = cwd.trim().ifEmpty { "." },
            token = token,
            hostName = hostName,
            activeAgentId = resolveNextAgentId(trimmedUrl, authCleared.activeAgentId, switchingTarget, switchingHost),
            isConnected = false,
            connectionState = if (isAutoReconnect) "Reconnecting…" else "Connecting…",
            isLoadingSession = !isAutoReconnect && (authCleared.items.isEmpty() || switchingTarget),
            showConnectionEditor = if (isAutoReconnect) authCleared.showConnectionEditor else false,
            agentCapabilities = if (isAutoReconnect) authCleared.agentCapabilities else null,
            bannerMessage = null,
            bannerSessionId = null,
            errorDialogMessage = if (isAutoReconnect) null else authCleared.errorDialogMessage,
        )
    }

    private fun clearHostScopedState(current: RedstartUiState): RedstartUiState =
        current.clearUsage().copy(
            sessionId = null,
            sessions = emptyList(),
            items = emptyList(),
            planSteps = emptyList(),
            configOptions = emptyList(),
            slashCommands = emptyList(),
            availableAgents = emptyList(),
            queuedPrompts = emptyList(),
            activeTurns = emptyMap(),
            sessionsAwaitingAttention = emptySet(),
        )

    private fun resolveNextAgentId(
        trimmedUrl: String,
        currentAgentId: String?,
        switchingTarget: Boolean,
        switchingHost: Boolean,
    ): String? {
        val inferred = ServerUrlResolver.inferAgentIdFromUrl(trimmedUrl)
        return when {
            switchingHost -> inferred
            switchingTarget -> inferred ?: currentAgentId
            else -> currentAgentId
        }
    }

    fun applyConnectError(
        current: RedstartUiState,
        vpnActive: Boolean,
        missingTailscale: Boolean,
        isAutoReconnect: Boolean,
        errorText: String,
        restoredDraftText: String? = null,
    ): RedstartUiState = current.copy(
        isVpnActive = vpnActive,
        needsTailscaleReminder = missingTailscale,
        connectionState = when {
            missingTailscale -> "Waiting for Tailscale"
            isAutoReconnect -> "Disconnected"
            else -> "Connection failed"
        },
        isConnected = false,
        isLoadingSession = false,
        isGenerating = false,
        activityLabel = null,
        composerDraft = if (!restoredDraftText.isNullOrBlank()) {
            current.composerDraft.ifBlank { restoredDraftText }
        } else {
            current.composerDraft
        },
        showConnectionEditor = if (isAutoReconnect || missingTailscale) current.showConnectionEditor else true,
        errorDialogMessage = if (isAutoReconnect || missingTailscale) current.errorDialogMessage else errorText,
    )

    fun applyUsageEvent(
        current: RedstartUiState,
        event: RedstartEvent.UsageUpdated,
    ): RedstartUiState {
        val merged = (current.sessionUsage ?: SessionUsageUi()).merge(event)
        return current.copy(
            usedTokens = merged.usedTokens,
            maxTokens = merged.maxTokens,
            sessionCostAmount = merged.costAmount,
            sessionCostCurrency = merged.costCurrency,
            sessionUsage = merged,
        )
    }
}
