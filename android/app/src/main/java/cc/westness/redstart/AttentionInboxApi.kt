package cc.westness.redstart

import org.json.JSONObject
import uniffi.redstart_core.CoreAttentionActionOutcome
import uniffi.redstart_core.CoreAttentionCounts
import uniffi.redstart_core.CoreAttentionElicitation
import uniffi.redstart_core.CoreAttentionInbox
import uniffi.redstart_core.CoreAttentionInterruptedRun
import uniffi.redstart_core.CoreAttentionItem
import uniffi.redstart_core.CoreAttentionParkedWait
import uniffi.redstart_core.CoreAttentionPermission
import uniffi.redstart_core.CoreParkedWaitActionRequest
import uniffi.redstart_core.coreAttentionMarkAllRead
import uniffi.redstart_core.coreAttentionMarkSessionRead
import uniffi.redstart_core.coreAttentionResolveInterruptedRun
import uniffi.redstart_core.coreAttentionResolveParkedWait
import uniffi.redstart_core.coreAttentionRespondElicitation
import uniffi.redstart_core.coreAttentionRespondPermission
import uniffi.redstart_core.coreFetchAttentionInbox
import uniffi.redstart_core.coreParseAttentionInbox

enum class AttentionKind(val wireValue: String) {
    PERMISSION("permission"),
    ELICITATION("elicitation"),
    INTERRUPTED_RUN("interrupted_run"),
    PARKED_WAIT("parked_wait"),
    UNREAD_TURN("unread_turn");

    companion object {
        fun fromWire(raw: String): AttentionKind = when (raw.trim().lowercase()) {
            "permission" -> PERMISSION
            "elicitation" -> ELICITATION
            "interrupted_run" -> INTERRUPTED_RUN
            "parked_wait" -> PARKED_WAIT
            else -> UNREAD_TURN
        }
    }
}

enum class AttentionActionOutcome {
    RESOLVED,
    ALREADY_RESOLVED,
    FAILED,
}

data class AttentionCountsUi(
    val total: Int = 0,
    val permissions: Int = 0,
    val elicitations: Int = 0,
    val interruptedRuns: Int = 0,
    val parkedWaits: Int = 0,
    val waitingHuman: Int = 0,
    val unreadTurns: Int = 0,
) {
    val blockingCount: Int get() = permissions + elicitations + interruptedRuns + waitingHuman
}

internal fun shouldOpenAttentionAllHostsByDefault(state: RedstartUiState): Boolean =
    state.attentionInbox.counts.total == 0 && state.fleet.inboxItems.any { !it.isSelf }

internal fun openTopBarAttentionInbox(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
) {
    val openAllHosts = shouldOpenAttentionAllHostsByDefault(state)
    vm.refreshAttentionInbox()
    if (openAllHosts) {
        vm.fleet.selectTab(FleetTab.INBOX)
    }
    modals.openAttention(allHosts = openAllHosts)
}

internal fun effectiveTopBarAttentionCounts(
    local: AttentionCountsUi,
    fleet: FleetUiState,
): AttentionCountsUi {
    val remote = fleet.inboxItems.filter { !it.isSelf }.distinctBy { it.compositeKey }
    if (remote.isEmpty()) return local
    var perms = local.permissions
    var elicits = local.elicitations
    var interrupted = local.interruptedRuns
    var parked = local.parkedWaits
    var waitingHuman = local.waitingHuman
    var unread = local.unreadTurns
    for (entry in remote) {
        when (entry.item.kind) {
            AttentionKind.PERMISSION -> perms += 1
            AttentionKind.ELICITATION -> elicits += 1
            AttentionKind.INTERRUPTED_RUN -> interrupted += 1
            AttentionKind.PARKED_WAIT -> {
                parked += 1
                if (entry.item.parkedWait?.waitKind == "human") waitingHuman += 1
            }
            AttentionKind.UNREAD_TURN -> unread += 1
        }
    }
    return AttentionCountsUi(
        total = local.total + remote.size,
        permissions = perms,
        elicitations = elicits,
        interruptedRuns = interrupted,
        parkedWaits = parked,
        waitingHuman = waitingHuman,
        unreadTurns = unread,
    )
}

data class AttentionPermissionOptionUi(
    val optionId: String,
    val name: String,
    val kind: String,
) {
    val isReject: Boolean
        get() {
            val k = kind.lowercase()
            return k.contains("reject") || k.contains("deny") || k.contains("cancel")
        }
}

data class AttentionPermissionUi(
    val requestIdJson: String,
    val title: String,
    val options: List<AttentionPermissionOptionUi>,
    val hasQuestions: Boolean,
)

