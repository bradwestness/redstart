package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.CoreActiveTurn
import uniffi.redstart_core.CoreContextUsage
import uniffi.redstart_core.CoreSessionCatalog
import uniffi.redstart_core.CoreSessionSnapshot
import uniffi.redstart_core.CoreSnapshotItem
import uniffi.redstart_core.McpServerConfig
import uniffi.redstart_core.PlanStep
import uniffi.redstart_core.SessionInfo
import uniffi.redstart_core.SlashCommandInfo
import uniffi.redstart_core.coreFetchSessionCatalog
import uniffi.redstart_core.coreFetchSessionSnapshot
import uniffi.redstart_core.coreOpenSession
import uniffi.redstart_core.coreParseContextUsage
import uniffi.redstart_core.coreParseSessionCatalog
import uniffi.redstart_core.coreParseSessionSnapshot
import uniffi.redstart_core.coreSanitizeSessionTitle

data class SessionCatalogUi(
    val agentId: String,
    val sessions: List<SessionInfo>,
    val pinnedIds: Set<String>,
    val archivedIds: Set<String>,
    val activeTurns: Map<String, ActiveTurnUi>,
    val sessionMeta: Map<String, SessionCatalogMetaUi> = emptyMap(),
    val catalogRev: Long = 0L,
)

data class SessionSnapshotUi(
    val sessionId: String,
    val cwd: String? = null,
    val loadedFromAgent: Boolean,
    val shortCircuited: Boolean,
    val replaySeq: Long,
    val items: List<TimelineItem>,
    val plan: List<PlanStep>,
    val configOptions: List<ConfigOptionInfo>,
    val availableCommands: List<SlashCommandInfo> = emptyList(),
    val activeTurn: ActiveTurnUi?,
    val usage: SessionUsageUi? = null,
    val catalogRev: Long = 0L,
)

private fun CoreActiveTurn.toUiTurn(): ActiveTurnUi = ActiveTurnUi(
    agentId = agentId,
    sessionId = sessionId,
    label = label,
    startedAt = startedAt,
)

private fun CoreContextUsage.toUiUsage(): SessionUsageUi = SessionUsageUi(
    usedTokens = usedTokens,
    maxTokens = maxTokens,
    inputTokens = inputTokens,
    outputTokens = outputTokens,
    thoughtTokens = thoughtTokens,
    cachedReadTokens = cachedReadTokens,
    cachedWriteTokens = cachedWriteTokens,
    costAmount = costAmount,
    costCurrency = costCurrency,
    rateLimitLabel = rateLimitLabel,
    rateLimitStatus = rateLimitStatus,
    rateLimitUtilization = rateLimitUtilization,
    rateLimitResetsAt = rateLimitResetsAt,
)

private fun CoreSessionCatalog.toUi(): SessionCatalogUi {
    val pinned = HashSet<String>()
    val archived = HashSet<String>()
    val turns = LinkedHashMap<String, ActiveTurnUi>()
    val meta = LinkedHashMap<String, SessionCatalogMetaUi>()
    val list = sessions.map { entry ->
        if (entry.pinned) pinned.add(entry.id)
        if (entry.archived) archived.add(entry.id)
        entry.activeTurn?.let { turns[entry.id] = it.toUiTurn() }
        meta[entry.id] = SessionCatalogMetaUi(
            updatedAt = entry.updatedAt,
            sessionRole = entry.sessionRole,
            parentSessionId = entry.parentSessionId,
            liveState = entry.liveState,
            messageCount = entry.messageCount,
            revisionCount = entry.revisionCount,
        )
        SessionInfo(id = entry.id, title = entry.title, cwd = entry.cwd)
    }
    activeTurns.forEach { t -> turns[t.sessionId] = t.toUiTurn() }
    return SessionCatalogUi(
        agentId = agentId,
        sessions = list,
        pinnedIds = pinned,
        archivedIds = archived,
        activeTurns = turns,
        sessionMeta = meta,
        catalogRev = catalogRev.coerceAtMost(Long.MAX_VALUE.toULong()).toLong(),
    )
}

private fun CoreSnapshotItem.toTimelineItem(): TimelineItem? = when (kind) {
    "user" -> {
        val atts = attachmentsJson?.let { runCatching { JSONArray(it) }.getOrNull() }
            ?.let(UserAttachments::parseJsonArray)
            .orEmpty()
            .ifEmpty { UserAttachments.parseRawJson(rawJson) }
            .ifEmpty { UserAttachments.inferLegacyFromBody(body) }
        TimelineItem.Chat(
            id = id,
            sender = "You",
            body = body,
            imageCount = atts.count { it.kind == "image" },
            attachments = atts,
        )
    }
    "agent" -> TimelineItem.Chat(id = id, sender = "Agent", body = body, thought = thought)
    "tool" -> TimelineItem.Tool(
        id = id,
        toolCallId = toolCallId ?: id,
        title = title ?: "Tool call",
        kind = toolKind,
        status = status ?: "completed",
        detail = detail,
    )
    else -> null
}

