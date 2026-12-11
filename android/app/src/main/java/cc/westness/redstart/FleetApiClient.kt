package cc.westness.redstart

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

internal data class FleetInboxApiResult(
    val items: List<FleetAttentionItemUi>,
    val hostCount: Int,
    val reachableHosts: Int,
)

internal data class FleetSchedulesApiResult(
    val schedules: List<FleetScheduleItemUi>,
    val hostCount: Int,
    val reachableHosts: Int,
)

internal data class FleetSearchApiResult(
    val hits: List<FleetSearchHitUi>,
    val searchedHosts: Int,
)

internal data class FleetSyncApiResult(
    val peersSynced: Int,
    val peersFailed: Int,
)

internal data class FleetPermissionPayload(
    val hostId: String,
    val agentId: String,
    val sessionId: String,
    val requestIdJson: String,
    val optionId: String?,
    val cancelled: Boolean,
)

internal data class FleetWakeApiResult(
    val ok: Boolean,
    val detail: String,
    val relayedVia: String?,
)

internal data class FleetUpdateHostOutcome(
    val hostId: String,
    val hostName: String,
    val ok: Boolean,
    val status: String,
    val detail: String,
)

internal data class FleetUpdateApiResult(
    val summary: String,
    val results: List<FleetUpdateHostOutcome>,
)

/**
 * Pure HTTP client for `redstart-server`'s `/api/fleet/` endpoints (with subpath fallback via
 * [ServerUrlResolver.candidateHttpEndpoints], strict no-redirect policy, and bounded reads).
 */
internal object FleetApiClient {
    private const val CONNECT_TIMEOUT_MS = 4_000
    private const val READ_TIMEOUT_MS = 10_000
    private const val UPDATE_READ_TIMEOUT_MS = 35_000
    private const val MAX_RESPONSE_BYTES = 512 * 1024

    suspend fun fetchFleetInbox(wsUrl: String, token: String?): FleetInboxApiResult? =
        getJson(wsUrl, token, "/api/fleet/inbox")?.let(FleetJsonParsers::parseFleetInbox)

    suspend fun fetchFleetHealth(
        wsUrl: String,
        token: String?,
        checkUpdates: Boolean = false,
    ): List<FleetHostHealthUi>? {
        val path = if (checkUpdates) "/api/fleet/health?check_updates=1" else "/api/fleet/health"
        return getJson(wsUrl, token, path)?.let(FleetJsonParsers::parseFleetHealth)
    }

    suspend fun fetchFleetPeers(wsUrl: String, token: String?): List<FleetPeerUi>? =
        getJson(wsUrl, token, "/api/fleet/peers")?.let(FleetJsonParsers::parseFleetPeers)

    suspend fun saveFleetPeer(
        wsUrl: String,
        token: String?,
        name: String,
        urlOrPairing: String,
        peerToken: String?,
        macAddress: String?,
        wolBroadcast: String?,
        enabled: Boolean = true,
        hostId: String? = null,
        tailnetDnsName: String? = null,
    ): Result<FleetPeerUi> {
        val trimmedUrl = urlOrPairing.trim()
        val isPairing = trimmedUrl.startsWith("redstart://", ignoreCase = true)
        val body = JSONObject().apply {
            if (name.isNotBlank()) put("name", name.trim())
            if (isPairing) put("pairing_uri", trimmedUrl) else put("url", trimmedUrl)
            if (!peerToken.isNullOrBlank()) put("token", peerToken.trim())
            if (!macAddress.isNullOrBlank()) put("mac_address", macAddress.trim())
            if (!wolBroadcast.isNullOrBlank()) put("wol_broadcast", wolBroadcast.trim())
            if (!hostId.isNullOrBlank()) put("host_id", hostId.trim())
            if (!tailnetDnsName.isNullOrBlank()) put("tailnet_dns_name", tailnetDnsName.trim())
            put("enabled", enabled)
        }
        val res = postJson(wsUrl, token, "/api/fleet/peers", body)
        return res.mapCatching { json ->
            val obj = json.optJSONObject("peer") ?: error("Missing peer in response")
            FleetJsonParsers.parsePeerObject(obj)
        }
    }

