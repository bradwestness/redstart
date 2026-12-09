package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.nio.charset.StandardCharsets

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

/**
 * Pure JSON parser & HTTP client for the cross-agent Needs Attention Inbox endpoints
 * (`/api/attention*`).
 */
object AttentionInboxApi {
    private const val MAX_ITEMS = 64
    private const val MAX_ACTION_RESPONSE_BYTES = 16 * 1024
    private const val CONNECT_TIMEOUT_MS = 3500
    private const val READ_TIMEOUT_MS = 4500

    fun fetchInbox(wsUrl: String, token: String?): AttentionInboxSnapshot? {
        val obj = WorkspaceClient.getJson(wsUrl, token, "/api/attention", "") ?: return null
        return parseInboxJson(obj)
    }

    fun respondPermission(
        wsUrl: String,
        token: String?,
        agentId: String,
        sessionId: String,
        requestIdJson: String,
        optionId: String?,
        cancelled: Boolean,
    ): AttentionActionOutcome {
        val body = JSONObject().apply {
            put("agent_id", agentId)
            put("session_id", sessionId)
            put("request_id_json", requestIdJson)
            if (optionId != null && !cancelled) put("option_id", optionId)
            put("cancelled", cancelled)
        }
        return postActionOutcome(wsUrl, token, "/api/attention/permission", body.toString())
    }

    fun respondElicitation(
        wsUrl: String,
        token: String?,
        agentId: String,
        sessionId: String,
        requestIdJson: String,
        action: String,
    ): AttentionActionOutcome {
        val body = JSONObject().apply {
            put("agent_id", agentId)
            put("session_id", sessionId)
            put("request_id_json", requestIdJson)
            put("action", action)
        }
        return postActionOutcome(wsUrl, token, "/api/attention/elicitation", body.toString())
    }

    fun markSessionRead(wsUrl: String, token: String?, sessionId: String): Boolean {
        val encoded = ServerUrlResolver.encodePathSegment(sessionId)
        return postActionOutcome(wsUrl, token, "/api/attention/$encoded/read", "{}") ==
            AttentionActionOutcome.RESOLVED
    }

    fun markAllRead(wsUrl: String, token: String?): Boolean =
        postActionOutcome(wsUrl, token, "/api/attention/mark-all-read", "{}") ==
            AttentionActionOutcome.RESOLVED

    fun resolveInterruptedRun(
        wsUrl: String,
        token: String?,
        runId: String,
        action: String,
    ): AttentionActionOutcome {
        val cleanAction = action.trim().lowercase()
        if (cleanAction !in setOf("resume", "rewind-retry", "cancel")) {
            return AttentionActionOutcome.FAILED
        }
        val encoded = ServerUrlResolver.encodePathSegment(runId.trim())
        if (encoded.isEmpty()) return AttentionActionOutcome.FAILED
        return postActionOutcome(wsUrl, token, "/api/runs/$encoded/$cleanAction", "{}")
    }

    fun resolveParkedWait(
        wsUrl: String,
        token: String?,
        waitId: String,
        request: ParkedWaitActionRequest,
    ): AttentionActionOutcome {
        val cleanAction = request.action.trim().lowercase()
        if (cleanAction !in setOf("respond", "wake", "cancel")) {
            return AttentionActionOutcome.FAILED
        }
        val encoded = ServerUrlResolver.encodePathSegment(waitId.trim())
        if (encoded.isEmpty()) return AttentionActionOutcome.FAILED
        val body = if (cleanAction == "respond") {
            JSONObject().apply {
                request.approved?.let { put("approved", it) }
                request.text?.takeIf { it.isNotBlank() }?.let { put("text", it) }
                request.selectedOption?.takeIf { it.isNotBlank() }?.let { put("selected_option", it) }
            }.toString()
        } else {
            "{}"
        }
        return postActionOutcome(wsUrl, token, "/api/runs/waits/$encoded/$cleanAction", body)
    }