private fun CoreSessionSnapshot.toUi(): SessionSnapshotUi {
    val baseItems = items.mapNotNull(CoreSnapshotItem::toTimelineItem)
    val pendingInteractive = buildList<TimelineItem> {
        pendingPermissionsJson.forEach { raw ->
            runCatching { JSONObject(raw) }.getOrNull()
                ?.let(ElicitationReplyHelper::parsePendingPermissionJson)
                ?.let(::add)
        }
        pendingElicitationsJson.forEach { raw ->
            runCatching { JSONObject(raw) }.getOrNull()
                ?.let(ElicitationReplyHelper::parsePendingElicitationJson)
                ?.let(::add)
        }
    }
    val mergedItems = if (pendingInteractive.isEmpty()) {
        baseItems
    } else {
        SessionHostApi.appendLiveDeltas(baseItems, pendingInteractive)
    }
    return SessionSnapshotUi(
        sessionId = sessionId,
        cwd = cwd,
        loadedFromAgent = loadedFromAgent,
        shortCircuited = shortCircuited,
        replaySeq = replaySeq,
        items = mergedItems,
        plan = plan,
        configOptions = configOptions,
        availableCommands = availableCommands,
        activeTurn = activeTurn?.toUiTurn(),
        usage = usage?.toUiUsage(),
        catalogRev = catalogRev.coerceAtMost(Long.MAX_VALUE.toULong()).toLong(),
    )
}

/**
 * Thin UniFFI facade over `redstart-core`'s host-owned session catalog (`GET /api/sessions`) and
 * reconciled session open/snapshot (`POST /api/sessions/{id}/open`) clients.
 */
object SessionHostApi {
    fun fetchCatalog(wsUrl: String, token: String?, agentId: String?): SessionCatalogUi? =
        coreFetchSessionCatalog(wsUrl, token, agentId)?.toUi()

    fun openSession(
        wsUrl: String,
        token: String?,
        sessionId: String,
        agentId: String?,
        cwd: String,
        mcpServers: List<McpServerConfig>,
    ): SessionSnapshotUi? =
        coreOpenSession(wsUrl, token, sessionId, agentId, cwd, mcpServers)?.toUi()

    fun fetchSnapshot(
        wsUrl: String,
        token: String?,
        sessionId: String,
        agentId: String?,
    ): SessionSnapshotUi? =
        coreFetchSessionSnapshot(wsUrl, token, sessionId, agentId)?.toUi()

    fun parseCatalogJson(obj: JSONObject): SessionCatalogUi =
        coreParseSessionCatalog(obj.toString())?.toUi()
            ?: SessionCatalogUi("", emptyList(), emptySet(), emptySet(), emptyMap())

    fun sanitizeSessionTitle(raw: String?): String? = coreSanitizeSessionTitle(raw)

    fun parseSnapshotJson(obj: JSONObject, fallbackSessionId: String): SessionSnapshotUi =
        coreParseSessionSnapshot(obj.toString(), fallbackSessionId)?.toUi()
            ?: SessionSnapshotUi(
                sessionId = fallbackSessionId,
                loadedFromAgent = false,
                shortCircuited = false,
                replaySeq = 0L,
                items = emptyList(),
                plan = emptyList(),
                configOptions = emptyList(),
                activeTurn = null,
            )

    internal fun parseSnapshotUsage(u: JSONObject): SessionUsageUi? =
        coreParseContextUsage(u.toString())?.toUiUsage()

    fun applyCatalogToState(
        current: RedstartUiState,
        catalog: SessionCatalogUi,
        mergedSessions: List<SessionInfo>,
    ): RedstartUiState {
        val activeSid = current.sessionId
        val mergedMeta = if (
            !activeSid.isNullOrBlank() &&
            activeSid !in catalog.sessionMeta &&
            mergedSessions.any { it.id == activeSid }
        ) {
            val prevMeta = current.sessionCatalogMeta[activeSid]
            val fallback = SessionCatalogMetaUi(
                updatedAt = prevMeta?.updatedAt?.takeIf { it > 0L } ?: (System.currentTimeMillis() / 1000L),
                liveState = prevMeta?.liveState ?: if (current.isConnected) "live_local" else null,
            )
            catalog.sessionMeta + (activeSid to fallback)
        } else {
            catalog.sessionMeta
        }
        return current.copy(
            sessions = mergedSessions,
            pinnedSessionIds = catalog.pinnedIds,
            archivedSessionIds = catalog.archivedIds,
            activeTurns = catalog.activeTurns,
            sessionCatalogMeta = mergedMeta,
        )
    }