    suspend fun deleteFleetPeer(wsUrl: String, token: String?, peerId: String): Boolean =
        deleteRequest(wsUrl, token, "/api/fleet/peers/${encodeSegment(peerId)}")

    suspend fun respondFleetPermission(
        wsUrl: String,
        token: String?,
        payload: FleetPermissionPayload,
    ): Result<Unit> {
        val body = JSONObject().apply {
            put("host_id", payload.hostId)
            put("agent_id", payload.agentId)
            put("session_id", payload.sessionId)
            put("request_id_json", payload.requestIdJson)
            if (!payload.optionId.isNullOrBlank()) put("option_id", payload.optionId)
            put("cancelled", payload.cancelled)
        }
        return postJson(wsUrl, token, "/api/fleet/inbox/permission", body).map { }
    }

    suspend fun respondFleetElicitation(
        wsUrl: String,
        token: String?,
        hostId: String,
        agentId: String,
        sessionId: String,
        requestIdJson: String,
        action: String,
    ): Result<Unit> {
        val body = JSONObject().apply {
            put("host_id", hostId)
            put("agent_id", agentId)
            put("session_id", sessionId)
            put("request_id_json", requestIdJson)
            put("action", action)
        }
        return postJson(wsUrl, token, "/api/fleet/inbox/elicitation", body).map { }
    }

    suspend fun markFleetRead(
        wsUrl: String,
        token: String?,
        hostId: String,
        sessionId: String?,
    ): Result<Unit> {
        val body = JSONObject().apply {
            put("host_id", hostId)
            if (!sessionId.isNullOrBlank()) put("session_id", sessionId)
        }
        return postJson(wsUrl, token, "/api/fleet/inbox/read", body).map { }
    }

    suspend fun resolveFleetRun(
        wsUrl: String,
        token: String?,
        hostId: String,
        runId: String,
        action: String,
    ): Result<Unit> {
        val cleanAction = action.trim().lowercase()
        if (cleanAction !in setOf("resume", "rewind-retry", "cancel")) {
            return Result.failure(IllegalArgumentException("Invalid run action"))
        }
        val body = JSONObject().apply {
            put("host_id", hostId)
            put("run_id", runId.trim())
            put("action", cleanAction)
        }
        return postJson(wsUrl, token, "/api/fleet/inbox/run", body).map { }
    }

    suspend fun resolveFleetWait(
        wsUrl: String,
        token: String?,
        hostId: String,
        waitId: String,
        request: ParkedWaitActionRequest,
    ): Result<Unit> {
        val cleanAction = request.action.trim().lowercase()
        if (cleanAction !in setOf("respond", "wake", "cancel")) {
            return Result.failure(IllegalArgumentException("Invalid wait action"))
        }
        val body = JSONObject().apply {
            put("host_id", hostId)
            put("wait_id", waitId.trim())
            put("action", cleanAction)
            if (cleanAction == "respond") {
                request.approved?.let { put("approved", it) }
                request.text?.takeIf { it.isNotBlank() }?.let { put("text", it) }
                request.selectedOption?.takeIf { it.isNotBlank() }?.let { put("selected_option", it) }
            }
        }
        return postJson(wsUrl, token, "/api/fleet/inbox/wait", body).map { }
    }

    suspend fun fetchFleetSchedules(wsUrl: String, token: String?): FleetSchedulesApiResult? =
        getJson(wsUrl, token, "/api/fleet/schedules")?.let(FleetJsonParsers::parseFleetSchedules)

    suspend fun runFleetSchedule(
        wsUrl: String,
        token: String?,
        hostId: String,
        scheduleId: String,
    ): Result<Unit> = postJson(
        wsUrl,
        token,
        "/api/fleet/schedules/${encodeSegment(hostId)}/${encodeSegment(scheduleId)}/run",
        JSONObject(),
    ).map { }

    suspend fun toggleFleetSchedule(
        wsUrl: String,
        token: String?,
        hostId: String,
        scheduleId: String,
        enabled: Boolean,
    ): Result<Unit> = postJson(
        wsUrl,
        token,
        "/api/fleet/schedules/${encodeSegment(hostId)}/${encodeSegment(scheduleId)}/toggle",
        JSONObject().put("enabled", enabled),
    ).map { }

