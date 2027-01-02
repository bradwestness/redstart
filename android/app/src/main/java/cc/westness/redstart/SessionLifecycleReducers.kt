package cc.westness.redstart

import uniffi.redstart_core.PromptResourceAttachment
import uniffi.redstart_core.RedstartEvent
import uniffi.redstart_core.ServerHandshakeEventInfo
import uniffi.redstart_core.SessionInfo

internal const val RESUMING_SESSION_STATUS = "Resuming session…"

internal object SessionLifecycleReducers {
    fun canDispatchPrompt(
        state: RedstartUiState,
        trimmed: String,
        images: List<PendingImageAttachment>,
        resources: List<PromptResourceAttachment>,
        audioClip: RecordedAudioClip?,
    ): Boolean = !state.isHardIncompatibleHost() &&
        (trimmed.isNotEmpty() || images.isNotEmpty() || resources.isNotEmpty() || audioClip != null)

    fun applyServerHandshake(
        current: RedstartUiState,
        handshake: ServerHandshakeEventInfo,
    ): RedstartUiState {
        val prevVersion = current.serverHandshake?.serverVersion?.takeIf { it.isNotBlank() }
        val nextVersion = handshake.serverVersion?.takeIf { it.isNotBlank() }
        val versionChanged = current.serverHandshake != null && prevVersion != nextVersion
        val keepUpdateAvailable = current.isUpdatingServer &&
            handshake.isSelfUpdateSupported() &&
            !versionChanged
        return current.copy(
            serverHandshake = handshake,
            serverUpdateAvailable = if (keepUpdateAvailable) current.serverUpdateAvailable else false,
            serverUpdateNotice = if (current.isUpdatingServer) current.serverUpdateNotice else null,
        )
    }

    fun dismissCompatibilityBanner(current: RedstartUiState): RedstartUiState =
        current.copy(dismissedCompatibilityKey = current.serverHandshake?.compatibilityKey())

    fun shouldAutoReconnect(
        state: RedstartUiState,
        connectInFlight: Boolean,
        connectJobActive: Boolean,
    ): Boolean = state.url.isNotBlank() &&
        !state.isConnected &&
        !state.isHardIncompatibleHost() &&
        !connectInFlight &&
        !connectJobActive

    fun applyStagedPromptForReconnect(current: RedstartUiState): RedstartUiState {
        val base = if (current.bannerMessage == RESUMING_SESSION_STATUS) current.clearBanner() else current
        return base.copy(
            composerDraft = "",
            connectionState = RESUMING_SESSION_STATUS,
            activityLabel = if (base.isGenerating) base.activityLabel else RESUMING_SESSION_STATUS,
        )
    }

    fun applyHardIncompatibleConnect(
        current: RedstartUiState,
        restoredDraftText: String? = null,
        isAutoReconnect: Boolean = false,
    ): RedstartUiState {
        val base = if (current.bannerMessage == RESUMING_SESSION_STATUS) current.clearBanner() else current
        return base.copy(
            isConnected = false,
            isLoadingSession = false,
            isGenerating = false,
            activityLabel = null,
            connectionState = "Update required",
            showConnectionEditor = if (isAutoReconnect) base.showConnectionEditor else false,
            errorDialogMessage = null,
            composerDraft = if (!restoredDraftText.isNullOrBlank()) {
                base.composerDraft.ifBlank { restoredDraftText }
            } else {
                base.composerDraft
            },
        )
    }
    fun applyAuthResult(
        current: RedstartUiState,
        success: Boolean,
        message: String,
    ): RedstartUiState = current.withBanner(message).copy(
        pendingAuthPrompt = if (success) null else current.pendingAuthPrompt,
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
        current.withBanner(errorMessage ?: current.bannerMessage).copy(
            isGenerating = false,
            activityLabel = null,
        )
    } else {
        current
    }

    fun applySteerFailed(
        current: RedstartUiState,
        sessionId: String,
        errorMessage: String,
    ): RedstartUiState = if (sessionId.isBlank() || sessionId == current.sessionId) {
        current.withBanner("Interrupt prompt failed: $errorMessage").copy(
            isGenerating = false,
            activityLabel = null,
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
            return current.withBanner(banner)
        }
        val activeTurn = current.activeTurns[sessionId]
        val keepGenerating = syncedWithServer && activeTurn != null
        val nextActivity = when {
            keepGenerating -> activeTurn.label.ifBlank { "Working…" }
            current.activityLabel == "Steering…" -> null
            else -> current.activityLabel
        }
        return current.withBanner(banner).copy(
            queuedPrompts = updatedQueue ?: current.queuedPrompts,
            isGenerating = if (current.activityLabel == "Steering…") keepGenerating else current.isGenerating,
            activityLabel = nextActivity,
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
            hostCleared.clearUsage().copy(
                sessionId = null,
                items = emptyList(),
                planSteps = emptyList(),
                configOptions = emptyList(),
                slashCommands = emptyList(),
                isGenerating = false,
                activityLabel = null,
                sessions = emptyList(),
                sessionCatalogMeta = emptyMap(),
                gitStatus = null,
                workspaceDiagnostics = null,
                workspaceFiles = emptyList(),
                workspaceNestedFiles = emptyMap(),
                workspaceFilesMeta = WorkspaceFilesMetaUi(),
                activeFilePreview = null,
                loadingFilePreviewTitle = null,
                filePreviewError = null,
                worktrees = emptyList(),
                inlineReview = InlineDiffReviewState(),
            )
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
            errorDialogMessage = if (isAutoReconnect) null else authCleared.errorDialogMessage,
        ).clearBanner()
    }