data class AttentionElicitationUi(
    val requestIdJson: String,
    val elicitationId: String?,
    val mode: String,
    val message: String,
    val url: String?,
    val fieldsCount: Int,
    val requiredFieldsCount: Int,
) {
    val canQuickAccept: Boolean
        get() = mode != "form" || requiredFieldsCount == 0
}

data class AttentionInterruptedRunUi(
    val runId: String,
    val lastToolTitle: String?,
    val lastPlanStep: String?,
    val diffSummary: String?,
    val hasCheckpoint: Boolean,
    val checkpointRef: String?,
    val interruptReason: String?,
    val recoveryPolicy: String,
    val worktreePath: String?,
    val attemptCount: Int,
)

data class AttentionParkedWaitUi(
    val waitId: String,
    val runId: String,
    val waitKind: String,
    val title: String,
    val prompt: String,
    val inputKind: String?,
    val options: List<String>,
    val topic: String?,
    val wakeAtMs: Long?,
    val hibernated: Boolean,
)

data class AttentionItemUi(
    val id: String,
    val kind: AttentionKind,
    val priority: Int,
    val agentId: String,
    val agentLabel: String,
    val sessionId: String,
    val sessionTitle: String,
    val cwd: String?,
    val scheduleName: String?,
    val summary: String,
    val status: String?,
    val createdAtMs: Long,
    val permission: AttentionPermissionUi? = null,
    val elicitation: AttentionElicitationUi? = null,
    val interruptedRun: AttentionInterruptedRunUi? = null,
    val parkedWait: AttentionParkedWaitUi? = null,
) {
    val isBlocking: Boolean get() = priority <= 2
    val isError: Boolean
        get() = status.equals("error", ignoreCase = true) || status.equals("failed", ignoreCase = true)
}

data class AttentionInboxSnapshot(
    val counts: AttentionCountsUi = AttentionCountsUi(),
    val items: List<AttentionItemUi> = emptyList(),
    val hostId: String = "",
) {
    companion object {
        val EMPTY = AttentionInboxSnapshot()
    }
}

private fun CoreAttentionActionOutcome.toUi(): AttentionActionOutcome = when (this) {
    CoreAttentionActionOutcome.RESOLVED -> AttentionActionOutcome.RESOLVED
    CoreAttentionActionOutcome.ALREADY_RESOLVED -> AttentionActionOutcome.ALREADY_RESOLVED
    CoreAttentionActionOutcome.FAILED -> AttentionActionOutcome.FAILED
}

private fun CoreAttentionCounts.toUi(): AttentionCountsUi = AttentionCountsUi(
    total = total,
    permissions = permissions,
    elicitations = elicitations,
    interruptedRuns = interruptedRuns,
    parkedWaits = parkedWaits,
    waitingHuman = waitingHuman,
    unreadTurns = unreadTurns,
)

private fun CoreAttentionPermission.toUi(): AttentionPermissionUi = AttentionPermissionUi(
    requestIdJson = requestIdJson,
    title = title,
    options = options.map { AttentionPermissionOptionUi(it.optionId, it.name, it.kind) },
    hasQuestions = hasQuestions,
)

private fun CoreAttentionElicitation.toUi(): AttentionElicitationUi = AttentionElicitationUi(
    requestIdJson = requestIdJson,
    elicitationId = elicitationId,
    mode = mode,
    message = message,
    url = url,
    fieldsCount = fieldsCount,
    requiredFieldsCount = requiredFieldsCount,
)

private fun CoreAttentionInterruptedRun.toUi(): AttentionInterruptedRunUi = AttentionInterruptedRunUi(
    runId = runId,
    lastToolTitle = lastToolTitle,
    lastPlanStep = lastPlanStep,
    diffSummary = diffSummary,
    hasCheckpoint = hasCheckpoint,
    checkpointRef = checkpointRef,
    interruptReason = interruptReason,
    recoveryPolicy = recoveryPolicy,
    worktreePath = worktreePath,
    attemptCount = attemptCount,
)

private fun CoreAttentionParkedWait.toUi(): AttentionParkedWaitUi = AttentionParkedWaitUi(
    waitId = waitId,
    runId = runId,
    waitKind = waitKind,
    title = title,
    prompt = prompt,
    inputKind = inputKind,
    options = options,
    topic = topic,
    wakeAtMs = wakeAtMs,
    hibernated = hibernated,
)

