package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject
import uniffi.redstart_core.ConfigOptionChoice
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.McpServerConfig
import uniffi.redstart_core.PlanStep
import uniffi.redstart_core.SessionInfo
import uniffi.redstart_core.SlashCommandInfo
import java.net.URLEncoder

data class SessionCatalogUi(
    val agentId: String,
    val sessions: List<SessionInfo>,
    val pinnedIds: Set<String>,
    val archivedIds: Set<String>,
    val activeTurns: Map<String, ActiveTurnUi>,
    val sessionMeta: Map<String, SessionCatalogMetaUi> = emptyMap(),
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
)

/**
 * Thin Android client for Redstart's host-owned session catalog (`GET /api/sessions`) and
 * reconciled session open/snapshot (`POST /api/sessions/{id}/open`) endpoints.
 */
object SessionHostApi {
    private const val CATALOG_READ_TIMEOUT_MS = 12_000
    private const val OPEN_READ_TIMEOUT_MS = 25_000

    private fun enc(value: String): String = URLEncoder.encode(value, "UTF-8")

    private fun JSONObject.optCleanString(key: String): String? =
        if (isNull(key)) null else optString(key).takeIf { it.isNotBlank() }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    fun fetchCatalog(wsUrl: String, token: String?, agentId: String?): SessionCatalogUi? {
        if (wsUrl.isBlank()) return null
        val query = agentId?.trim()?.takeIf { it.isNotEmpty() }?.let { "agent=${enc(it)}" }.orEmpty()
        val obj = WorkspaceClient.getJson(wsUrl, token, "/api/sessions", query, CATALOG_READ_TIMEOUT_MS)
            ?: return null
        return parseCatalogJson(obj)
    }

