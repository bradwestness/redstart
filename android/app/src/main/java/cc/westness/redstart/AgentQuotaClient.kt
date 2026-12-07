package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.atomic.AtomicBoolean

data class AgentQuotaBucketUi(
    val id: String,
    val label: String,
    val window: String? = null,
    val remainingFraction: Double? = null,
    val usedFraction: Double? = null,
    val resetTime: String? = null,
    val description: String? = null,
)

data class AgentQuotaGroupUi(
    val name: String,
    val description: String? = null,
    val buckets: List<AgentQuotaBucketUi> = emptyList(),
)

data class AgentQuotaEntryUi(
    val agentId: String,
    val label: String,
    val status: String,
    val source: String,
    val planType: String? = null,
    val description: String? = null,
    val groups: List<AgentQuotaGroupUi> = emptyList(),
    val error: String? = null,
    val fetchedAt: Long = 0L,
    val cached: Boolean = false,
)

data class AgentQuotaSnapshotUi(
    val fetchedAt: Long,
    val agents: List<AgentQuotaEntryUi>,
)

internal object AgentQuotaClient {
    private const val CONNECT_TIMEOUT_MS = 4_000
    private const val READ_TIMEOUT_MS = 10_000
    private const val MAX_RESPONSE_BYTES = 256 * 1024
    private const val DISCONNECT_RETRY_ATTEMPTS = 8
    private const val DISCONNECT_RETRY_DELAY_MS = 25L

    suspend fun fetch(
        wsUrl: String,
        token: String?,
        agentId: String? = null,
        forceRefresh: Boolean = false,
    ): AgentQuotaSnapshotUi? = withContext(Dispatchers.IO) {
        if (wsUrl.isBlank()) return@withContext null
        val queryParts = buildList {
            agentId?.trim()?.takeIf { it.isNotEmpty() }?.let {
                add("agent=${ServerUrlResolver.encodePathSegment(it)}")
            }
            if (forceRefresh) add("refresh=1")
        }
        val path = if (queryParts.isEmpty()) {
            "/api/agents/quota"
        } else {
            "/api/agents/quota?${queryParts.joinToString("&")}"
        }
        for (url in ServerUrlResolver.candidateHttpEndpoints(wsUrl, path)) {
            currentCoroutineContext().ensureActive()
            val (parsed, authRejected) = fetchOnce(url, token)
            if (parsed != null) return@withContext parsed
            if (authRejected) return@withContext null
        }
        null
    }

    private suspend fun fetchOnce(
        httpUrl: String,
        token: String?,
    ): Pair<AgentQuotaSnapshotUi?, Boolean> = coroutineScope {
        ensureActive()
        val conn = try {
            openConnection(httpUrl, token)
        } catch (ce: CancellationException) {
            throw ce
        } catch (_: Throwable) {
            return@coroutineScope null to false
        }
        val finished = AtomicBoolean(false)
        val cancelWatcher = launch(Dispatchers.IO, start = CoroutineStart.UNDISPATCHED) {
            try {
                awaitCancellation()
            } finally {
                disconnectUntilFinished(conn, finished)
            }
        }
        try {
            ensureActive()
            readQuotaResponse(conn)
        } catch (ce: CancellationException) {
            throw ce
        } catch (_: Throwable) {
            ensureActive()
            null to false
        } finally {
            finished.set(true)
            cancelWatcher.cancel()
            runCatching { conn.disconnect() }
        }
    }

    private suspend fun disconnectUntilFinished(
        conn: HttpURLConnection,
        finished: AtomicBoolean,
    ) {
        withContext(NonCancellable) {
            repeat(DISCONNECT_RETRY_ATTEMPTS) { attempt ->
                if (finished.get()) return@withContext
                runCatching { conn.disconnect() }
                if (attempt + 1 < DISCONNECT_RETRY_ATTEMPTS && !finished.get()) {
                    delay(DISCONNECT_RETRY_DELAY_MS)
                }
            }
        }
    }

    private fun openConnection(httpUrl: String, token: String?): HttpURLConnection =
        (URL(httpUrl).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = READ_TIMEOUT_MS
            instanceFollowRedirects = false
            setRequestProperty("Accept", "application/json")
            if (!token.isNullOrBlank()) {
                setRequestProperty("Authorization", "Bearer $token")
            }
        }