internal fun CoreAttentionItem.toUi(): AttentionItemUi = AttentionItemUi(
    id = id,
    kind = AttentionKind.fromWire(kind),
    priority = priority,
    agentId = agentId,
    agentLabel = agentLabel,
    sessionId = sessionId,
    sessionTitle = sessionTitle,
    cwd = cwd,
    scheduleName = scheduleName,
    summary = summary,
    status = status,
    createdAtMs = createdAtMs,
    permission = permission?.toUi(),
    elicitation = elicitation?.toUi(),
    interruptedRun = interruptedRun?.toUi(),
    parkedWait = parkedWait?.toUi(),
)

internal fun CoreAttentionInbox.toUi(hostId: String = ""): AttentionInboxSnapshot = AttentionInboxSnapshot(
    counts = counts.toUi(),
    items = items.map(CoreAttentionItem::toUi),
    hostId = hostId,
)

internal fun ParkedWaitActionRequest.toCore(): CoreParkedWaitActionRequest =
    CoreParkedWaitActionRequest(
        action = action,
        approved = approved,
        text = text,
        selectedOption = selectedOption,
    )

/**
 * Thin UniFFI facade over `redstart-core`'s Needs Attention Inbox (`/api/attention*`) client.
 */
object AttentionInboxApi {
    fun fetchInbox(wsUrl: String, token: String?): AttentionInboxSnapshot? =
        coreFetchAttentionInbox(wsUrl, token)?.toUi()

    fun respondPermission(
        wsUrl: String,
        token: String?,
        agentId: String,
        sessionId: String,
        requestIdJson: String,
        optionId: String?,
        cancelled: Boolean,
    ): AttentionActionOutcome = coreAttentionRespondPermission(
        wsUrl = wsUrl,
        token = token,
        agentId = agentId,
        sessionId = sessionId,
        requestIdJson = requestIdJson,
        optionId = optionId,
        cancelled = cancelled,
    ).toUi()

    fun respondElicitation(
        wsUrl: String,
        token: String?,
        agentId: String,
        sessionId: String,
        requestIdJson: String,
        action: String,
    ): AttentionActionOutcome = coreAttentionRespondElicitation(
        wsUrl = wsUrl,
        token = token,
        agentId = agentId,
        sessionId = sessionId,
        requestIdJson = requestIdJson,
        action = action,
    ).toUi()

    fun markSessionRead(wsUrl: String, token: String?, sessionId: String): Boolean =
        coreAttentionMarkSessionRead(wsUrl, token, sessionId)

    fun markAllRead(wsUrl: String, token: String?): Boolean =
        coreAttentionMarkAllRead(wsUrl, token)

    fun resolveInterruptedRun(
        wsUrl: String,
        token: String?,
        runId: String,
        action: String,
    ): AttentionActionOutcome = coreAttentionResolveInterruptedRun(wsUrl, token, runId, action).toUi()

    fun resolveParkedWait(
        wsUrl: String,
        token: String?,
        waitId: String,
        request: ParkedWaitActionRequest,
    ): AttentionActionOutcome = coreAttentionResolveParkedWait(wsUrl, token, waitId, request.toCore()).toUi()

    fun parseInboxJson(obj: JSONObject): AttentionInboxSnapshot =
        coreParseAttentionInbox(obj.toString())?.toUi() ?: AttentionInboxSnapshot.EMPTY

    fun recomputeCounts(items: List<AttentionItemUi>): AttentionCountsUi {
        var permissions = 0
        var elicitations = 0
        var interrupted = 0
        var parked = 0
        var waitingHuman = 0
        var unread = 0
        for (item in items) {
            when (item.kind) {
                AttentionKind.PERMISSION -> permissions++
                AttentionKind.ELICITATION -> elicitations++
                AttentionKind.INTERRUPTED_RUN -> interrupted++
                AttentionKind.PARKED_WAIT -> {
                    parked++
                    if (item.priority <= 2) waitingHuman++
                }
                AttentionKind.UNREAD_TURN -> unread++
            }
        }
        return AttentionCountsUi(
            total = items.size,
            permissions = permissions,
            elicitations = elicitations,
            interruptedRuns = interrupted,
            parkedWaits = parked,
            waitingHuman = waitingHuman,
            unreadTurns = unread,
        )
    }

    fun pickStripItem(items: List<AttentionItemUi>, activeSessionId: String?): AttentionItemUi? {
        if (items.isEmpty()) return null
        val active = activeSessionId?.trim().orEmpty()
        if (active.isNotEmpty()) {
            items.firstOrNull { it.sessionId != active }?.let { return it }
        }
        return items.firstOrNull()
    }
}