    fun openSession(
        wsUrl: String,
        token: String?,
        sessionId: String,
        agentId: String?,
        cwd: String,
        mcpServers: List<McpServerConfig>,
    ): SessionSnapshotUi? {
        if (wsUrl.isBlank() || sessionId.isBlank()) return null
        val mcpArr = JSONArray()
        for (srv in mcpServers) {
            mcpArr.put(
                JSONObject().apply {
                    put("type", "http")
                    put("name", srv.name)
                    put("url", srv.url)
                    put("headers", JSONArray())
                },
            )
        }
        val body = JSONObject().apply {
            agentId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("agent_id", it) }
            put("cwd", cwd)
            put("mcp_servers", mcpArr)
        }.toString()
        val obj = WorkspaceClient.postJson(
            wsUrl,
            token,
            "/api/sessions/${ServerUrlResolver.encodePathSegment(sessionId)}/open",
            body,
            OPEN_READ_TIMEOUT_MS,
        ) ?: return null
        return parseSnapshotJson(obj, sessionId)
    }

    fun fetchSnapshot(
        wsUrl: String,
        token: String?,
        sessionId: String,
        agentId: String?,
    ): SessionSnapshotUi? {
        if (wsUrl.isBlank() || sessionId.isBlank()) return null
        val query = agentId?.trim()?.takeIf { it.isNotEmpty() }?.let { "agent=${enc(it)}" }.orEmpty()
        val obj = WorkspaceClient.getJson(
            wsUrl,
            token,
            "/api/sessions/${ServerUrlResolver.encodePathSegment(sessionId)}/snapshot",
            query,
            CATALOG_READ_TIMEOUT_MS,
        ) ?: return null
        return parseSnapshotJson(obj, sessionId)
    }

    fun parseCatalogJson(obj: JSONObject): SessionCatalogUi {
        val agentId = obj.optCleanString("agent_id").orEmpty()
        val pinned = HashSet<String>()
        val archived = HashSet<String>()
        val turns = LinkedHashMap<String, ActiveTurnUi>()
        val meta = LinkedHashMap<String, SessionCatalogMetaUi>()
        val sessions = parseCatalogSessions(obj.optJSONArray("sessions"), pinned, archived, turns, meta)
        collectActiveTurns(obj.optJSONArray("active_turns"), turns)
        return SessionCatalogUi(
            agentId = agentId, sessions = sessions, pinnedIds = pinned,
            archivedIds = archived, activeTurns = turns, sessionMeta = meta,
        )
    }

    fun sanitizeSessionTitle(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty() || !isPrivateUseCodePoint(trimmed.codePointAt(0))) {
            return trimmed.ifEmpty { null }
        }
        var idx = 0
        while (idx < trimmed.length) {
            val cp = trimmed.codePointAt(idx)
            val skip = isPrivateUseCodePoint(cp) || cp in 0xFE00..0xFE0F || cp == 0x200D || Character.isWhitespace(cp)
            if (!skip) break
            idx += Character.charCount(cp)
        }
        return trimmed.substring(idx).trim().ifEmpty { trimmed }
    }

    private fun isPrivateUseCodePoint(cp: Int): Boolean =
        cp in 0xE000..0xF8FF || cp in 0xF0000..0xFFFFD || cp in 0x100000..0x10FFFD

    private fun parseCatalogSessions(
        arr: JSONArray?,
        pinned: MutableSet<String>,
        archived: MutableSet<String>,
        turns: MutableMap<String, ActiveTurnUi>,
        meta: MutableMap<String, SessionCatalogMetaUi>,
    ): List<SessionInfo> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val row = arr.optJSONObject(i) ?: continue
                val sid = row.optCleanString("session_id") ?: continue
                if (row.optBoolean("pinned", false)) pinned.add(sid)
                if (row.optBoolean("archived", false)) archived.add(sid)
                row.optJSONObject("active_turn")?.let { t -> parseActiveTurn(t, sid)?.let { turns[sid] = it } }
                meta[sid] = parseSessionCatalogMeta(row)
                val title = sanitizeSessionTitle(row.optCleanString("title"))
                add(SessionInfo(id = sid, title = title, cwd = row.optCleanString("cwd")))
            }
        }
    }

    private fun collectActiveTurns(arr: JSONArray?, out: MutableMap<String, ActiveTurnUi>) {
        if (arr == null) return
        for (i in 0 until arr.length()) {
            val t = arr.optJSONObject(i) ?: continue
            val sid = t.optCleanString("session_id") ?: continue
            parseActiveTurn(t, sid)?.let { out[sid] = it }
        }
    }

    fun parseSnapshotJson(obj: JSONObject, fallbackSessionId: String): SessionSnapshotUi {
        val sessionId = obj.optCleanString("session_id") ?: fallbackSessionId
        val baseItems = parseSnapshotItems(obj.optJSONArray("items"))
        val pendingInteractive = parsePendingInteractiveItems(obj)
        val items = if (pendingInteractive.isEmpty()) baseItems else appendLiveDeltas(baseItems, pendingInteractive)
        val plan = parsePlanSteps(obj.optJSONArray("plan"))
        val configOptions = parseConfigOptions(obj.optJSONArray("config_options"))
        val availableCommands = parseSlashCommands(obj.optJSONArray("available_commands"))
        val activeTurn = obj.optJSONObject("active_turn")?.let { parseActiveTurn(it, sessionId) }
        val usage = obj.optJSONObject("usage")?.let(::parseSnapshotUsage)
        return SessionSnapshotUi(
            sessionId = sessionId,
            cwd = obj.optCleanString("cwd"),
            loadedFromAgent = obj.optBoolean("loaded_from_agent", false),
            shortCircuited = obj.optBoolean("short_circuited", false),
            replaySeq = obj.optLong("replay_seq", 0L),
            items = items,
            plan = plan,
            configOptions = configOptions,
            availableCommands = availableCommands,
            activeTurn = activeTurn,
            usage = usage,
        )
    }

    private fun parsePendingInteractiveItems(obj: JSONObject): List<TimelineItem> = buildList {
        val perms = obj.optJSONArray("pending_permissions")
        if (perms != null) {
            for (i in 0 until perms.length()) {
                perms.optJSONObject(i)?.let(ElicitationReplyHelper::parsePendingPermissionJson)?.let(::add)
            }
        }
        val elicits = obj.optJSONArray("pending_elicitations")
        if (elicits != null) {
            for (i in 0 until elicits.length()) {
                elicits.optJSONObject(i)?.let(ElicitationReplyHelper::parsePendingElicitationJson)?.let(::add)
            }
        }
    }

    private fun JSONObject.firstULong(vararg keys: String): ULong? {
        for (key in keys) {
            if (has(key) && !isNull(key)) {
                val v = optLong(key, -1L)
                if (v >= 0L) return v.toULong()
            }
        }
        return null
    }

    private fun JSONObject.firstDouble(vararg keys: String): Double? {
        for (key in keys) {
            if (has(key) && !isNull(key)) {
                val v = optDouble(key)
                if (v.isFinite()) return v
            }
        }
        return null
    }

    private fun JSONObject.firstCleanString(vararg keys: String): String? {
        for (key in keys) {
            optCleanString(key)?.let { return it }
        }
        return null
    }

    private fun parseSnapshotUsage(u: JSONObject): SessionUsageUi? {
        val parsed = SessionUsageUi(
            usedTokens = u.firstULong("used_tokens", "usedTokens", "used"),
            maxTokens = u.firstULong("max_tokens", "maxTokens", "size"),
            inputTokens = u.firstULong("input_tokens", "inputTokens"),
            outputTokens = u.firstULong("output_tokens", "outputTokens"),
            thoughtTokens = u.firstULong("thought_tokens", "thoughtTokens"),
            cachedReadTokens = u.firstULong("cached_read_tokens", "cachedReadTokens"),
            cachedWriteTokens = u.firstULong("cached_write_tokens", "cachedWriteTokens"),
            costAmount = u.firstDouble("cost_amount", "costAmount"),
            costCurrency = u.firstCleanString("cost_currency", "costCurrency"),
            rateLimitLabel = u.firstCleanString("rate_limit_label", "rateLimitLabel"),
            rateLimitStatus = u.firstCleanString("rate_limit_status", "rateLimitStatus"),
            rateLimitUtilization = u.firstDouble("rate_limit_utilization", "rateLimitUtilization"),
            rateLimitResetsAt = u.firstCleanString("rate_limit_resets_at", "rateLimitResetsAt"),
        )
        return parsed.takeIf { it.usedTokens != null || it.rateLimitUtilization != null || it.rateLimitStatus != null }
    }

    private fun parseSlashCommands(arr: JSONArray?): List<SlashCommandInfo> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val row = arr.optJSONObject(i) ?: continue
                val raw = row.optCleanString("name") ?: continue
                val name = if (raw.startsWith("/")) raw else "/$raw"
                add(SlashCommandInfo(name = name, description = row.optNonNullString("description")))
            }
        }
    }

    fun applyCatalogToState(
        current: RedstartUiState,
        catalog: SessionCatalogUi,
        mergedSessions: List<SessionInfo>,
    ): RedstartUiState = current.copy(
        sessions = mergedSessions,
        pinnedSessionIds = catalog.pinnedIds,
        archivedSessionIds = catalog.archivedIds,
        activeTurns = catalog.activeTurns,
        sessionCatalogMeta = catalog.sessionMeta,
    )

    fun appendLiveDeltas(
        base: List<TimelineItem>,
        deltas: List<TimelineItem>,
    ): List<TimelineItem> {
        if (deltas.isEmpty()) return base
        val out = base.toMutableList()
        deltas.forEach { mergeLiveDelta(out, it) }
        return out
    }

    private fun mergeLiveDelta(out: MutableList<TimelineItem>, d: TimelineItem) {
        when (d) {
            is TimelineItem.Tool -> mergeLiveTool(out, d)
            is TimelineItem.Subagent -> mergeLiveSubagent(out, d)
            is TimelineItem.Permission -> mergeLivePermission(out, d)
            is TimelineItem.Elicitation -> mergeLiveElicitation(out, d)
            is TimelineItem.Chat -> mergeLiveChat(out, d)
            is TimelineItem.SystemDivider -> out.add(d)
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
        val idx = out.indexOfFirst { it is TimelineItem.Permission && it.requestId == d.requestId }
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

    private fun mergeLiveChat(out: MutableList<TimelineItem>, d: TimelineItem.Chat) {
        val last = out.lastOrNull() as? TimelineItem.Chat
        if (d.sender == "You") {
            if (last?.sender != "You" || last.body.trim() != d.body.trim()) out.add(d)
            return
        }
        if (last?.sender == d.sender) {
            val mergedBody = if (d.body.isNotEmpty() && !last.body.endsWith(d.body)) last.body + d.body else last.body
            val mergedThought = if (d.thought.isNotEmpty() && !last.thought.endsWith(d.thought)) last.thought + d.thought else last.thought
            out[out.lastIndex] = last.copy(body = mergedBody, thought = mergedThought)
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
        return current.copy(
            cwd = snapshot.cwd?.takeIf { it.isNotBlank() } ?: current.cwd,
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

    private fun parseActiveTurn(obj: JSONObject, fallbackSid: String): ActiveTurnUi? {
        val sid = obj.optCleanString("session_id") ?: fallbackSid
        if (sid.isBlank()) return null
        return ActiveTurnUi(
            agentId = obj.optCleanString("agent_id").orEmpty(),
            sessionId = sid,
            label = obj.optCleanString("label") ?: "Working…",
            startedAt = obj.optLong("started_at", 0L),
        )
    }

    private fun parseSnapshotItems(arr: JSONArray?): List<TimelineItem> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val row = arr.optJSONObject(i) ?: continue
                val kind = row.optCleanString("kind") ?: continue
                val id = row.optCleanString("id") ?: "snap-$kind-$i"
                when (kind) {
                    "user" -> add(TimelineItem.Chat(id = id, sender = "You", body = row.optNonNullString("body")))
                    "agent" -> add(
                        TimelineItem.Chat(
                            id = id,
                            sender = "Agent",
                            body = row.optNonNullString("body"),
                            thought = row.optNonNullString("thought"),
                        ),
                    )
                    "tool" -> {
                        val tcid = row.optCleanString("tool_call_id") ?: id
                        val detail = row.optCleanString("detail") ?: row.optCleanString("body")
                        add(
                            TimelineItem.Tool(
                                id = id,
                                toolCallId = tcid,
                                title = row.optCleanString("title") ?: "Tool call",
                                kind = row.optCleanString("tool_kind"),
                                status = row.optCleanString("status") ?: "completed",
                                detail = detail,
                            ),
                        )
                    }
                }
            }
        }
    }

    private fun parsePlanSteps(arr: JSONArray?): List<PlanStep> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val entry = arr.optJSONObject(i) ?: continue
                val content = entry.optCleanString("content") ?: entry.optCleanString("title") ?: continue
                val status = entry.optCleanString("status") ?: "pending"
                add(PlanStep(content = content, status = status))
            }
        }
    }

    private fun parseConfigOptions(arr: JSONArray?): List<ConfigOptionInfo> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                arr.optJSONObject(i)?.let(::parseConfigOption)?.let(::add)
            }
        }
    }

    private fun parseConfigOption(opt: JSONObject): ConfigOptionInfo? {
        val id = opt.optCleanString("id") ?: opt.optCleanString("configId") ?: return null
        val choices = parseConfigChoices(opt.optJSONArray("options"))
        if (choices.isEmpty()) return null
        return ConfigOptionInfo(
            id = id,
            name = opt.optCleanString("name") ?: id,
            category = opt.optCleanString("category"),
            currentValue = opt.optNonNullString("currentValue"),
            options = choices,
        )
    }

    private fun parseConfigChoices(arr: JSONArray?): List<ConfigOptionChoice> {
        if (arr == null) return emptyList()
        return buildList {
            for (j in 0 until arr.length()) {
                val ch = arr.optJSONObject(j) ?: continue
                val value = ch.optCleanString("value") ?: continue
                add(
                    ConfigOptionChoice(
                        value = value,
                        name = ch.optCleanString("name") ?: value,
                        description = ch.optCleanString("description"),
                    ),
                )
            }
        }
    }
}
