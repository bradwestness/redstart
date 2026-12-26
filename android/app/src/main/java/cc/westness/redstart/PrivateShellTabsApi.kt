package cc.westness.redstart

import uniffi.redstart_core.CorePtyHandoffToken
import uniffi.redstart_core.CorePtyTabSummary
import uniffi.redstart_core.CoreRawNotification
import uniffi.redstart_core.PtyEventListener
import uniffi.redstart_core.PtyScreenSnapshot
import uniffi.redstart_core.RedstartPtyClient
import uniffi.redstart_core.coreClosePtyTab
import uniffi.redstart_core.coreFetchPtyTabs
import uniffi.redstart_core.coreRequestPtyHandoff
import uniffi.redstart_core.coreSanitizePtyLabel
import uniffi.redstart_core.coreUpdatePtyTab

internal interface PrivateShellTabsGateway {
    fun fetchTabs(wsUrl: String, token: String?): List<CorePtyTabSummary>?
    fun requestHandoff(wsUrl: String, token: String?, sessionId: String): CorePtyHandoffToken?
    fun renameTab(wsUrl: String, token: String?, sessionId: String, rawLabel: String): CorePtyTabSummary?
    fun closeTab(wsUrl: String, token: String?, sessionId: String): Boolean
}

internal interface PrivateShellClientHandle {
    suspend fun connectTab(
        label: String?,
        persistent: Boolean,
        resumeSessionId: String?,
        resumeToken: String?,
    )

    fun sendTextNow(text: String, ctrlArmed: Boolean): Boolean
    fun sendBytesNow(bytes: ByteArray): Boolean
    fun updateSizeNow(cols: UShort, rows: UShort)
    fun setScrollback(offset: UInt): PtyScreenSnapshot
    fun reconnectNow()
    fun detach()
    fun disconnect()
    fun close()
}

internal class RedstartPtyClientHandle(
    private val inner: RedstartPtyClient,
) : PrivateShellClientHandle {
    override suspend fun connectTab(
        label: String?,
        persistent: Boolean,
        resumeSessionId: String?,
        resumeToken: String?,
    ) {
        inner.connectTab(label, persistent, resumeSessionId, resumeToken)
    }

    override fun sendTextNow(text: String, ctrlArmed: Boolean): Boolean = inner.sendTextNow(text, ctrlArmed)
    override fun sendBytesNow(bytes: ByteArray): Boolean = inner.sendBytesNow(bytes)
    override fun updateSizeNow(cols: UShort, rows: UShort) = inner.updateSizeNow(cols, rows)
    override fun setScrollback(offset: UInt): PtyScreenSnapshot = inner.setScrollback(offset)
    override fun reconnectNow() = inner.reconnectNow()
    override fun detach() = inner.detach()
    override fun disconnect() = inner.disconnect()
    override fun close() = inner.close()
}

internal object PrivateShellTabsApi : PrivateShellTabsGateway {
    override fun fetchTabs(wsUrl: String, token: String?): List<CorePtyTabSummary>? =
        runCatching { coreFetchPtyTabs(wsUrl.trim(), token?.takeIf { it.isNotBlank() }) }.getOrNull()

    override fun requestHandoff(wsUrl: String, token: String?, sessionId: String): CorePtyHandoffToken? =
        runCatching {
            coreRequestPtyHandoff(wsUrl.trim(), token?.takeIf { it.isNotBlank() }, sessionId)
        }.getOrNull()

    override fun renameTab(
        wsUrl: String,
        token: String?,
        sessionId: String,
        rawLabel: String,
    ): CorePtyTabSummary? {
        val clean = runCatching { coreSanitizePtyLabel(rawLabel) }.getOrNull() ?: return null
        return runCatching {
            coreUpdatePtyTab(wsUrl.trim(), token?.takeIf { it.isNotBlank() }, sessionId, clean, null)
        }.getOrNull()
    }

    override fun closeTab(wsUrl: String, token: String?, sessionId: String): Boolean =
        runCatching {
            coreClosePtyTab(wsUrl.trim(), token?.takeIf { it.isNotBlank() }, sessionId)
        }.getOrDefault(false)
}

internal fun ptyProgramStatusNeedsAttention(status: String?): Boolean {
    val norm = status?.trim()?.lowercase()?.replace('-', '_') ?: return false
    return norm == "needs_input" || norm == "error"
}

internal fun anyPtyTabNeedsAttention(tabs: List<CorePtyTabSummary>): Boolean =
    tabs.any { ptyProgramStatusNeedsAttention(it.programStatus) }

