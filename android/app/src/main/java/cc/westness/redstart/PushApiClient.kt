package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL

data class PushEndpointUi(
    val id: String,
    val label: String,
    val kind: String,
    val url: String,
    val hasAuthToken: Boolean,
    val events: List<String>,
    val enabled: Boolean,
    val deviceId: String?,
    val lastSentAt: Long?,
    val lastStatus: String?,
    val lastError: String?,
)

data class PushEndpointsResponseUi(
    val hostId: String?,
    val hostName: String?,
    val hasEnabledEndpoints: Boolean,
    val endpoints: List<PushEndpointUi>,
)

data class PushTestOutcomeUi(
    val ok: Boolean,
    val statusCode: Int?,
    val message: String,
)

data class PushUpsertResponseUi(
    val endpoint: PushEndpointUi,
    val hasEnabledEndpoints: Boolean?,
)

data class PushDeleteResponseUi(
    val ok: Boolean,
    val hasEnabledEndpoints: Boolean?,
)

data class DiscoveredCastSpeakerUi(
    val id: String,
    val name: String,
    val model: String,
    val host: String,
    val port: Int,
    val url: String,
)

data class TtsCapabilitiesUi(
    val neuralConfigured: Boolean,
    val neuralHost: String?,
    val osFallback: String?,
    val ready: Boolean,
)

data class SpeakerDiscoverResponseUi(
    val speakers: List<DiscoveredCastSpeakerUi>,
    val tts: TtsCapabilitiesUi,
)

data class PushUpsertPayload(
    val id: String? = null,
    val label: String,
    val kind: String,
    val url: String,
    val authToken: String? = null,
    val clearAuthToken: Boolean = false,
    val events: List<String>? = null,
    val enabled: Boolean? = null,
    val deviceId: String? = null,
)

data class PushApiResult<T>(
    val value: T? = null,
    val error: String? = null,
)

object PushApiClient {
    internal const val CONNECT_TIMEOUT_MS = 5_000
    internal const val READ_TIMEOUT_MS = 10_000
    private const val MAX_RESPONSE_BYTES = 128 * 1024

    val DEFAULT_EVENTS: List<String> = listOf(
        "permission",
        "elicitation",
        "turn_completed",
        "schedule",
        "notify",
        "watch",
    )

    fun listEndpoints(
        wsUrl: String,
        token: String?,
        connectTimeoutMs: Int = CONNECT_TIMEOUT_MS,
        readTimeoutMs: Int = READ_TIMEOUT_MS,
    ): PushApiResult<PushEndpointsResponseUi> {
        val raw = requestCandidates(wsUrl, "/api/push/endpoints", "GET", token, null, connectTimeoutMs, readTimeoutMs)
        if (raw.error != null) return PushApiResult(error = raw.error)
        return runCatching {
            val obj = JSONObject(raw.value.orEmpty())
            PushApiResult(value = parseEndpointsResponse(obj))
        }.getOrElse { PushApiResult(error = "Invalid push endpoints response") }
    }

    fun upsertEndpoint(
        wsUrl: String,
        token: String?,
        payload: PushUpsertPayload,
        connectTimeoutMs: Int = CONNECT_TIMEOUT_MS,
        readTimeoutMs: Int = READ_TIMEOUT_MS,
    ): PushApiResult<PushUpsertResponseUi> {
        val body = JSONObject().apply {
            if (!payload.id.isNullOrBlank()) put("id", payload.id)
            put("label", payload.label)
            put("kind", payload.kind)
            put("url", payload.url)
            if (!payload.authToken.isNullOrBlank()) put("auth_token", payload.authToken)
            if (payload.clearAuthToken) put("clear_auth_token", true)
            if (payload.events != null) put("events", JSONArray(payload.events))
            if (payload.enabled != null) put("enabled", payload.enabled)
            if (!payload.deviceId.isNullOrBlank()) put("device_id", payload.deviceId)
        }.toString()
        val raw = requestCandidates(wsUrl, "/api/push/endpoints", "POST", token, body, connectTimeoutMs, readTimeoutMs)
        if (raw.error != null) return PushApiResult(error = raw.error)
        return runCatching {
            val obj = JSONObject(raw.value.orEmpty())
            PushApiResult(value = parseUpsertResponse(obj))
        }.getOrElse { PushApiResult(error = "Invalid push save response") }
    }

