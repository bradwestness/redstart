package cc.westness.redstart

import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject

data class PendingHumanOpUi(
    val id: String,
    val kind: String,
    val inputKind: String? = null,
    val title: String,
    val prompt: String,
    val options: List<String> = emptyList(),
    val op: String? = null,
    val target: String? = null,
    val scope: String? = null,
    val reason: String? = null,
    val commandPreview: String? = null,
    val hostName: String = "this host",
    val createdAt: Long = 0L,
    val expiresAt: Long = 0L,
) {
    val isHomelabOp: Boolean get() = kind == "homelab_op"
    val isMediaInput: Boolean get() = inputKind == "photo" || inputKind == "document_scan"
}

data class HumanOpReplyPayload(
    val approved: Boolean,
    val text: String? = null,
    val selectedOption: String? = null,
    val attachmentPath: String? = null,
    val mimeType: String? = null,
) {
    fun toJson(): JSONObject = JSONObject().apply {
        put("approved", approved)
        if (!text.isNullOrBlank()) put("text", text)
        if (!selectedOption.isNullOrBlank()) put("selected_option", selectedOption)
        if (!attachmentPath.isNullOrBlank()) put("attachment_path", attachmentPath)
        if (!mimeType.isNullOrBlank()) put("mime_type", mimeType)
    }
}

data class UploadedAttachmentResult(
    val path: String,
    val mimeType: String,
)

enum class HumanOpRespondResult {
    DELIVERED,
    NOT_FOUND,
    FAILED,
}

private const val MAX_RESOLVED_HUMAN_OP_IDS = 128

fun recordResolvedHumanOpId(
    resolvedIds: List<String>,
    opId: String,
): List<String> {
    val id = opId.trim()
    if (id.isEmpty()) return resolvedIds
    val updated = resolvedIds.filterNot { it == id } + id
    return if (updated.size > MAX_RESOLVED_HUMAN_OP_IDS) {
        updated.takeLast(MAX_RESOLVED_HUMAN_OP_IDS)
    } else {
        updated
    }
}

fun reconcilePendingHumanOps(
    current: List<PendingHumanOpUi>,
    serverPending: List<PendingHumanOpUi>,
    knownIdsBeforeFetch: Set<String> = current.mapTo(mutableSetOf()) { it.id },
    resolvedIds: Collection<String> = emptySet(),
): List<PendingHumanOpUi> {
    val resolvedSet = if (resolvedIds is Set<String>) resolvedIds else resolvedIds.toSet()
    val filteredServer = serverPending.filterNot { it.id in resolvedSet }
    val liveById = filteredServer.associateBy { it.id }
    val newlyArrived = current.filter {
        it.id !in knownIdsBeforeFetch && it.id !in liveById && it.id !in resolvedSet
    }
    return (filteredServer + newlyArrived).distinctBy { it.id }
}

fun removePendingHumanOp(
    current: List<PendingHumanOpUi>,
    opId: String,
): List<PendingHumanOpUi> = current.filterNot { it.id == opId }

fun dismissPendingHumanOpInState(
    state: RedstartUiState,
    opId: String,
): RedstartUiState = state.copy(
    pendingHumanOps = removePendingHumanOp(state.pendingHumanOps, opId),
    resolvedHumanOpIds = recordResolvedHumanOpId(state.resolvedHumanOpIds, opId),
)

fun reconcilePendingHumanOpsInState(
    state: RedstartUiState,
    url: String,
    serverPending: List<PendingHumanOpUi>,
    beforeIds: Set<String>,
): RedstartUiState {
    if (state.url != url) return state
    val liveIds = serverPending.mapTo(mutableSetOf()) { it.id }
    val prunedIds = beforeIds.filterNot { it in liveIds }
    val updatedResolved = prunedIds.fold(state.resolvedHumanOpIds, ::recordResolvedHumanOpId)
    return state.copy(
        pendingHumanOps = reconcilePendingHumanOps(
            current = state.pendingHumanOps,
            serverPending = serverPending,
            knownIdsBeforeFetch = beforeIds,
            resolvedIds = updatedResolved,
        ),
        resolvedHumanOpIds = updatedResolved,
    )
}

internal fun isDefinitiveOpNotFoundBody(body: String): Boolean {
    val trimmed = body.trim()
    if (!trimmed.startsWith("{")) return false
    val err = runCatching { JSONObject(trimmed).optString("error") }.getOrNull().orEmpty()
    return err.contains("no active pending prompt", ignoreCase = true)
}

internal fun resolveRespondAttempts(attempts: List<Pair<Int, String>>): HumanOpRespondResult {
    var sawNotFound = false
    for ((code, body) in attempts) {
        if (code in 200..299) return HumanOpRespondResult.DELIVERED
        if (code == 404 || code == 410) {
            sawNotFound = true
            if (isDefinitiveOpNotFoundBody(body)) return HumanOpRespondResult.NOT_FOUND
        }
    }
    return if (sawNotFound) HumanOpRespondResult.NOT_FOUND else HumanOpRespondResult.FAILED
}

