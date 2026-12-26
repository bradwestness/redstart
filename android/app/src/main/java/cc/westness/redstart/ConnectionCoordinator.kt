package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.redstart_core.RedstartClient
import uniffi.redstart_core.RedstartEvent
import uniffi.redstart_core.RedstartEventListener

/**
 * Owns WebSocket connection lifecycle, reconnect scheduling, epoch/lock coordination,
 * failure handling, and connection persistence.
 */
internal class ConnectionCoordinator(
    private val rt: ViewModelRuntime,
) {
    internal val bootstrap = ConnectionSessionBootstrap(
        rt = rt,
        onAbortHardIncompatible = ::abortConnectForHardIncompatibility,
        onTeardownDisconnected = ::teardownDisconnectedConnectClient,
        onDispatchLateAction = ::dispatchPendingPostConnectAction,
    )

    fun connect(
        url: String,
        cwd: String,
        token: String? = rt.state.value.token,
        hostName: String = rt.state.value.hostName,
        preferredSessionId: String? = null,
        isAutoReconnect: Boolean = false,
    ) = connectInternal(
        HostConnectParams(
            url = url,
            cwd = cwd,
            token = token,
            hostName = hostName,
            preferredSessionId = preferredSessionId,
            preserveSession = isAutoReconnect && !preferredSessionId.isNullOrBlank(),
        ),
        isAutoReconnect = isAutoReconnect,
    )

    fun reconnectNow() {
        val s = rt.state.value
        if (s.url.isBlank()) return
        rt.reconnectCoordinator.cancel(resetAttempts = true)
        connectInternal(
            HostConnectParams(
                url = s.url,
                cwd = s.cwd,
                token = s.token,
                hostName = s.hostName,
                preferredSessionId = s.sessionId,
                preserveSession = !s.sessionId.isNullOrBlank(),
            ),
            isAutoReconnect = false,
        )
    }

    fun ensureConnectedOrDefer(
        action: PendingPostConnectAction,
        connectCwd: String = rt.state.value.cwd,
        preferredSessionId: String? = rt.state.value.sessionId,
    ): Boolean {
        val cur = rt.state.value
        val canRunNow = rt.client != null && cur.isConnected
        return when (rt.pendingConnectActions.deferOrRunIfConnected(canRunNow, action)) {
            PostConnectDispatch.RUN_NOW -> true
            PostConnectDispatch.DEFERRED_TO_CONNECT -> false
            PostConnectDispatch.START_CONNECT -> {
                if (cur.url.isNotBlank()) {
                    rt.reconnectCoordinator.cancel(resetAttempts = true)
                    connectInternal(
                        HostConnectParams(
                            url = cur.url,
                            cwd = connectCwd,
                            token = cur.token,
                            hostName = cur.hostName,
                            preferredSessionId = preferredSessionId,
                            preserveSession = !preferredSessionId.isNullOrBlank(),
                        ),
                        isAutoReconnect = false,
                    )
                }
                false
            }
        }
    }

    fun scheduleAutoReconnect(expectedEpoch: Long) {
        rt.reconnectCoordinator.schedule(
            scope = rt.scope,
            canSchedule = {
                expectedEpoch == rt.connectionEpoch.get() &&
                    rt.state.value.url.isNotBlank() &&
                    rt.state.value.serverHandshake?.isHardIncompatible() != true
            },
            canFire = {
                val cur = rt.state.value
                expectedEpoch == rt.connectionEpoch.get() &&
                    !cur.isConnected &&
                    cur.url.isNotBlank() &&
                    cur.serverHandshake?.isHardIncompatible() != true &&
                    rt.connectJob?.isActive != true
            },
            onTrigger = {
                if (expectedEpoch != rt.connectionEpoch.get()) return@schedule
                val cur = rt.state.value
                connect(
                    url = cur.url,
                    cwd = cur.cwd,
                    token = cur.token,
                    hostName = cur.hostName,
                    preferredSessionId = cur.sessionId,
                    isAutoReconnect = true,
                )
            },
        )
    }

    @Suppress("LongParameterList")
    fun persistConnection(
        url: String,
        hostName: String,
        cwd: String,
        token: String?,
        sessionId: String?,
        expectedEpoch: Long,
        activeAgentId: String? = null,
        syncRemoteState: Boolean = true,
        serverHostId: String? = null,
        expectedHostId: String? = null,
    ) {
        val resolvedAgentId = activeAgentId ?: ServerUrlResolver.inferAgentIdFromUrl(url)
        synchronized(rt.connectSetupLock) {
            if (expectedEpoch != rt.connectionEpoch.get() || rt.clientHolder.isCleared) return
            rt.hostManager.persistActiveConnection(
                hostId = expectedHostId ?: rt.state.value.activeHostId,
                url = url,
                hostName = hostName,
                cwd = cwd,
                token = token,
                sessionId = sessionId,
                activeAgentId = resolvedAgentId,
                serverHostId = serverHostId,
            )
        }
        rt.notifyViewingSessionIfSupported(expectedEpoch, sessionId)
        if (syncRemoteState && url.isNotBlank() && !sessionId.isNullOrBlank()) {
            rt.scope.launch(Dispatchers.IO) {
                if (expectedEpoch != rt.connectionEpoch.get()) return@launch
                WorkspaceClient.saveClientState(
                    wsUrl = url,
                    token = token,
                    activeAgentId = resolvedAgentId,
                    activeSessionId = sessionId,
                    activeCwd = cwd,
                )
            }
        }
    }

    fun applyRemoteBusySendMode(
        raw: String?,
        expectedEpoch: Long? = null,
        expectedHostId: String? = null,
    ) {
        if (raw.isNullOrBlank()) return
        if (expectedEpoch != null && expectedEpoch != rt.connectionEpoch.get()) return
        val mode = BusySendMode.fromWire(raw)
        if (!rt.hostManager.updateActiveHost(expectedEpoch, expectedHostId) { it.copy(busySendMode = mode.wireValue) }) {
            return
        }
        rt.state.update { cur ->
            val staleEpoch = expectedEpoch != null && expectedEpoch != rt.connectionEpoch.get()
            val staleHost = expectedHostId != null && cur.activeHostId != expectedHostId
            if (staleEpoch || staleHost) cur else cur.copy(busySendMode = mode)
        }
    }

    fun connectInternal(
        p: HostConnectParams,
        isAutoReconnect: Boolean = false,
        skipSaveCurrentDraft: Boolean = false,
        clearSearchHostId: String? = null,
        extraDetachedClient: RedstartClient? = null,
    ) {
        val trimmedUrl = p.url.trim()
        if (trimmedUrl.isEmpty() || ServerUrlResolver.parseValidatedWsUri(trimmedUrl) == null) {
            rt.cleanupTracker.launchDetached(extraDetachedClient, clearSearchHostId)
            return
        }
        val reqToken = p.token?.takeIf { it.isNotBlank() }
        if (!isAutoReconnect) {
            rt.voiceCoordinator.stopActiveVoice()
            rt.lanDiscovery.stop()
        }
        val launchedConnect = synchronized(rt.connectSetupLock) {
            setupConnectJobLocked(p, trimmedUrl, reqToken, isAutoReconnect, skipSaveCurrentDraft, clearSearchHostId, extraDetachedClient)
        }
        launchedConnect.start()
    }

    @Suppress("LongParameterList")
    private fun setupConnectJobLocked(
        p: HostConnectParams,
        trimmedUrl: String,
        reqToken: String?,
        isAutoReconnect: Boolean,
        skipSaveCurrentDraft: Boolean,
        clearSearchHostId: String?,
        extraDetachedClient: RedstartClient?,
    ): Job {
        val prevSnap = rt.state.value
        val prevUrl = prevSnap.url.trim()
        val resolvedHost = rt.hostManager.resolveOrCreateTargetHost(
            prevSnap.savedHosts, trimmedUrl, p.targetHostId, p.serverHostId, p.hostName, p.cwd, reqToken,
        )
        val effectiveToken = reqToken ?: resolvedHost.token.takeIf { it.isNotBlank() }
        val connHostId = resolvedHost.id
        val (switchingTarget, switchingHost) = resolveConnectSwitchFlags(
            prevSnap, prevUrl, connHostId, trimmedUrl, isAutoReconnect, clearSearchHostId,
        )
        val epoch = rt.connectionEpoch.incrementAndGet()
        val mySelectGen = rt.selectSessionGen.incrementAndGet()
        rt.turnGeneration.incrementAndGet()
        bindEpochHost(epoch, connHostId)
        rt.pendingConnectActions.markConnectStarted(epoch, clearPending = switchingTarget)
        val previousConnectJob = prepareForReconnectLocked(epoch, prevSnap, switchingTarget, switchingHost, skipSaveCurrentDraft)
        val detachedClient = rt.clientHolder.takeForDisconnect()
        rt.suppressErrorDialog = isAutoReconnect || p.quietFailure
        rt.hostManager.commitConnectStart(resolvedHost, trimmedUrl, p.cwd, effectiveToken, isAutoReconnect, switchingTarget, switchingHost)
        if (switchingTarget && !switchingHost) {
            val d = rt.draftStore.get(connHostId, p.preferredSessionId)
            rt.state.update {
                it.copy(
                    composerDraft = d.text,
                    pendingImages = d.images,
                    pendingResources = d.resources,
                    queuedPrompts = rt.promptQueueStore.forSession(p.preferredSessionId),
                )
            }
        }
        val cleanupGuard = rt.cleanupTracker.newConnectGuard(extraDetachedClient, detachedClient, previousConnectJob, clearSearchHostId)
        return rt.scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            try {
                runConnectPipeline(p, trimmedUrl, effectiveToken, connHostId, isAutoReconnect, epoch, mySelectGen, cleanupGuard)
            } finally {
                rt.pendingConnectActions.finishConnectWithoutDrain(epoch)
            }
        }.also { job ->
            job.invokeOnCompletion {
                rt.pendingConnectActions.finishConnectWithoutDrain(epoch)
                rt.cleanupTracker.dispatchFallback(cleanupGuard)
            }
            rt.connectJob = job
        }
    }

    private fun bindEpochHost(epoch: Long, hostId: String) {
        rt.epochHostIds[epoch] = hostId
        rt.epochHostIds.keys.filter { it < epoch - 8 }.forEach { rt.epochHostIds.remove(it) }
    }

    private fun resolveConnectSwitchFlags(
        prevSnap: RedstartUiState,
        prevUrl: String,
        connHostId: String,
        trimmedUrl: String,
        isAutoReconnect: Boolean,
        clearSearchHostId: String?,
    ): Pair<Boolean, Boolean> {
        if (isAutoReconnect) return false to false
        val repointedActive = clearSearchHostId != null && clearSearchHostId == connHostId && prevSnap.activeHostId == connHostId
        val switchingTarget = repointedActive || (prevUrl.isNotEmpty() && prevUrl != trimmedUrl)
        val switchingHost = repointedActive ||
            (prevSnap.activeHostId.isNotEmpty() && prevSnap.activeHostId != connHostId) ||
            (prevUrl.isNotEmpty() && !ServerUrlResolver.isSameHostTarget(prevUrl, trimmedUrl))
        return switchingTarget to switchingHost
    }

    private fun prepareForReconnectLocked(
        epoch: Long,
        prevSnap: RedstartUiState,
        switchingTarget: Boolean,
        switchingHost: Boolean,
        skipSaveCurrentDraft: Boolean,
    ): Job? {
        rt.bgIndexer.cancel()
        rt.reconnectCoordinator.cancel()
        val previousConnectJob = rt.connectJob
        previousConnectJob?.cancel()
        rt.selectSessionJob?.cancel()
        rt.silentSnapshotGate.cancelAndReset()
        rt.catalogRevTracker.reset(epoch)
        rt.replayBuffer.discard()
        rt.activePromptOwner.set(null)
        rt.activePromptJob?.cancel(CancellationException("Connection interrupted"))
        if (switchingTarget) rt.stopTurnService()
        if (switchingHost) {
            if (!skipSaveCurrentDraft) rt.draftStore.saveFromState(prevSnap)
            rt.teardownActiveHostScopedResourcesLocked()
        }
        return previousConnectJob
    }

    @Suppress("LongParameterList")
    private suspend fun runConnectPipeline(
        p: HostConnectParams,
        trimmedUrl: String,
        reqToken: String?,
        connHostId: String,
        isAutoReconnect: Boolean,
        epoch: Long,
        mySelectGen: Long,
        cleanupGuard: ConnectCleanupGuard,
    ) {
        cleanupGuard.runInlineIfUnclaimed()
        rt.cleanupTracker.joinPending()
        if (epoch != rt.connectionEpoch.get() || rt.clientHolder.isCleared) return
        disconnectNonCancellable(rt.clientHolder.takeForDisconnectIfCurrent(epoch, rt.connectionEpoch::get))
        if (epoch != rt.connectionEpoch.get() || rt.clientHolder.isCleared) return
        val listener = object : RedstartEventListener {
            override fun onEvent(event: RedstartEvent) = rt.bus.handleEvent(epoch, event)
        }
        val nextClient = runCatching { RedstartClient(trimmedUrl, reqToken, listener) }.getOrElse { err ->
            handleConnectFailure(err, epoch, null, trimmedUrl, isAutoReconnect, p.openEditorOnFailure, p.quietFailure)
            return
        }
        if (!rt.clientHolder.installIfCurrent(epoch, rt.connectionEpoch::get, nextClient)) {
            disconnectNonCancellable(nextClient)
            return
        }
        runCatching {
            bootstrap.completeClientConnect(p, trimmedUrl, reqToken, connHostId, isAutoReconnect, epoch, mySelectGen, nextClient)
        }.onFailure { err ->
            handleConnectFailure(err, epoch, nextClient, trimmedUrl, isAutoReconnect, p.openEditorOnFailure, p.quietFailure)
        }
    }

    private suspend fun abortConnectForHardIncompatibility(
        epoch: Long,
        nextClient: RedstartClient,
        trimmedUrl: String,
        isAutoReconnect: Boolean = false,
    ) {
        val nextEpoch = epoch + 1
        val claimed = rt.connectionEpoch.compareAndSet(epoch, nextEpoch)
        rt.pendingConnectActions.finishConnectWithoutDrain(epoch)
        rt.clientHolder.clearIfSame(nextClient)
        if (claimed) {
            rt.catalogRevTracker.reset(nextEpoch)
            rt.reconnectCoordinator.cancel(resetAttempts = true)
            val queued = rt.pendingPromptAfterConnect?.takeIf { it.targetUrl == trimmedUrl }
                ?.also { rt.pendingPromptAfterConnect = null }
            rt.voiceCoordinator.exitHandsFreeMode()
            rt.voiceCoordinator.stopActiveVoice()
            rt.stopTurnService()
            rt.state.update {
                if (rt.connectionEpoch.get() == nextEpoch) {
                    SessionLifecycleReducers.applyHardIncompatibleConnect(it, queued?.text, isAutoReconnect)
                } else {
                    it
                }
            }
        }
        disconnectNonCancellable(nextClient)
    }

    private suspend fun teardownDisconnectedConnectClient(epoch: Long, nextClient: RedstartClient) {
        rt.pendingConnectActions.finishConnectWithoutDrain(epoch)
        rt.clientHolder.clearIfSame(nextClient)
        disconnectNonCancellable(nextClient)
        rt.state.update { cur ->
            if (epoch != rt.connectionEpoch.get()) cur
            else cur.copy(isConnected = false, isLoadingSession = false, isGenerating = false, activityLabel = null)
        }
        rt.stopTurnServiceIfIdle()
        scheduleAutoReconnect(epoch)
    }

    internal suspend fun dispatchPendingPostConnectAction(
        epoch: Long,
        action: PendingPostConnectAction,
        currentSessionId: String?,
    ) {
        if (epoch != rt.connectionEpoch.get()) return
        withContext(Dispatchers.Main) {
            if (epoch != rt.connectionEpoch.get()) return@withContext
            when (action) {
                is PendingPostConnectAction.SelectSession -> {
                    if (action.sessionId != currentSessionId) rt.bus.selectSessionById(action.sessionId)
                }
                is PendingPostConnectAction.StartNewSession -> {
                    rt.bus.startNewSessionInCwd(action.cwd ?: rt.state.value.cwd)
                }
                is PendingPostConnectAction.ForkSession -> rt.bus.forkSession(action.session)
            }
        }
    }

    private suspend fun handleConnectSuperseded(epoch: Long, nextClient: RedstartClient) {
        var committed = false
        rt.state.update { cur ->
            if (!rt.clientHolder.isEpochLive(epoch, rt.connectionEpoch::get)) {
                committed = false
                cur
            } else {
                committed = true
                cur.copy(isConnected = true, needsTailscaleReminder = false, errorDialogMessage = null)
            }
        }
        if (!committed) {
            if (epoch != rt.connectionEpoch.get() || rt.clientHolder.isCleared) {
                rt.clientHolder.clearIfSame(nextClient)
                disconnectNonCancellable(nextClient)
            } else {
                teardownDisconnectedConnectClient(epoch, nextClient)
            }
            return
        }
        if (epoch != rt.connectionEpoch.get()) return
        rt.reconnectCoordinator.resetAttempts()
        val lateAction = rt.pendingConnectActions.finishConnectAndDrain(epoch)
        if (epoch != rt.connectionEpoch.get()) return
        rt.refreshSessionsAndWorktrees(expectedEpoch = epoch)
        rt.sessionRefresher.syncActiveTurns(expectedEpoch = epoch)
        if (lateAction != null) dispatchPendingPostConnectAction(epoch, lateAction, rt.state.value.sessionId)
    }

    @Suppress("LongParameterList")
    private suspend fun handleConnectFailure(
        err: Throwable,
        epoch: Long,
        nextClient: RedstartClient?,
        trimmedUrl: String,
        isAutoReconnect: Boolean,
        openEditorOnFailure: Boolean = false,
        quietFailure: Boolean = false,
    ) {
        if (err is SessionSwitchSupersededException) {
            nextClient?.let { handleConnectSuperseded(epoch, it) }
            return
        }
        nextClient?.let {
            rt.clientHolder.clearIfSame(it)
            disconnectNonCancellable(it)
        }
        if (err is CancellationException) throw err
        if (epoch != rt.connectionEpoch.get()) return
        commitConnectFailureState(
            err.message ?: err.toString(),
            epoch,
            trimmedUrl,
            isAutoReconnect,
            openEditorOnFailure,
            quietFailure,
        )
    }

    @Suppress("LongParameterList")
    internal fun commitConnectFailureState(
        errText: String,
        epoch: Long,
        trimmedUrl: String,
        isAutoReconnect: Boolean,
        openEditorOnFailure: Boolean = false,
        quietFailure: Boolean = false,
    ) {
        val vpnNow = rt.vpnMonitor.isVpnCurrentlyActive()
        val missingTailscale = !vpnNow &&
            (TailscaleDetector.isTailscaleUrl(trimmedUrl) || TailscaleDetector.isLikelyUnreachableError(errText))
        var staged: QueuedPrompt? = null
        val applied = rt.updateStateForEpoch(epoch) { cur ->
            staged = rt.pendingPromptAfterConnect?.takeIf { ((!isAutoReconnect && !quietFailure) || missingTailscale) && it.targetUrl == trimmedUrl }
            SessionLifecycleReducers.applyConnectError(
                cur,
                vpnNow,
                missingTailscale,
                isAutoReconnect,
                errText,
                staged?.text,
                openEditorOnFailure = openEditorOnFailure,
                quietFailure = quietFailure,
            )
        }
        if (!applied) return
        if (staged != null && rt.pendingPromptAfterConnect === staged) rt.pendingPromptAfterConnect = null
        if (epoch == rt.connectionEpoch.get()) {
            rt.stopTurnServiceIfIdle()
            if ((isAutoReconnect || quietFailure) && !missingTailscale) scheduleAutoReconnect(epoch)
        }
    }
}