    private fun postActionOutcome(
        wsUrl: String,
        token: String?,
        endpoint: String,
        bodyJson: String,
    ): AttentionActionOutcome {
        val candidates = ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)
        val payloadBytes = bodyJson.toByteArray(StandardCharsets.UTF_8)
        for (urlStr in candidates) {
            val status = executeBoundedPost(urlStr, token, payloadBytes) ?: continue
            if (status in 200..299) return AttentionActionOutcome.RESOLVED
            if (status == HttpURLConnection.HTTP_CONFLICT) return AttentionActionOutcome.ALREADY_RESOLVED
            if (status == HttpURLConnection.HTTP_NOT_FOUND ||
                status == HttpURLConnection.HTTP_BAD_METHOD
            ) {
                continue
            }
            return AttentionActionOutcome.FAILED
        }
        return AttentionActionOutcome.FAILED
    }

    private fun executeBoundedPost(urlStr: String, token: String?, payloadBytes: ByteArray): Int? {
        var conn: HttpURLConnection? = null
        return try {
            conn = (URL(urlStr).openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                instanceFollowRedirects = false
                connectTimeout = CONNECT_TIMEOUT_MS
                readTimeout = READ_TIMEOUT_MS
                doOutput = true
                setRequestProperty("Accept", "application/json")
                setRequestProperty("Content-Type", "application/json; charset=utf-8")
                if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
            }
            conn.outputStream.use { it.write(payloadBytes) }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            if (code in 200..299 && stream != null) {
                val respText = readBoundedUtf8(stream, MAX_ACTION_RESPONSE_BYTES)
                val ok = runCatching { JSONObject(respText).optBoolean("ok", true) }.getOrDefault(true)
                if (!ok) return HttpURLConnection.HTTP_INTERNAL_ERROR
            } else {
                stream?.close()
            }
            code
        } catch (_: Exception) {
            null
        } finally {
            conn?.disconnect()
        }
    }

    private fun readBoundedUtf8(stream: java.io.InputStream, maxBytes: Int): String {
        stream.use { input ->
            val out = ByteArrayOutputStream()
            val buf = ByteArray(1024)
            var remaining = maxBytes
            while (remaining > 0) {
                val n = input.read(buf, 0, minOf(buf.size, remaining))
                if (n <= 0) break
                out.write(buf, 0, n)
                remaining -= n
            }
            return out.toString(StandardCharsets.UTF_8.name())
        }
    }

    fun parseInboxJson(obj: JSONObject): AttentionInboxSnapshot {
        val rawItems = obj.optJSONArray("items") ?: JSONArray()
        val limit = rawItems.length().coerceAtMost(MAX_ITEMS)
        val parsed = ArrayList<AttentionItemUi>(limit)
        for (i in 0 until limit) {
            val itemObj = rawItems.optJSONObject(i) ?: continue
            parseItemJson(itemObj)?.let(parsed::add)
        }
        val countsObj = obj.optJSONObject("counts")
        val counts = if (countsObj != null) {
            AttentionCountsUi(
                total = countsObj.optInt("total", parsed.size).coerceAtLeast(0),
                permissions = countsObj.optInt("permissions", 0).coerceAtLeast(0),
                elicitations = countsObj.optInt("elicitations", 0).coerceAtLeast(0),
                interruptedRuns = countsObj.optInt("interrupted_runs", 0).coerceAtLeast(0),
                parkedWaits = countsObj.optInt("parked_waits", 0).coerceAtLeast(0),
                waitingHuman = countsObj.optInt("waiting_human", 0).coerceAtLeast(0),
                unreadTurns = countsObj.optInt("unread_turns", 0).coerceAtLeast(0),
            )
        } else {
            recomputeCounts(parsed)
        }
        return AttentionInboxSnapshot(counts = counts, items = parsed)
    }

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

    private fun parseItemJson(obj: JSONObject): AttentionItemUi? {
        val id = obj.optString("id").trim()
        val sessionId = obj.optString("session_id").trim()
        val agentId = obj.optString("agent_id").trim()
        if (id.isEmpty() || sessionId.isEmpty() || agentId.isEmpty()) return null

        val kind = AttentionKind.fromWire(obj.optString("kind"))
        val priority = obj.optInt("priority", 3).coerceIn(1, 3)
        val agentLabel = obj.optString("agent_label").trim().ifEmpty { agentId }
        val sessionTitle = obj.optString("session_title").trim().ifEmpty { sessionId.take(12) }
        val summary = obj.optString("summary").trim()
        val cwd = obj.optNullableString("cwd")
        val scheduleName = obj.optNullableString("schedule_name")
        val status = obj.optNullableString("status")
        val createdAtMs = obj.optLong("created_at_ms", 0L)

        return AttentionItemUi(
            id = id,
            kind = kind,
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
            permission = obj.optJSONObject("permission")?.let(::parsePermissionJson),
            elicitation = obj.optJSONObject("elicitation")?.let(::parseElicitationJson),
            interruptedRun = obj.optJSONObject("interrupted_run")?.let(::parseInterruptedRunJson),
            parkedWait = obj.optJSONObject("parked_wait")?.let(::parseParkedWaitJson),
        )
    }

    private fun parsePermissionJson(obj: JSONObject): AttentionPermissionUi? {
        val reqId = obj.optString("request_id_json").trim()
        if (reqId.isEmpty()) return null
        val optsArr = obj.optJSONArray("options") ?: JSONArray()
        val opts = ArrayList<AttentionPermissionOptionUi>(optsArr.length())
        for (i in 0 until optsArr.length()) {
            val optObj = optsArr.optJSONObject(i) ?: continue
            val optId = optObj.optString("option_id").trim()
            val name = optObj.optString("name").trim()
            if (optId.isNotEmpty() && name.isNotEmpty()) {
                opts.add(
                    AttentionPermissionOptionUi(
                        optionId = optId,
                        name = name,
                        kind = optObj.optString("kind").trim(),
                    ),
                )
            }
        }
        return AttentionPermissionUi(
            requestIdJson = reqId,
            title = obj.optString("title").trim().ifEmpty { "Permission requested" },
            options = opts,
            hasQuestions = obj.optBoolean("has_questions", false),
        )
    }

    private fun parseElicitationJson(obj: JSONObject): AttentionElicitationUi? {
        val reqId = obj.optString("request_id_json").trim()
        if (reqId.isEmpty()) return null
        return AttentionElicitationUi(
            requestIdJson = reqId,
            elicitationId = obj.optNullableString("elicitation_id"),
            mode = obj.optString("mode", "form").trim().ifEmpty { "form" },
            message = obj.optString("message").trim().ifEmpty { "Agent needs your input" },
            url = obj.optNullableString("url"),
            fieldsCount = obj.optInt("fields_count", 0).coerceAtLeast(0),
            requiredFieldsCount = obj.optInt("required_fields_count", 0).coerceAtLeast(0),
        )
    }

    private fun parseInterruptedRunJson(obj: JSONObject): AttentionInterruptedRunUi? {
        val runId = obj.optString("run_id").trim()
        if (runId.isEmpty()) return null
        return AttentionInterruptedRunUi(
            runId = runId,
            lastToolTitle = obj.optNullableString("last_tool_title"),
            lastPlanStep = obj.optNullableString("last_plan_step"),
            diffSummary = obj.optNullableString("diff_summary"),
            hasCheckpoint = obj.optBoolean("has_checkpoint", false),
            checkpointRef = obj.optNullableString("checkpoint_ref"),
            interruptReason = obj.optNullableString("interrupt_reason"),
            recoveryPolicy = obj.optString("recovery_policy", "ask").trim().ifEmpty { "ask" },
            worktreePath = obj.optNullableString("worktree_path"),
            attemptCount = obj.optInt("attempt_count", 1).coerceAtLeast(1),
        )
    }

    private fun parseParkedWaitJson(obj: JSONObject): AttentionParkedWaitUi? {
        val waitId = obj.optString("wait_id").trim()
        val runId = obj.optString("run_id").trim()
        if (waitId.isEmpty() || runId.isEmpty()) return null
        val optsArr = obj.optJSONArray("options")
        val opts = if (optsArr != null) {
            List(optsArr.length()) { idx -> optsArr.optString(idx).trim() }.filter { it.isNotEmpty() }
        } else {
            emptyList()
        }
        val wakeAt = if (obj.has("wake_at_ms") && !obj.isNull("wake_at_ms")) {
            obj.optLong("wake_at_ms").takeIf { it > 0L }
        } else {
            null
        }
        return AttentionParkedWaitUi(
            waitId = waitId,
            runId = runId,
            waitKind = obj.optString("wait_kind", "human").trim().ifEmpty { "human" },
            title = obj.optString("title").trim(),
            prompt = obj.optString("prompt").trim(),
            inputKind = obj.optNullableString("input_kind"),
            options = opts,
            topic = obj.optNullableString("topic"),
            wakeAtMs = wakeAt,
            hibernated = obj.optBoolean("hibernated", false),
        )
    }

    private fun JSONObject.optNullableString(key: String): String? {
        if (isNull(key)) return null
        return optString(key).trim().takeIf { it.isNotEmpty() }
    }
}