fun parsePendingHumanOp(obj: JSONObject): PendingHumanOpUi? {
    val id = obj.optString("id").trim()
    if (id.isEmpty()) return null
    val action = obj.optString("action").trim()
    val rawKind = obj.optString("kind").trim()
    val kind = when {
        rawKind == "homelab_op" || action == "homelab_op_approval" -> "homelab_op"
        rawKind == "phone_input" || action == "request_phone_input" -> "phone_input"
        else -> return null
    }
    val defaultTitle = if (kind == "homelab_op") "Approve Homelab Operation" else "Agent Input Request"
    val title = obj.optString("title").trim().ifBlank { defaultTitle }
    val prompt = obj.optString("prompt").trim().ifBlank { obj.optString("reason").trim() }
    val optionsArr = obj.optJSONArray("options")
    val options = buildList {
        if (optionsArr != null) {
            for (i in 0 until optionsArr.length()) {
                val label = optionsArr.optString(i).trim()
                if (label.isNotEmpty()) add(label)
            }
        }
    }
    return PendingHumanOpUi(
        id = id,
        kind = kind,
        inputKind = obj.optString("input_kind").trim().ifBlank { null },
        title = title,
        prompt = prompt,
        options = options,
        op = obj.optString("op").trim().ifBlank { null },
        target = obj.optString("target").trim().ifBlank { null },
        scope = obj.optString("scope").trim().ifBlank { null },
        reason = obj.optString("reason").trim().ifBlank { null },
        commandPreview = obj.optString("command_preview").trim().ifBlank { null },
        hostName = obj.optString("host_name").trim().ifBlank { "this host" },
        createdAt = obj.optLong("created_at", 0L),
        expiresAt = obj.optLong("expires_at", 0L),
    )
}

fun parsePendingHumanOpsResponse(obj: JSONObject): List<PendingHumanOpUi> {
    val arr = obj.optJSONArray("pending") ?: return emptyList()
    return buildList {
        for (i in 0 until arr.length()) {
            arr.optJSONObject(i)?.let(::parsePendingHumanOp)?.let(::add)
        }
    }
}

internal object FleetOpsApiClient {
    private const val CONNECT_TIMEOUT_MS = 4_000
    private const val READ_TIMEOUT_MS = 12_000
    private const val MAX_RESPONSE_BYTES = 256 * 1024

    suspend fun fetchPendingOps(wsUrl: String, token: String?): List<PendingHumanOpUi>? =
        withContext(Dispatchers.IO) {
            for (endpoint in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/fleet/ops/pending")) {
                val res = runCatching { executeGet(endpoint, token) }.getOrNull() ?: continue
                if (res.first in 200..299) {
                    val obj = runCatching { JSONObject(res.second) }.getOrNull() ?: continue
                    return@withContext parsePendingHumanOpsResponse(obj)
                }
            }
            null
        }

    suspend fun respondPendingOp(
        wsUrl: String,
        token: String?,
        opId: String,
        payload: HumanOpReplyPayload,
    ): HumanOpRespondResult = withContext(Dispatchers.IO) {
        val encId = URLEncoder.encode(opId, "UTF-8")
        val bodyBytes = payload.toJson().toString().toByteArray(Charsets.UTF_8)
        val attempts = mutableListOf<Pair<Int, String>>()
        for (endpoint in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/fleet/ops/$encId/respond")) {
            val res = runCatching {
                executePost(endpoint, token, "application/json", bodyBytes)
            }.getOrNull() ?: continue
            attempts.add(res)
            if (res.first in 200..299) return@withContext HumanOpRespondResult.DELIVERED
            if ((res.first == 404 || res.first == 410) && isDefinitiveOpNotFoundBody(res.second)) {
                return@withContext HumanOpRespondResult.NOT_FOUND
            }
        }
        resolveRespondAttempts(attempts)
    }

    suspend fun uploadImageBytes(
        wsUrl: String,
        token: String?,
        filename: String,
        mimeType: String,
        bytes: ByteArray,
    ): UploadedAttachmentResult? = withContext(Dispatchers.IO) {
        val encName = URLEncoder.encode(filename, "UTF-8")
        for (endpoint in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/uploads?filename=$encName")) {
            val res = runCatching {
                executePost(endpoint, token, mimeType, bytes)
            }.getOrNull() ?: continue
            if (res.first in 200..299) {
                val obj = runCatching { JSONObject(res.second) }.getOrNull() ?: continue
                val path = obj.optString("path").trim()
                if (path.isNotEmpty()) {
                    val mime = obj.optString("mime_type").trim().ifBlank { mimeType }
                    return@withContext UploadedAttachmentResult(path = path, mimeType = mime)
                }
            }
        }
        null
    }

    private fun executeGet(endpoint: String, token: String?): Pair<Int, String> {
        val conn = openConnection(endpoint, "GET", token)
        return try {
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            code to readBoundedString(stream)
        } finally {
            conn.disconnect()
        }
    }

    private fun executePost(
        endpoint: String,
        token: String?,
        contentType: String,
        body: ByteArray,
    ): Pair<Int, String> {
        val conn = openConnection(endpoint, "POST", token)
        return try {
            conn.doOutput = true
            conn.setRequestProperty("Content-Type", contentType)
            conn.setFixedLengthStreamingMode(body.size)
            conn.outputStream.use { it.write(body) }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            code to readBoundedString(stream)
        } finally {
            conn.disconnect()
        }
    }

    private fun openConnection(endpoint: String, method: String, token: String?): HttpURLConnection =
        (URL(endpoint).openConnection() as HttpURLConnection).apply {
            requestMethod = method
            instanceFollowRedirects = false
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = READ_TIMEOUT_MS
            if (!token.isNullOrBlank()) {
                setRequestProperty("Authorization", "Bearer $token")
            }
        }

    private fun readBoundedString(stream: InputStream?): String {
        if (stream == null) return ""
        val out = ByteArrayOutputStream()
        val buf = ByteArray(4096)
        var total = 0
        stream.use { input ->
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                val allowed = (MAX_RESPONSE_BYTES - total).coerceAtLeast(0)
                if (allowed == 0) break
                out.write(buf, 0, minOf(n, allowed))
                total += minOf(n, allowed)
            }
        }
        return out.toString(Charsets.UTF_8.name())
    }
}