    private fun readQuotaResponse(conn: HttpURLConnection): Pair<AgentQuotaSnapshotUi?, Boolean> {
        val code = conn.responseCode
        if (code == 401 || code == 403) return null to true
        if (code !in 200..299) {
            runCatching { conn.errorStream?.close() }
            return null to false
        }
        val bytes = readBoundedBytes(conn) ?: return null to false
        return parseAgentQuotaResponse(String(bytes, Charsets.UTF_8)) to false
    }

    private fun readBoundedBytes(conn: HttpURLConnection): ByteArray? = conn.inputStream.use { input ->
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        while (true) {
            val read = input.read(buf)
            if (read <= 0) break
            total += read
            if (total > MAX_RESPONSE_BYTES) return null
            out.write(buf, 0, read)
        }
        out.toByteArray()
    }
}

internal fun parseAgentQuotaResponse(rawJson: String): AgentQuotaSnapshotUi? = runCatching {
    val root = JSONObject(rawJson)
    val fetchedAt = root.optLong("fetched_at", 0L)
    val agentsArr = root.optJSONArray("agents") ?: JSONArray()
    val agents = buildList {
        for (i in 0 until agentsArr.length()) {
            val obj = agentsArr.optJSONObject(i) ?: continue
            parseQuotaEntry(obj)?.let(::add)
        }
    }
    AgentQuotaSnapshotUi(fetchedAt = fetchedAt, agents = agents)
}.getOrNull()

private fun parseQuotaEntry(obj: JSONObject): AgentQuotaEntryUi? {
    val agentId = obj.optString("agent_id").trim()
    if (agentId.isEmpty()) return null
    val label = obj.optString("label").trim().ifEmpty { agentId }
    val status = obj.optString("status").trim().ifEmpty { "unknown" }
    val source = obj.optString("source").trim().ifEmpty { "none" }
    val groupsArr = obj.optJSONArray("groups") ?: JSONArray()
    val groups = buildList {
        for (i in 0 until groupsArr.length()) {
            val gObj = groupsArr.optJSONObject(i) ?: continue
            add(parseQuotaGroup(gObj))
        }
    }
    return AgentQuotaEntryUi(
        agentId = agentId,
        label = label,
        status = status,
        source = source,
        planType = obj.optNonBlankString("plan_type"),
        description = obj.optNonBlankString("description"),
        groups = groups,
        error = obj.optNonBlankString("error"),
        fetchedAt = obj.optLong("fetched_at", 0L),
        cached = obj.optBoolean("cached", false),
    )
}

private fun parseQuotaGroup(obj: JSONObject): AgentQuotaGroupUi {
    val bucketsArr = obj.optJSONArray("buckets") ?: JSONArray()
    val buckets = buildList {
        for (i in 0 until bucketsArr.length()) {
            val bObj = bucketsArr.optJSONObject(i) ?: continue
            add(parseQuotaBucket(bObj))
        }
    }
    return AgentQuotaGroupUi(
        name = obj.optString("name").trim().ifEmpty { "Quota" },
        description = obj.optNonBlankString("description"),
        buckets = buckets,
    )
}

private fun parseQuotaBucket(obj: JSONObject): AgentQuotaBucketUi {
    val id = obj.optString("id").trim().ifEmpty { "bucket" }
    val label = obj.optString("label").trim().ifEmpty { id }
    val rem = obj.optFiniteFraction("remaining_fraction")
    val used = obj.optFiniteFraction("used_fraction") ?: rem?.let { (1.0 - it).coerceIn(0.0, 1.0) }
    return AgentQuotaBucketUi(
        id = id,
        label = label,
        window = obj.optNonBlankString("window"),
        remainingFraction = rem ?: used?.let { (1.0 - it).coerceIn(0.0, 1.0) },
        usedFraction = used,
        resetTime = obj.optNonBlankString("reset_time"),
        description = obj.optNonBlankString("description"),
    )
}

private fun JSONObject.optNonBlankString(key: String): String? {
    if (!has(key) || isNull(key)) return null
    return optString(key).trim().takeIf { it.isNotEmpty() }
}

private fun JSONObject.optFiniteFraction(key: String): Double? {
    if (!has(key) || isNull(key)) return null
    val v = optDouble(key, Double.NaN)
    if (!v.isFinite() || v < 0.0) return null
    return (if (v > 1.0 && v <= 100.0) v / 100.0 else v).coerceIn(0.0, 1.0)
}