    private fun clearHostScopedState(current: RedstartUiState): RedstartUiState =
        current.clearUsage().clearBanner().copy(
            sessionId = null,
            sessions = emptyList(),
            items = emptyList(),
            planSteps = emptyList(),
            configOptions = emptyList(),
            slashCommands = emptyList(),
            availableAgents = emptyList(),
            queuedPrompts = emptyList(),
            activeTurns = emptyMap(),
            sessionCatalogMeta = emptyMap(),
            sessionsAwaitingAttention = emptySet(),
            attentionInbox = AttentionInboxSnapshot.EMPTY,
            attentionBusyIds = emptySet(),
            attentionFeedback = null,
            sessionFilter = SessionFilter.RECENT,
            sessionSearchQuery = "",
            searchSnippets = emptyMap(),
            composerDraft = "",
            pendingImages = emptyList(),
            pendingResources = emptyList(),
            pendingPhoneUrl = null,
            pendingPhoneClipboard = null,
            pendingPhoneFile = null,
            pendingSuggestedCommand = null,
            ptyTabsChangedSeq = 0L,
            ptyTabsAttentionIds = emptySet(),
            pendingPtyAttention = null,
            vdisplayChangedSeq = 0L,
            pendingVirtualDisplayTakeover = null,
            pendingHumanOps = emptyList(),
            resolvedHumanOpIds = emptyList(),
            pendingMcpReconnect = null,
            gitStatus = null,
            gitHistory = null,
            gitHistoryPath = null,
            workspaceDiagnostics = null,
            workspaceFiles = emptyList(),
            workspaceNestedFiles = emptyMap(),
            workspaceFilesMeta = WorkspaceFilesMetaUi(),
            workspaceFileQuery = "",
            hostStats = null,
            activeFilePreview = null,
            loadingFilePreviewTitle = null,
            filePreviewError = null,
            schedules = emptyList(),
            scheduleError = null,
            workspaceLoading = false,
            worktrees = emptyList(),
            inlineReview = InlineDiffReviewState(),
            tailnetDiscoveredHosts = emptyList(),
            tailnetDiscoveryLoading = false,
            serverHandshake = null,
            dismissedCompatibilityKey = null,
            isUpdatingServer = false,
            serverUpdateAvailable = false,
            serverUpdateNotice = null,
        )

    private fun resolveNextAgentId(
        trimmedUrl: String,
        currentAgentId: String?,
        switchingTarget: Boolean,
        switchingHost: Boolean,
    ): String? {
        val inferred = ServerUrlResolver.inferAgentIdFromUrl(trimmedUrl)
        return when {
            switchingHost || switchingTarget -> inferred
            else -> currentAgentId
        }
    }

    fun applyConnectSuccess(
        current: RedstartUiState,
        activeSession: String,
        updatedSessions: List<SessionInfo>,
        restoredDraft: SessionDraft?,
    ): RedstartUiState {
        val bannerCleaned = if (current.bannerMessage == RESUMING_SESSION_STATUS) current.clearBanner() else current
        val cleaned = SessionHistoryReconciler.clearSessionAttention(bannerCleaned, activeSession)
        val draftAlreadySent = restoredDraft != null &&
            restoredDraft.images.isEmpty() &&
            restoredDraft.resources.isEmpty() &&
            DraftRestoreReducers.isDraftAlreadySentInTimeline(restoredDraft.text, cleaned.items)
        val applyDraft = restoredDraft != null &&
            !draftAlreadySent &&
            cleaned.composerDraft.isEmpty() && cleaned.pendingImages.isEmpty() && cleaned.pendingResources.isEmpty()
        return cleaned.copy(
            sessions = updatedSessions,
            sessionId = activeSession,
            isConnected = true,
            isLoadingSession = false,
            activityLabel = if (cleaned.activityLabel == RESUMING_SESSION_STATUS) null else cleaned.activityLabel,
            needsTailscaleReminder = false,
            errorDialogMessage = null,
            composerDraft = if (applyDraft) restoredDraft.text else cleaned.composerDraft,
            pendingImages = if (applyDraft) restoredDraft.images else cleaned.pendingImages,
            pendingResources = if (applyDraft) restoredDraft.resources else cleaned.pendingResources,
        )
    }