    suspend fun searchFleet(wsUrl: String, token: String?, query: String): FleetSearchApiResult? {
        val q = query.trim()
        if (q.length < 2) return FleetSearchApiResult(emptyList(), 0)
        val path = "/api/fleet/search?q=${encodeSegment(q)}&limit=12"
        return getJson(wsUrl, token, path)?.let(FleetJsonParsers::parseFleetSearch)
    }

    suspend fun triggerFleetUpdate(
        wsUrl: String,
        token: String?,
        hostId: String? = null,
        includeSelf: Boolean = false,
    ): Result<FleetUpdateApiResult> {
        val body = JSONObject().apply {
            if (!hostId.isNullOrBlank()) put("host_id", hostId)
            put("include_self", includeSelf)
        }
        return postJson(wsUrl, token, "/api/fleet/update", body, UPDATE_READ_TIMEOUT_MS).map { json ->
            val arr = json.optJSONArray("results") ?: JSONArray()
            val outcomes = buildList {
                for (i in 0 until arr.length()) {
                    val o = arr.optJSONObject(i) ?: continue
                    add(
                        FleetUpdateHostOutcome(
                            hostId = o.optString("host_id"),
                            hostName = o.optString("host_name"),
                            ok = o.optBoolean("ok", true),
                            status = o.optString("status"),
                            detail = o.optString("detail"),
                        ),
                    )
                }
            }
            val summary = if (outcomes.isEmpty()) {
                "No updates triggered."
            } else {
                outcomes.joinToString(" · ") { "${it.hostName}: ${it.status}" }.ifBlank { "Update dispatched." }
            }
            FleetUpdateApiResult(summary = summary, results = outcomes)
        }
    }

    suspend fun wakeFleetPeer(wsUrl: String, token: String?, peerId: String): Result<FleetWakeApiResult> =
        postJson(wsUrl, token, "/api/fleet/peers/${encodeSegment(peerId)}/wake", JSONObject()).map { json ->
            FleetWakeApiResult(
                ok = json.optBoolean("ok", true),
                detail = json.optString("detail", "Wake-on-LAN sent"),
                relayedVia = json.optString("relayed_via").takeIf { it.isNotBlank() && it != "null" },
            )
        }

    suspend fun runFleetSync(wsUrl: String, token: String?): Result<FleetSyncApiResult> =
        postJson(wsUrl, token, "/api/fleet/sync", JSONObject()).map { json ->
            FleetSyncApiResult(
                peersSynced = json.optInt("peers_synced", 0),
                peersFailed = json.optInt("peers_failed", 0),
            )
        }

    suspend fun fetchSyncedPrefs(wsUrl: String, token: String?): Map<String, String>? {
        val obj = getJson(wsUrl, token, "/api/fleet/prefs")?.optJSONObject("prefs") ?: return null
        val out = LinkedHashMap<String, String>()
        val keys = obj.keys()
        while (keys.hasNext()) {
            val k = keys.next()
            out[k] = obj.optString(k)
        }
        return out
    }

    suspend fun pushSyncedPrefs(wsUrl: String, token: String?, prefs: Map<String, String>): Boolean {
        if (prefs.isEmpty()) return true
        val pObj = JSONObject()
        prefs.forEach { (k, v) -> pObj.put(k, v) }
        return postJson(wsUrl, token, "/api/fleet/prefs", JSONObject().put("prefs", pObj)).isSuccess
    }

    private suspend fun getJson(wsUrl: String, token: String?, endpoint: String): JSONObject? =
        withContext(Dispatchers.IO) {
            for (urlStr in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
                val conn = (URL(urlStr).openConnection() as? HttpURLConnection) ?: continue
                try {
                    conn.requestMethod = "GET"
                    conn.connectTimeout = CONNECT_TIMEOUT_MS
                    conn.readTimeout = READ_TIMEOUT_MS
                    conn.instanceFollowRedirects = false
                    token?.trim()?.takeIf { it.isNotEmpty() }?.let {
                        conn.setRequestProperty("Authorization", "Bearer $it")
                    }
                    val code = conn.responseCode
                    if (code in 200..299) {
                        val txt = readBounded(conn.inputStream)
                        return@withContext runCatching { JSONObject(txt) }.getOrNull()
                    }
                    if (code == 401 || code == 403) return@withContext null
                } catch (_: Exception) {
                    // Try next candidate endpoint.
                } finally {
                    conn.disconnect()
                }
            }
            null
        }