    fun deleteEndpoint(
        wsUrl: String,
        token: String?,
        id: String,
        connectTimeoutMs: Int = CONNECT_TIMEOUT_MS,
        readTimeoutMs: Int = READ_TIMEOUT_MS,
    ): PushApiResult<PushDeleteResponseUi> {
        val encId = ServerUrlResolver.encodePathSegment(id)
        val raw = requestCandidates(
            wsUrl,
            "/api/push/endpoints/$encId",
            "DELETE",
            token,
            null,
            connectTimeoutMs,
            readTimeoutMs,
        )
        if (raw.error != null) return PushApiResult(error = raw.error)
        return runCatching {
            val obj = JSONObject(raw.value.orEmpty())
            PushApiResult(value = parseDeleteResponse(obj))
        }.getOrElse { PushApiResult(value = PushDeleteResponseUi(ok = true, hasEnabledEndpoints = null)) }
    }

    fun testEndpoint(wsUrl: String, token: String?, id: String): PushApiResult<PushTestOutcomeUi> {
        val encId = ServerUrlResolver.encodePathSegment(id)
        val raw = requestCandidates(wsUrl, "/api/push/endpoints/$encId/test", "POST", token, "{}")
        if (raw.error != null) return PushApiResult(error = raw.error)
        return runCatching {
            val obj = JSONObject(raw.value.orEmpty())
            PushApiResult(
                value = PushTestOutcomeUi(
                    ok = obj.optBoolean("ok", false),
                    statusCode = obj.optInt("status_code", 0).takeIf { it > 0 },
                    message = obj.optString("message", "").ifBlank { "Test completed" },
                ),
            )
        }.getOrElse { PushApiResult(error = "Invalid test response") }
    }

    fun discoverSpeakers(
        wsUrl: String,
        token: String?,
        connectTimeoutMs: Int = CONNECT_TIMEOUT_MS,
        readTimeoutMs: Int = READ_TIMEOUT_MS,
    ): PushApiResult<SpeakerDiscoverResponseUi> {
        val raw = requestCandidates(
            wsUrl,
            "/api/speakers/discover",
            "GET",
            token,
            null,
            connectTimeoutMs,
            readTimeoutMs,
        )
        if (raw.error != null) return PushApiResult(error = raw.error)
        return runCatching {
            val obj = JSONObject(raw.value.orEmpty())
            PushApiResult(value = parseSpeakerDiscoverResponse(obj))
        }.getOrElse { PushApiResult(error = "Invalid speaker discovery response") }
    }

    internal fun parseSpeakerDiscoverResponse(obj: JSONObject): SpeakerDiscoverResponseUi {
        val arr = obj.optJSONArray("speakers") ?: JSONArray()
        val speakers = buildList {
            for (i in 0 until arr.length()) {
                val item = arr.optJSONObject(i) ?: continue
                add(
                    DiscoveredCastSpeakerUi(
                        id = item.optString("id", ""),
                        name = item.optString("name", "Cast Speaker"),
                        model = item.optString("model", "Google Cast"),
                        host = item.optString("host", ""),
                        port = item.optInt("port", 8009),
                        url = item.optString("url", ""),
                    ),
                )
            }
        }
        val ttsObj = obj.optJSONObject("tts")
        val tts = TtsCapabilitiesUi(
            neuralConfigured = ttsObj?.optBoolean("neural_configured", false) == true,
            neuralHost = ttsObj?.optString("neural_host", "")?.ifBlank { null },
            osFallback = ttsObj?.optString("os_fallback", "")?.ifBlank { null },
            ready = ttsObj?.optBoolean("ready", false) == true,
        )
        return SpeakerDiscoverResponseUi(speakers = speakers, tts = tts)
    }

    internal fun parseEndpointsResponse(obj: JSONObject): PushEndpointsResponseUi {
        val arr = obj.optJSONArray("endpoints") ?: JSONArray()
        val endpoints = buildList {
            for (i in 0 until arr.length()) {
                val item = arr.optJSONObject(i) ?: continue
                add(parseEndpoint(item))
            }
        }
        return PushEndpointsResponseUi(
            hostId = obj.optString("host_id", "").ifBlank { null },
            hostName = obj.optString("host_name", "").ifBlank { null },
            hasEnabledEndpoints = obj.optBoolean(
                "has_enabled_endpoints",
                endpoints.any { it.enabled },
            ),
            endpoints = endpoints,
        )
    }

    internal fun parseUpsertResponse(obj: JSONObject): PushUpsertResponseUi {
        val ep = parseEndpoint(obj.getJSONObject("endpoint"))
        val hasEnabled = (obj.opt("has_enabled_endpoints") as? Boolean) ?: ep.enabled.takeIf { it }
        return PushUpsertResponseUi(
            endpoint = ep,
            hasEnabledEndpoints = hasEnabled,
        )
    }