internal fun formatProgramStatusLabel(status: String?, detail: String?): String? {
    val norm = status?.trim()?.lowercase()?.replace('-', '_') ?: return null
    val base = when (norm) {
        "working" -> "Working"
        "idle" -> "Idle"
        "needs_input" -> "Needs input"
        "done" -> "Done"
        "error" -> "Error"
        else -> return null
    }
    val cleanDetail = detail?.trim()?.takeIf { it.isNotEmpty() }
    return if (cleanDetail != null) "$base · $cleanDetail" else base
}

internal fun applyProgramStatusToTabs(
    tabs: List<CorePtyTabSummary>,
    sessionId: String?,
    status: String?,
    detail: String?,
): List<CorePtyTabSummary> {
    if (sessionId.isNullOrBlank()) return tabs
    return tabs.map { tab ->
        if (tab.sessionId == sessionId) {
            tab.copy(programStatus = status, statusDetail = detail)
        } else {
            tab
        }
    }
}

internal fun selectPreferredPtyTab(
    tabs: List<CorePtyTabSummary>,
    preferredSessionId: String?,
): CorePtyTabSummary? =
    tabs.firstOrNull { it.sessionId == preferredSessionId } ?: tabs.firstOrNull()

data class PendingSuggestedTerminalCommand(
    val command: String,
    val reason: String? = null,
    val cwd: String? = null,
    val sessionId: String? = null,
)

data class PendingPtyAttentionUi(
    val sessionId: String,
    val label: String? = null,
    val status: String? = null,
    val detail: String? = null,
)

internal fun formatPtyAttentionTitle(attn: PendingPtyAttentionUi): String {
    val suffix = attn.label?.trim()?.takeIf { it.isNotEmpty() }?.let { ": $it" }.orEmpty()
    val raw = if (attn.status == "error") {
        "Private Shell error$suffix"
    } else {
        "Private Shell needs input$suffix"
    }
    return raw.take(80)
}

internal fun formatPtyAttentionSubtitle(attn: PendingPtyAttentionUi): String =
    attn.detail?.trim()?.takeIf { it.isNotEmpty() }?.take(180)
        ?: "Open Private Shell to inspect this tab."

internal fun applyPtyTabsChangedToState(
    current: RedstartUiState,
    ev: CoreRawNotification.PtyTabsChanged,
): RedstartUiState {
    val nextSeq = current.ptyTabsChangedSeq + 1L
    val sid = ev.sessionId.trim()
    if (ev.needsAttention && sid.isNotEmpty()) {
        return current.copy(
            ptyTabsChangedSeq = nextSeq,
            ptyTabsAttentionIds = current.ptyTabsAttentionIds + sid,
            pendingPtyAttention = PendingPtyAttentionUi(
                sessionId = sid,
                label = ev.label,
                status = ev.status,
                detail = ev.detail,
            ),
            hapticEventSeq = current.hapticEventSeq + 1,
        )
    }
    val clearsAttention = sid.isNotEmpty() && (
        ev.reason == "status" ||
            ev.reason == "closed" ||
            ev.reason == "exited" ||
            ev.reason == "expired" ||
            ev.reason == "attached"
        )
    if (!clearsAttention) {
        return current.copy(ptyTabsChangedSeq = nextSeq)
    }
    val nextIds = current.ptyTabsAttentionIds - sid
    val nextPending = current.pendingPtyAttention?.takeUnless { it.sessionId == sid }
    return current.copy(
        ptyTabsChangedSeq = nextSeq,
        ptyTabsAttentionIds = nextIds,
        pendingPtyAttention = nextPending,
    )
}

internal fun syncPtyAttentionIdsFromTabs(
    current: RedstartUiState,
    tabs: List<CorePtyTabSummary>,
): RedstartUiState {
    val nextIds = if (anyPtyTabNeedsAttention(tabs)) {
        tabs.filter { ptyProgramStatusNeedsAttention(it.programStatus) }
            .map { it.sessionId }
            .toSet()
    } else {
        emptySet()
    }
    val nextPending = current.pendingPtyAttention?.takeIf { it.sessionId in nextIds }
    return if (nextIds == current.ptyTabsAttentionIds && nextPending == current.pendingPtyAttention) {
        current
    } else {
        current.copy(
            ptyTabsAttentionIds = nextIds,
            pendingPtyAttention = nextPending,
        )
    }
}

enum class PrivateShellStatus {
    INSECURE_TRANSPORT,
    CONNECTING,
    CONNECTED,
    RECONNECTING,
    EXITED,
    ERROR,
    DISCONNECTED,
}