    private fun extractHttpError(txt: String, code: Int): String =
        runCatching { JSONObject(txt).optString("error") }
            .getOrNull()
            ?.takeIf { it.isNotBlank() }
            ?: "HTTP $code"

    private fun isTerminalClientError(code: Int): Boolean =
        code == 400 || code == 401 || code == 403 || code == 404 || code == 409

    private fun executeSinglePost(
        urlStr: String,
        token: String?,
        payload: ByteArray,
        readTimeoutMs: Int,
    ): Pair<Int, String>? {
        val conn = (URL(urlStr).openConnection() as? HttpURLConnection) ?: return null
        return try {
            conn.requestMethod = "POST"
            conn.connectTimeout = CONNECT_TIMEOUT_MS
            conn.readTimeout = readTimeoutMs
            conn.instanceFollowRedirects = false
            conn.doOutput = true
            conn.setRequestProperty("Content-Type", "application/json")
            token?.trim()?.takeIf { it.isNotEmpty() }?.let { conn.setRequestProperty("Authorization", "Bearer $it") }
            conn.outputStream.use { it.write(payload) }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            code to (stream?.let(::readBounded).orEmpty())
        } finally {
            conn.disconnect()
        }
    }

    private suspend fun postJson(
        wsUrl: String,
        token: String?,
        endpoint: String,
        body: JSONObject,
        readTimeoutMs: Int = READ_TIMEOUT_MS,
    ): Result<JSONObject> = withContext(Dispatchers.IO) {
        var lastErr = "Request failed"
        var lastIoErr: IOException? = null
        val payload = body.toString().toByteArray(Charsets.UTF_8)
        for (urlStr in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
            try {
                val (code, txt) = executeSinglePost(urlStr, token, payload, readTimeoutMs) ?: continue
                if (code in 200..299) {
                    return@withContext Result.success(if (txt.isBlank()) JSONObject() else JSONObject(txt))
                }
                lastIoErr = null
                lastErr = extractHttpError(txt, code)
                if (isTerminalClientError(code)) {
                    return@withContext Result.failure(IllegalStateException(lastErr))
                }
            } catch (err: IOException) {
                lastIoErr = err
                lastErr = err.message ?: "Network error"
            } catch (err: Exception) {
                lastIoErr = null
                lastErr = err.message ?: "Network error"
            }
        }
        Result.failure(lastIoErr ?: IllegalStateException(lastErr))
    }

    private suspend fun deleteRequest(wsUrl: String, token: String?, endpoint: String): Boolean =
        withContext(Dispatchers.IO) {
            for (urlStr in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
                val conn = (URL(urlStr).openConnection() as? HttpURLConnection) ?: continue
                try {
                    conn.requestMethod = "DELETE"
                    conn.connectTimeout = CONNECT_TIMEOUT_MS
                    conn.readTimeout = READ_TIMEOUT_MS
                    conn.instanceFollowRedirects = false
                    token?.trim()?.takeIf { it.isNotEmpty() }?.let {
                        conn.setRequestProperty("Authorization", "Bearer $it")
                    }
                    val code = conn.responseCode
                    if (code in 200..299) return@withContext true
                    if (code == 401 || code == 403) return@withContext false
                } catch (_: Exception) {
                    // Try next candidate.
                } finally {
                    conn.disconnect()
                }
            }
            false
        }

    private fun readBounded(stream: InputStream): String {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(4096)
        var total = 0
        while (true) {
            val n = stream.read(buf)
            if (n <= 0) break
            val take = minOf(n, MAX_RESPONSE_BYTES - total)
            if (take > 0) {
                out.write(buf, 0, take)
                total += take
            }
            if (total >= MAX_RESPONSE_BYTES) break
        }
        return out.toString(Charsets.UTF_8.name())
    }

    private fun encodeSegment(raw: String): String =
        URLEncoder.encode(raw, "UTF-8").replace("+", "%20")
}