    internal fun parseDeleteResponse(obj: JSONObject): PushDeleteResponseUi =
        PushDeleteResponseUi(
            ok = obj.optBoolean("ok", true),
            hasEnabledEndpoints = obj.opt("has_enabled_endpoints") as? Boolean,
        )

    internal fun parseEndpoint(obj: JSONObject): PushEndpointUi {
        val evArr = obj.optJSONArray("events") ?: JSONArray()
        val events = buildList {
            for (i in 0 until evArr.length()) {
                val ev = evArr.optString(i, "").trim()
                if (ev.isNotEmpty()) add(ev)
            }
        }
        return PushEndpointUi(
            id = obj.optString("id", ""),
            label = obj.optString("label", "Push target"),
            kind = obj.optString("kind", "ntfy"),
            url = obj.optString("url", ""),
            hasAuthToken = obj.optBoolean("has_auth_token", false),
            events = events,
            enabled = obj.optBoolean("enabled", true),
            deviceId = obj.optString("device_id", "").ifBlank { null },
            lastSentAt = obj.optLong("last_sent_at", 0L).takeIf { it > 0L },
            lastStatus = obj.optString("last_status", "").ifBlank { null },
            lastError = obj.optString("last_error", "").ifBlank { null },
        )
    }

    private fun requestCandidates(
        wsUrl: String,
        endpoint: String,
        method: String,
        token: String?,
        body: String?,
        connectTimeoutMs: Int = CONNECT_TIMEOUT_MS,
        readTimeoutMs: Int = READ_TIMEOUT_MS,
    ): PushApiResult<String> {
        var lastError = "Unable to reach host"
        for (url in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
            val outcome = executeSingle(url, method, token, body, connectTimeoutMs, readTimeoutMs)
            if (outcome.value != null) return outcome
            val err = outcome.error
            if (err != null) lastError = err
            if (err == "Unauthorized" || err == "Forbidden" || err?.startsWith("HTTP 400") == true) {
                return PushApiResult(error = err)
            }
        }
        return PushApiResult(error = lastError)
    }

    private fun executeSingle(
        fullUrl: String,
        method: String,
        token: String?,
        body: String?,
        connectTimeoutMs: Int = CONNECT_TIMEOUT_MS,
        readTimeoutMs: Int = READ_TIMEOUT_MS,
    ): PushApiResult<String> = runCatching {
        val conn = (URL(fullUrl).openConnection() as HttpURLConnection).apply {
            requestMethod = method
            connectTimeout = connectTimeoutMs
            readTimeout = readTimeoutMs
            instanceFollowRedirects = false
            if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
            if (body != null) {
                doOutput = true
                setRequestProperty("Content-Type", "application/json; charset=utf-8")
            }
        }
        try {
            if (body != null) {
                conn.outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
            }
            val code = conn.responseCode
            when (code) {
                in 200..299 -> PushApiResult(value = readBoundedText(conn.inputStream))
                HttpURLConnection.HTTP_UNAUTHORIZED -> PushApiResult(error = "Unauthorized")
                HttpURLConnection.HTTP_FORBIDDEN -> PushApiResult(error = "Forbidden")
                else -> {
                    val detail = extractErrorDetail(conn.errorStream)
                    PushApiResult(error = if (detail != null) "HTTP $code: $detail" else "HTTP $code")
                }
            }
        } finally {
            conn.disconnect()
        }
    }.getOrElse { err ->
        PushApiResult(error = err.message?.take(120) ?: "Network error")
    }

    private fun readBoundedText(stream: InputStream): String = stream.use { input ->
        val out = ByteArrayOutputStream()
        val buf = ByteArray(4096)
        var total = 0
        while (total < MAX_RESPONSE_BYTES) {
            val read = input.read(buf, 0, minOf(buf.size, MAX_RESPONSE_BYTES - total))
            if (read <= 0) break
            out.write(buf, 0, read)
            total += read
        }
        out.toString(Charsets.UTF_8.name())
    }

    private fun extractErrorDetail(stream: InputStream?): String? {
        if (stream == null) return null
        val raw = runCatching { readBoundedText(stream) }.getOrNull()?.trim().orEmpty()
        if (raw.isEmpty()) return null
        val jsonErr = runCatching { JSONObject(raw).optString("error", "").trim() }.getOrNull()
        return jsonErr?.takeIf { it.isNotEmpty() } ?: raw.take(140)
    }
}