data class PrivateShellUiState(
    val status: PrivateShellStatus = PrivateShellStatus.DISCONNECTED,
    val statusMessage: String = "Disconnected",
    val reconnectAttempt: Int = 0,
    val shell: String = "",
    val cwd: String = "",
    val fingerprint: String = "",
    val snapshot: PtyScreenSnapshot? = null,
    val foregroundProcess: String? = null,
    val exitCode: Int? = null,
    val ctrlArmed: Boolean = false,
    val tabs: List<CorePtyTabSummary> = emptyList(),
    val activeSessionId: String? = null,
    val activeTabLabel: String = "",
    val persistent: Boolean = true,
    val programStatus: String? = null,
    val statusDetail: String? = null,
)

internal fun PrivateShellUiState.hasRunningForegroundJob(): Boolean =
    (status == PrivateShellStatus.CONNECTED || status == PrivateShellStatus.RECONNECTING) &&
        !foregroundProcess.isNullOrBlank()

internal fun PrivateShellStatus.showsStatusBanner(): Boolean = when (this) {
    PrivateShellStatus.RECONNECTING,
    PrivateShellStatus.EXITED,
    PrivateShellStatus.ERROR,
    PrivateShellStatus.DISCONNECTED,
    -> true
    else -> false
}

internal fun applyPrivateShellReconnecting(
    prev: PrivateShellUiState,
    attempt: Int,
    reason: String,
): PrivateShellUiState {
    val cleanReason = reason.trim().take(80)
    val suffix = if (cleanReason.isNotEmpty() && !cleanReason.equals("Connection interrupted", ignoreCase = true)) {
        " ($cleanReason)"
    } else {
        ""
    }
    return prev.copy(
        status = PrivateShellStatus.RECONNECTING,
        reconnectAttempt = attempt,
        statusMessage = "Reconnecting shell · attempt $attempt$suffix",
    )
}

internal fun createEpochGuardedPtyListener(
    isCurrentEpoch: () -> Boolean,
    updateState: ((PrivateShellUiState) -> PrivateShellUiState) -> Unit,
    onTabAttachedRefresh: () -> Unit,
): PtyEventListener = object : PtyEventListener {
    override fun onConnected(shell: String, cwd: String, fingerprint: String) {
        if (!isCurrentEpoch()) return
        updateState {
            it.copy(
                status = PrivateShellStatus.CONNECTED,
                statusMessage = "Connected",
                reconnectAttempt = 0,
                shell = shell,
                cwd = cwd,
                fingerprint = fingerprint,
                exitCode = null,
            )
        }
    }

    override fun onTabAttached(sessionId: String, label: String, persistent: Boolean) {
        if (!isCurrentEpoch()) return
        updateState {
            it.copy(
                activeSessionId = sessionId,
                activeTabLabel = label,
                persistent = persistent,
                programStatus = null,
                statusDetail = null,
            )
        }
        onTabAttachedRefresh()
    }

    override fun onReconnecting(attempt: UInt, reason: String) {
        if (!isCurrentEpoch()) return
        val attemptNum = attempt.toInt().coerceAtLeast(1)
        updateState { prev -> applyPrivateShellReconnecting(prev, attemptNum, reason) }
    }

    override fun onScreenUpdated(snapshot: PtyScreenSnapshot) {
        if (!isCurrentEpoch()) return
        updateState { it.copy(snapshot = snapshot) }
    }

    override fun onForegroundProcessChanged(process: String?) {
        if (!isCurrentEpoch()) return
        updateState { it.copy(foregroundProcess = process?.takeIf { p -> p.isNotBlank() }) }
    }

    override fun onProgramStatusChanged(status: String?, detail: String?) {
        if (!isCurrentEpoch()) return
        updateState { prev ->
            prev.copy(
                programStatus = status,
                statusDetail = detail,
                tabs = applyProgramStatusToTabs(prev.tabs, prev.activeSessionId, status, detail),
            )
        }
    }

    override fun onExited(exitCode: Int) {
        if (!isCurrentEpoch()) return
        updateState {
            it.copy(
                status = PrivateShellStatus.EXITED,
                statusMessage = "Exited ($exitCode)",
                exitCode = exitCode,
            )
        }
    }

    override fun onError(message: String) {
        if (!isCurrentEpoch()) return
        updateState {
            it.copy(
                status = PrivateShellStatus.ERROR,
                statusMessage = message,
                foregroundProcess = null,
            )
        }
    }

    override fun onClosed() {
        if (!isCurrentEpoch()) return
        updateState { prev ->
            if (
                prev.status == PrivateShellStatus.CONNECTED ||
                prev.status == PrivateShellStatus.CONNECTING ||
                prev.status == PrivateShellStatus.RECONNECTING
            ) {
                prev.copy(
                    status = PrivateShellStatus.DISCONNECTED,
                    statusMessage = "Disconnected",
                    reconnectAttempt = 0,
                    foregroundProcess = null,
                )
            } else {
                prev
            }
        }
    }
}