    fun applyConnectionChanged(
        current: RedstartUiState,
        label: String,
        connected: Boolean,
        errMsg: String?,
        connectInFlight: Boolean,
        suppressErrorDialog: Boolean,
        willAutoReconnect: Boolean = false,
    ): RedstartUiState = current.copy(
        connectionState = if ((suppressErrorDialog || willAutoReconnect) && !connected) "Reconnecting…" else label,
        isConnected = connected && !connectInFlight,
        isGenerating = if (!connected) false else current.isGenerating,
        activityLabel = if (!connected) null else current.activityLabel,
        errorDialogMessage = when {
            connected -> null
            suppressErrorDialog -> null
            errMsg != null -> errMsg
            else -> current.errorDialogMessage
        },
    )

    @Suppress("LongParameterList")
    fun applyConnectError(
        current: RedstartUiState,
        vpnActive: Boolean,
        missingTailscale: Boolean,
        isAutoReconnect: Boolean,
        errorText: String,
        restoredDraftText: String? = null,
        openEditorOnFailure: Boolean = false,
        quietFailure: Boolean = false,
    ): RedstartUiState {
        val suppressInterrupts = isAutoReconnect || missingTailscale || quietFailure
        val base = if (current.bannerMessage == RESUMING_SESSION_STATUS) current.clearBanner() else current
        return base.copy(
            isVpnActive = vpnActive,
            needsTailscaleReminder = missingTailscale,
            connectionState = when {
                missingTailscale -> "Waiting for Tailscale"
                isAutoReconnect || quietFailure -> "Disconnected"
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
            showConnectionEditor = if (openEditorOnFailure && !suppressInterrupts) true else current.showConnectionEditor,
            errorDialogMessage = if (suppressInterrupts) null else errorText,
        )
    }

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

    fun applyQueuedPrompt(
        current: RedstartUiState,
        sessionId: String,
        nextQueue: List<QueuedFollowUp>,
        clearComposerDraft: Boolean,
    ): RedstartUiState {
        if (current.sessionId != sessionId) return current
        return if (clearComposerDraft) {
            current.copy(
                composerDraft = "",
                pendingImages = emptyList(),
                pendingResources = emptyList(),
                queuedPrompts = nextQueue,
            )
        } else {
            current.copy(queuedPrompts = nextQueue)
        }
    }

    fun applyEnqueuePromptFailed(
        current: RedstartUiState,
        sessionId: String,
        remainingQueue: List<QueuedFollowUp>,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
    ): RedstartUiState = if (current.sessionId != sessionId) {
        current.withBanner("Couldn't queue follow-up — draft saved to session")
    } else {
        current.withBanner("Couldn't queue follow-up — check connection and retry").copy(
            queuedPrompts = remainingQueue,
            composerDraft = DraftRestoreReducers.mergeRestoredDraftText(current.composerDraft, trimmed),
            pendingImages = DraftRestoreReducers.mergeRestoredImages(current.pendingImages, imagesToSend),
            pendingResources = DraftRestoreReducers.mergeRestoredResources(current.pendingResources, resourcesToSend),
        )
    }

    @Suppress("LongParameterList")
    fun applyOptimisticPromptTurn(
        current: RedstartUiState,
        label: String,
        msgId: String,
        displayBody: String,
        imageCount: Int,
        clearComposerDraft: Boolean,
        attachments: List<UserAttachmentUi> = emptyList(),
        steered: Boolean = false,
    ): RedstartUiState {
        val base = if (current.bannerMessage == RESUMING_SESSION_STATUS) current.clearBanner() else current
        return base.copy(
            isGenerating = true,
            activityLabel = label,
            planSteps = emptyList(),
            speakingItemId = null,
            composerDraft = if (clearComposerDraft) "" else base.composerDraft,
            pendingImages = if (clearComposerDraft) emptyList() else base.pendingImages,
            pendingResources = if (clearComposerDraft) emptyList() else base.pendingResources,
            items = base.items + TimelineItem.Chat(
                id = msgId,
                sender = "You",
                body = displayBody,
                imageCount = imageCount,
                attachments = attachments,
                steered = steered,
            ),
        )
    }

    fun clearSteeredFlag(
        current: RedstartUiState,
        sessionId: String,
        msgId: String,
    ): RedstartUiState {
        if (current.sessionId != sessionId) return current
        val idx = current.items.indexOfLast { it is TimelineItem.Chat && it.id == msgId && it.steered }
        if (idx < 0) return current
        val updated = current.items.toMutableList()
        val cur = updated[idx] as TimelineItem.Chat
        updated[idx] = cur.copy(steered = false)
        return current.copy(items = updated)
    }
}