    fun appendLiveDeltas(
        base: List<TimelineItem>,
        deltas: List<TimelineItem>,
    ): List<TimelineItem> {
        if (deltas.isEmpty()) return base
        val out = base.toMutableList()
        var activeTurnOutIdx: Int? = null
        for (di in deltas.indices) {
            val d = deltas[di]
            if (d is TimelineItem.Chat) {
                activeTurnOutIdx = UserAttachmentsReconcile.mergeLiveDeltaChat(out, deltas, di, d, activeTurnOutIdx)
            } else {
                mergeLiveNonChatDelta(out, d)
            }
        }
        return out
    }

    private fun mergeLiveNonChatDelta(out: MutableList<TimelineItem>, d: TimelineItem) {
        when (d) {
            is TimelineItem.Tool -> mergeLiveTool(out, d)
            is TimelineItem.Subagent -> mergeLiveSubagent(out, d)
            is TimelineItem.Permission -> mergeLivePermission(out, d)
            is TimelineItem.Elicitation -> mergeLiveElicitation(out, d)
            is TimelineItem.SystemDivider -> out.add(d)
            is TimelineItem.SharedMedia -> if (!hasSharedOrEmbeddedMedia(out, d.cwd, d.path)) out.add(d)
            is TimelineItem.Chat -> Unit
        }
    }

    private fun mergeLiveTool(out: MutableList<TimelineItem>, d: TimelineItem.Tool) {
        if (out.any { it is TimelineItem.Subagent && it.subagentId == d.toolCallId }) return
        val idx = out.indexOfFirst { it is TimelineItem.Tool && it.toolCallId == d.toolCallId }
        if (idx < 0) {
            out.add(d)
            return
        }
        val cur = out[idx] as TimelineItem.Tool
        out[idx] = cur.copy(
            title = d.title.ifBlank { cur.title },
            kind = d.kind ?: cur.kind,
            status = d.status.ifBlank { cur.status },
            detail = d.detail ?: cur.detail,
        )
    }

    private fun mergeLiveSubagent(out: MutableList<TimelineItem>, d: TimelineItem.Subagent) {
        val idx = out.indexOfFirst { it is TimelineItem.Subagent && it.subagentId == d.subagentId }
        if (idx >= 0) {
            out[idx] = d
            return
        }
        val toolIdx = out.indexOfFirst { it is TimelineItem.Tool && it.toolCallId == d.subagentId }
        if (toolIdx >= 0) out[toolIdx] = d else out.add(d)
    }

    private fun mergeLivePermission(out: MutableList<TimelineItem>, d: TimelineItem.Permission) {
        val idx = out.indexOfFirst { it is TimelineItem.Permission && it.rawRequestIdJson == d.rawRequestIdJson }
        if (idx >= 0) {
            val existing = out[idx] as TimelineItem.Permission
            out[idx] = d.copy(
                id = existing.id,
                resolvedLabel = d.resolvedLabel ?: existing.resolvedLabel,
            )
        } else {
            out.add(d)
        }
    }

    private fun mergeLiveElicitation(out: MutableList<TimelineItem>, d: TimelineItem.Elicitation) {
        val idx = out.indexOfFirst { it is TimelineItem.Elicitation && it.requestIdJson == d.requestIdJson }
        if (idx >= 0) {
            val existing = out[idx] as TimelineItem.Elicitation
            out[idx] = d.copy(
                id = existing.id,
                resolvedLabel = d.resolvedLabel ?: existing.resolvedLabel,
            )
        } else {
            out.add(d)
        }
    }

    fun applySnapshotToState(
        current: RedstartUiState,
        snapshot: SessionSnapshotUi,
        liveDeltas: List<TimelineItem>,
        livePlan: List<PlanStep>,
    ): RedstartUiState {
        if (current.sessionId != snapshot.sessionId) return current
        val items = appendLiveDeltas(snapshot.items, liveDeltas)
        val nextUsage = current.sessionUsage ?: snapshot.usage
        val nextCwd = snapshot.cwd?.takeIf { it.isNotBlank() } ?: current.cwd
        return current.copy(
            cwd = nextCwd,
            workspaceDiagnostics = if (nextCwd != current.cwd) null else current.workspaceDiagnostics,
            items = items,
            isLoadingSession = false,
            planSteps = if (livePlan.isNotEmpty()) livePlan else snapshot.plan,
            configOptions = snapshot.configOptions.ifEmpty { current.configOptions },
            slashCommands = snapshot.availableCommands.ifEmpty { current.slashCommands },
            usedTokens = nextUsage?.usedTokens ?: current.usedTokens,
            maxTokens = nextUsage?.maxTokens ?: current.maxTokens,
            sessionCostAmount = nextUsage?.costAmount ?: current.sessionCostAmount,
            sessionCostCurrency = nextUsage?.costCurrency ?: current.sessionCostCurrency,
            sessionUsage = nextUsage,
            isGenerating = snapshot.activeTurn != null,
            activityLabel = snapshot.activeTurn?.label,
            sessionRenderRevision = current.sessionRenderRevision + 1,
        )
    }
}
