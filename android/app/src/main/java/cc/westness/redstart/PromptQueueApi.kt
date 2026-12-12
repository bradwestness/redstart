package cc.westness.redstart

import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.util.Base64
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

internal data class TakenQueuedPrompt(
    val text: String,
    val images: List<PendingImageAttachment>,
    val resources: List<PromptResourceAttachment>,
)

internal sealed interface TakeQueuedPromptResult {
    data class Taken(val prompt: TakenQueuedPrompt) : TakeQueuedPromptResult
    data object NotFound : TakeQueuedPromptResult
    data object Failed : TakeQueuedPromptResult
}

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

    internal fun buildPromptBlocksJson(req: EnqueuePromptPayload): JSONArray {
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
            blocks.put(encodeResourceBlock(res))
        }
        if (req.text.isNotBlank()) {
            blocks.put(
                JSONObject().apply {
                    put("type", "text")
                    put("text", req.text)
                },
            )
        }
        return blocks
    }

    private fun encodeResourceBlock(res: PromptResourceAttachment): JSONObject =
        if (res.text != null) {
            JSONObject().apply {
                put("type", "resource")
                put(
                    "resource",
                    JSONObject().apply {
                        put("uri", res.uri)
                        res.mimeType?.let { put("mimeType", it) }
                        put("text", res.text)
                    },
                )
            }
        } else {
            JSONObject().apply {
                put("type", "resource_link")
                put("uri", res.uri)
                put("name", res.name ?: res.uri)
                res.mimeType?.let { put("mimeType", it) }
            }
        }

    fun enqueuePrompt(wsUrl: String, token: String?, req: EnqueuePromptPayload): String? {
        val blocks = buildPromptBlocksJson(req)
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

    internal fun parseTakenQueuedPromptJson(raw: String): TakenQueuedPrompt? {
        val obj = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val topText = if (obj.isNull("text")) "" else obj.optString("text", "")
        val blocksArr = parseBlocksArray(obj)
        val images = mutableListOf<PendingImageAttachment>()
        val resources = mutableListOf<PromptResourceAttachment>()
        val fallbackTexts = mutableListOf<String>()
        if (blocksArr != null) {
            for (i in 0 until blocksArr.length()) {
                val block = blocksArr.optJSONObject(i) ?: continue
                parseTakenBlock(block, images, resources, fallbackTexts)
            }
        }
        val resolvedText = topText.ifBlank { fallbackTexts.joinToString("\n") }
        return TakenQueuedPrompt(text = resolvedText, images = images, resources = resources)
    }

    private fun parseBlocksArray(obj: JSONObject): JSONArray? {
        val rawBlocks = if (obj.isNull("blocks_json")) "" else obj.optString("blocks_json", "")
        if (rawBlocks.isNotBlank()) {
            return runCatching { JSONArray(rawBlocks) }.getOrNull()
        }
        return obj.optJSONArray("blocks")
    }

    private fun parseTakenBlock(
        block: JSONObject,
        images: MutableList<PendingImageAttachment>,
        resources: MutableList<PromptResourceAttachment>,
        fallbackTexts: MutableList<String>,
    ) {
        when (block.optString("type", "").trim()) {
            "image" -> {
                val data = if (block.isNull("data")) "" else block.optString("data", "")
                if (data.isBlank()) return
                val mime = block.optCleanString("mimeType") ?: "image/jpeg"
                val bytes = runCatching { Base64.getDecoder().decode(data) }.getOrDefault(ByteArray(0))
                images.add(
                    PendingImageAttachment(
                        mimeType = mime,
                        dataBase64 = data,
                        previewBytes = bytes,
                        label = "Image ${images.size + 1}",
                    ),
                )
            }
            "resource" -> {
                val inner = block.optJSONObject("resource") ?: return
                val uri = inner.optCleanString("uri") ?: return
                val text = if (inner.isNull("text")) null else inner.optString("text", "")
                resources.add(PromptResourceAttachment(uri = uri, name = null, mimeType = inner.optCleanString("mimeType"), text = text))
            }
            "resource_link" -> {
                val uri = block.optCleanString("uri") ?: return
                resources.add(
                    PromptResourceAttachment(
                        uri = uri,
                        name = block.optCleanString("name"),
                        mimeType = block.optCleanString("mimeType"),
                        text = null,
                    ),
                )
            }
            "text" -> {
                val txt = if (block.isNull("text")) "" else block.optString("text", "")
                if (txt.isNotBlank()) fallbackTexts.add(txt)
            }
        }
    }

    fun takeQueuedPrompt(wsUrl: String, token: String?, id: String): TakeQueuedPromptResult {
        val encId = ServerUrlResolver.encodePathSegment(id)
        var sawNotFound = false
        for (base in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/queue/$encId")) {
            val attempt = executeTakeAttempt(base, token)
            when (attempt) {
                is TakeAttempt.Success -> return parseTakenQueuedPromptJson(attempt.body)
                    ?.let { TakeQueuedPromptResult.Taken(it) }
                    ?: TakeQueuedPromptResult.Failed
                TakeAttempt.AuthRejected -> return TakeQueuedPromptResult.Failed
                TakeAttempt.NotFound -> sawNotFound = true
                TakeAttempt.Error -> Unit
            }
        }
        return if (sawNotFound) TakeQueuedPromptResult.NotFound else TakeQueuedPromptResult.Failed
    }

    private sealed interface TakeAttempt {
        data class Success(val body: String) : TakeAttempt
        data object NotFound : TakeAttempt
        data object AuthRejected : TakeAttempt
        data object Error : TakeAttempt
    }

    private fun executeTakeAttempt(fullUrl: String, token: String?): TakeAttempt = runCatching {
        val conn = (URL(fullUrl).openConnection() as HttpURLConnection).apply {
            requestMethod = "DELETE"
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = READ_TIMEOUT_MS
            instanceFollowRedirects = false
            if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
        }
        try {
            when (conn.responseCode) {
                in 200..299 -> TakeAttempt.Success(conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() })
                404 -> TakeAttempt.NotFound
                401, 403 -> TakeAttempt.AuthRejected
                else -> TakeAttempt.Error
            }
        } finally {
            conn.disconnect()
        }
    }.getOrDefault(TakeAttempt.Error)

    private fun JSONObject.optCleanString(key: String): String? =
        if (isNull(key)) null else optString(key, "").takeIf { it.isNotBlank() }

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
