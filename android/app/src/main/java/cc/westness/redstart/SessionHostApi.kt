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
)

data class SessionSnapshotUi(
    val sessionId: String,
    val loadedFromAgent: Boolean,
    val shortCircuited: Boolean,
    val replaySeq: Long,
    val items: List<TimelineItem>,
    val plan: List<PlanStep>,
    val configOptions: List<ConfigOptionInfo>,
    val availableCommands: List<SlashCommandInfo> = emptyList(),
    val activeTurn: ActiveTurnUi?,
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
            "/api/sessions/${enc(sessionId)}/open",
            body,
            OPEN_READ_TIMEOUT_MS,
        ) ?: return null
        return parseSnapshotJson(obj, sessionId)
    }

    fun parseCatalogJson(obj: JSONObject): SessionCatalogUi {
        val agentId = obj.optCleanString("agent_id").orEmpty()
        val pinned = HashSet<String>()
        val archived = HashSet<String>()
        val turns = LinkedHashMap<String, ActiveTurnUi>()
        val sessions = parseCatalogSessions(obj.optJSONArray("sessions"), pinned, archived, turns)
        collectActiveTurns(obj.optJSONArray("active_turns"), turns)
        return SessionCatalogUi(
            agentId = agentId,
            sessions = sessions,
            pinnedIds = pinned,
            archivedIds = archived,
            activeTurns = turns,
        )
    }

    private fun parseCatalogSessions(
        arr: JSONArray?,
        pinned: MutableSet<String>,
        archived: MutableSet<String>,
        turns: MutableMap<String, ActiveTurnUi>,
    ): List<SessionInfo> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val row = arr.optJSONObject(i) ?: continue
                val sid = row.optCleanString("session_id") ?: continue
                if (row.optBoolean("pinned", false)) pinned.add(sid)
                if (row.optBoolean("archived", false)) archived.add(sid)
                row.optJSONObject("active_turn")?.let { t -> parseActiveTurn(t, sid)?.let { turns[sid] = it } }
                add(SessionInfo(id = sid, title = row.optCleanString("title"), cwd = row.optCleanString("cwd")))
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
        val items = parseSnapshotItems(obj.optJSONArray("items"))
        val plan = parsePlanSteps(obj.optJSONArray("plan"))
        val configOptions = parseConfigOptions(obj.optJSONArray("config_options"))
        val availableCommands = parseSlashCommands(obj.optJSONArray("available_commands"))
        val activeTurn = obj.optJSONObject("active_turn")?.let { parseActiveTurn(it, sessionId) }
        return SessionSnapshotUi(
            sessionId = sessionId,
            loadedFromAgent = obj.optBoolean("loaded_from_agent", false),
            shortCircuited = obj.optBoolean("short_circuited", false),
            replaySeq = obj.optLong("replay_seq", 0L),
            items = items,
            plan = plan,
            configOptions = configOptions,
            availableCommands = availableCommands,
            activeTurn = activeTurn,
        )
    }

    private fun parseSlashCommands(arr: JSONArray?): List<SlashCommandInfo> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val row = arr.optJSONObject(i) ?: continue
                val raw = row.optCleanString("name") ?: continue
                val name = if (raw.startsWith("/")) raw else "/$raw"
                add(SlashCommandInfo(name = name, description = row.optString("description", "")))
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
    )

    fun applySnapshotToState(
        current: RedstartUiState,
        snapshot: SessionSnapshotUi,
        liveDeltas: List<TimelineItem>,
        livePlan: List<PlanStep>,
    ): RedstartUiState {
        val items = if (liveDeltas.isNotEmpty()) {
            SessionHistoryReconciler.reconcile(snapshot.items, null, liveDeltas)
        } else {
            snapshot.items
        }
        return current.copy(
            items = items,
            isLoadingSession = false,
            planSteps = if (livePlan.isNotEmpty()) livePlan else snapshot.plan,
            configOptions = snapshot.configOptions.ifEmpty { current.configOptions },
            slashCommands = snapshot.availableCommands.ifEmpty { current.slashCommands },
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
                    "user" -> add(TimelineItem.Chat(id = id, sender = "You", body = row.optString("body", "")))
                    "agent" -> add(
                        TimelineItem.Chat(
                            id = id,
                            sender = "Agent",
                            body = row.optString("body", ""),
                            thought = row.optString("thought", ""),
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
            currentValue = opt.optCleanString("currentValue") ?: opt.optString("currentValue", ""),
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
