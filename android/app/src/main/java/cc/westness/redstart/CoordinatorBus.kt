package cc.westness.redstart

import uniffi.redstart_core.RedstartClient
import uniffi.redstart_core.RedstartEvent
import uniffi.redstart_core.ServerHandshakeEventInfo
import uniffi.redstart_core.SessionInfo

/**
 * Strongly-typed cross-coordinator command bus replacing `ViewModelRuntime`'s 16 `lateinit var`
 * callback fields with an explicit, named-parameter contract bound once by [RedstartViewModel].
 */
internal interface CoordinatorBus {
    fun handleEvent(epoch: Long, event: RedstartEvent)
    fun handleServerHandshake(epoch: Long, hostId: String, info: ServerHandshakeEventInfo)
    fun connectInternal(
        params: HostConnectParams,
        isAutoReconnect: Boolean = false,
        skipSaveCurrentDraft: Boolean = false,
        clearSearchHostId: String? = null,
        extraDetachedClient: RedstartClient? = null,
    )
    fun ensureConnectedOrDefer(
        action: PendingPostConnectAction,
        connectCwd: String,
        preferredSessionId: String?,
    ): Boolean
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
    )
    fun scheduleAutoReconnect(expectedEpoch: Long)
    fun applyRemoteBusySendMode(mode: String?, expectedEpoch: Long?, expectedHostId: String?)
    fun selectSessionById(sessionId: String, prefillDraft: String? = null, fallbackCwd: String? = null)
    fun selectAgent(agent: ServerAgentInfo, targetSessionId: String? = null, targetCwd: String? = null)
    fun startNewSessionInCwd(targetCwd: String)
    fun forkSession(session: SessionInfo)
    fun sendPrompt(text: String, audioClip: RecordedAudioClip? = null)
    fun cancelActiveTurn(onSettled: (() -> Unit)? = null, expectedHostId: String? = null)
    fun closeHostManager()
}

internal fun createCoordinatorBus(
    connection: ConnectionCoordinator,
    sessionSwitch: SessionSwitchCoordinator,
    promptTurns: PromptTurnCoordinator,
    eventCoordinator: RedstartEventCoordinator,
    onCloseHostManager: () -> Unit,
): CoordinatorBus = object : CoordinatorBus {
    override fun handleEvent(epoch: Long, event: RedstartEvent) = eventCoordinator.handleEvent(epoch, event)
    override fun handleServerHandshake(epoch: Long, hostId: String, info: ServerHandshakeEventInfo) =
        eventCoordinator.handleServerHandshakeEvent(epoch, hostId, info)
    override fun connectInternal(
        params: HostConnectParams,
        isAutoReconnect: Boolean,
        skipSaveCurrentDraft: Boolean,
        clearSearchHostId: String?,
        extraDetachedClient: RedstartClient?,
    ) = connection.connectInternal(params, isAutoReconnect, skipSaveCurrentDraft, clearSearchHostId, extraDetachedClient)
    override fun ensureConnectedOrDefer(
        action: PendingPostConnectAction,
        connectCwd: String,
        preferredSessionId: String?,
    ): Boolean = connection.ensureConnectedOrDefer(action, connectCwd, preferredSessionId)
    override fun persistConnection(
        url: String,
        hostName: String,
        cwd: String,
        token: String?,
        sessionId: String?,
        expectedEpoch: Long,
        activeAgentId: String?,
        syncRemoteState: Boolean,
        serverHostId: String?,
        expectedHostId: String?,
    ) = connection.persistConnection(
        url, hostName, cwd, token, sessionId, expectedEpoch, activeAgentId, syncRemoteState, serverHostId, expectedHostId,
    )
    override fun scheduleAutoReconnect(expectedEpoch: Long) = connection.scheduleAutoReconnect(expectedEpoch)
    override fun applyRemoteBusySendMode(mode: String?, expectedEpoch: Long?, expectedHostId: String?) =
        connection.applyRemoteBusySendMode(mode, expectedEpoch, expectedHostId)
    override fun selectSessionById(sessionId: String, prefillDraft: String?, fallbackCwd: String?) =
        sessionSwitch.selectSessionById(sessionId, prefillDraft, fallbackCwd)
    override fun selectAgent(agent: ServerAgentInfo, targetSessionId: String?, targetCwd: String?) =
        sessionSwitch.selectAgent(agent, targetSessionId, targetCwd)
    override fun startNewSessionInCwd(targetCwd: String) = sessionSwitch.startNewSessionInCwd(targetCwd)
    override fun forkSession(session: SessionInfo) = sessionSwitch.forkSession(session)
    override fun sendPrompt(text: String, audioClip: RecordedAudioClip?) = promptTurns.sendPrompt(text, audioClip)
    override fun cancelActiveTurn(onSettled: (() -> Unit)?, expectedHostId: String?) =
        promptTurns.interactive.cancelActiveTurn(onSettled, expectedHostId)
    override fun closeHostManager() = onCloseHostManager()
}
