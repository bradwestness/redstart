package cc.westness.redstart

import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import org.json.JSONArray
import org.json.JSONObject
import uniffi.redstart_core.PromptResourceAttachment

internal data class EnqueuePromptPayload(
    val sessionId: String,
    val agentId: String?,
    val cwd: String,
    val text: String,
    val images: List<PendingImageAttachment>,
    val resources: List<PromptResourceAttachment>,
    val audioClip: RecordedAudioClip?,
)

internal object PromptQueueApi {
    private const val CONNECT_TIMEOUT_MS = 5000
    private const val READ_TIMEOUT_MS = 10000

    fun fetchQueue(wsUrl: String, token: String?, sessionId: String): List<QueuedFollowUp>? {
        val encSid = URLEncoder.encode(sessionId, "UTF-8")
        val raw = requestCandidates(wsUrl, "/api/queue", "session_id=$encSid", "GET", token, null) ?: return null
        val arr = runCatching { JSONArray(raw) }.getOrNull() ?: return null
        val out = ArrayList<QueuedFollowUp>(arr.length())
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            val id = o.optString("id")
            if (id.isBlank()) continue
            out.add(
                QueuedFollowUp(
                    id = id,
                    text = o.optString("text"),
                    displayLabel = o.optString("display_label"),
                    remoteAttachmentCount = o.optInt("attachment_count", 0),
                ),
            )
        }
        return out
    }

    fun enqueuePrompt(wsUrl: String, token: String?, req: EnqueuePromptPayload): String? {
        val blocks = JSONArray()
        req.images.forEach { img ->
            blocks.put(
                JSONObject().apply {
                    put("type", "image")
                    put("mimeType", img.mimeType)
                    put("data", img.dataBase64)
                },
            )
        }
        req.audioClip?.attachment?.let { clip ->
            blocks.put(
                JSONObject().apply {
                    put("type", "audio")
                    put("mimeType", clip.mimeType)
                    put("data", clip.dataBase64)
                },
            )
        }
        req.resources.forEach { res ->
            blocks.put(
                JSONObject().apply {
                    put("type", "resource")
                    put(
                        "resource",
                        JSONObject().apply {
                            put("uri", res.uri)
                            put("mimeType", res.mimeType)
                            put("text", res.text)
                        },
                    )
                },
            )
        }
        if (req.text.isNotBlank()) {
            blocks.put(
                JSONObject().apply {
                    put("type", "text")
                    put("text", req.text)
                },
            )
        }
        val attachCount = req.images.size + req.resources.size + if (req.audioClip != null) 1 else 0
        val payload = JSONObject().apply {
            put("session_id", req.sessionId)
            put("agent_id", req.agentId.orEmpty())
            put("cwd", req.cwd)
            put("text", req.text)
            put("blocks", blocks)
            put("attachment_count", attachCount)
        }.toString()
        val raw = requestCandidates(wsUrl, "/api/queue", "", "POST", token, payload) ?: return null
        return runCatching { JSONObject(raw).optString("id", "") }.getOrDefault("")
    }

    fun deleteQueuedPrompt(wsUrl: String, token: String?, id: String): Boolean {
        val encId = ServerUrlResolver.encodePathSegment(id)
        return requestCandidates(wsUrl, "/api/queue/$encId", "", "DELETE", token, null) != null
    }

    fun sendQueuedPromptNow(wsUrl: String, token: String?, id: String): Boolean {
        val encId = ServerUrlResolver.encodePathSegment(id)
        return requestCandidates(wsUrl, "/api/queue/$encId/send-now", "", "POST", token, "{}") != null
    }

    private fun requestCandidates(
        wsUrl: String,
        endpoint: String,
        query: String,
        method: String,
        token: String?,
        body: String?,
    ): String? {
        for (base in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
            val fullUrl = if (query.isNotBlank()) "$base?$query" else base
            var authRejected = false
            val res = runCatching {
                val conn = (URL(fullUrl).openConnection() as HttpURLConnection).apply {
                    requestMethod = method
                    connectTimeout = CONNECT_TIMEOUT_MS
                    readTimeout = READ_TIMEOUT_MS
                    instanceFollowRedirects = false
                    if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
                    if (body != null) {
                        doOutput = true
                        setRequestProperty("Content-Type", "application/json; charset=utf-8")
                    }
                }
                try {
                    if (body != null) conn.outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
                    val code = conn.responseCode
                    if (code == 401 || code == 403) {
                        authRejected = true
                        return@runCatching null
                    }
                    if (code !in 200..299) return@runCatching null
                    conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
                } finally {
                    conn.disconnect()
                }
            }.getOrNull()
            if (res != null) return res
            if (authRejected) return null
        }
        return null
    }
}

internal fun loadSavedHostsFromPrefs(prefs: android.content.SharedPreferences): List<HostProfile> {
    val raw = prefs.getString("saved_hosts_json", null) ?: return emptyList()
    var needsMigration = false
    val loaded = runCatching {
        val arr = JSONArray(raw)
        buildList {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val u = obj.optString("url").trim()
                if (u.isEmpty()) continue
                val storedToken = obj.optString("token").takeIf { it.isNotBlank() }
                if (storedToken != null && !TokenCipher.isEncrypted(storedToken)) {
                    needsMigration = true
                }
                add(
                    HostProfile(
                        name = obj.optString("name").ifBlank { "Redstart" },
                        url = u,
                        cwd = obj.optString("cwd").ifBlank { "." },
                        token = TokenCipher.decrypt(storedToken),
                    ),
                )
            }
        }
    }.getOrDefault(emptyList())
    if (needsMigration && loaded.isNotEmpty()) {
        saveHostProfilesToPrefs(prefs, loaded)
    }
    return loaded
}

internal fun saveHostProfilesToPrefs(prefs: android.content.SharedPreferences, hosts: List<HostProfile>) {
    val arr = JSONArray()
    hosts.take(10).forEach { h ->
        arr.put(
            JSONObject().apply {
                put("name", h.name)
                put("url", h.url)
                put("cwd", h.cwd)
                val encToken = TokenCipher.encrypt(h.token)
                if (!encToken.isNullOrBlank()) put("token", encToken)
            },
        )
    }
    prefs.edit().putString("saved_hosts_json", arr.toString()).apply()
}
