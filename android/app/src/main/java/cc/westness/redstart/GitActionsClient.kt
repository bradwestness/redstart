package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.ConnectException
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.net.URLEncoder
import java.net.UnknownHostException

data class GitBranchEntryUi(
    val name: String,
    val isCurrent: Boolean,
    val upstream: String?,
    val ahead: Int,
    val behind: Int,
)

data class GitStashEntryUi(
    val refName: String,
    val index: Int,
    val message: String,
    val age: String,
)

data class GitRepoMetaUi(
    val isRepo: Boolean,
    val repoRoot: String?,
    val branch: String?,
    val detached: Boolean,
    val upstream: String?,
    val remotes: List<String>,
    val ahead: Int,
    val behind: Int,
    val branches: List<GitBranchEntryUi>,
    val stashes: List<GitStashEntryUi>,
    val stagedCount: Int,
    val unstagedCount: Int,
    val untrackedCount: Int,
)

data class RemoteActionUrlUi(
    val url: String,
    val label: String,
)

data class GitActionResultUi(
    val ok: Boolean,
    val action: String,
    val summary: String,
    val output: String,
    val remoteUrls: List<RemoteActionUrlUi>,
)

sealed interface GitStatusPollResult {
    data object NotModified : GitStatusPollResult
    data class Updated(val status: GitStatusUi, val etag: String?) : GitStatusPollResult
    data object Error : GitStatusPollResult
}

data class GitActionsApi(
    val fetchMeta: (wsUrl: String, token: String?, cwd: String) -> Result<GitRepoMetaUi> =
        GitActionsClient::fetchMeta,
    val stage: (wsUrl: String, token: String?, cwd: String, paths: List<String>, all: Boolean) -> Result<GitActionResultUi> =
        GitActionsClient::stage,
    val unstage: (wsUrl: String, token: String?, cwd: String, paths: List<String>, all: Boolean) -> Result<GitActionResultUi> =
        GitActionsClient::unstage,
    val discard: (wsUrl: String, token: String?, cwd: String, paths: List<String>) -> Result<GitActionResultUi> =
        GitActionsClient::discard,
    val commit: (wsUrl: String, token: String?, cwd: String, message: String, stageAll: Boolean) -> Result<GitActionResultUi> =
        GitActionsClient::commit,
    val stash: (
        wsUrl: String,
        token: String?,
        cwd: String,
        action: String,
        message: String?,
        includeUntracked: Boolean,
        stashRef: String?,
        confirmed: Boolean,
    ) -> Result<GitActionResultUi> = GitActionsClient::stash,
    val branch: (wsUrl: String, token: String?, cwd: String, action: String, name: String) -> Result<GitActionResultUi> =
        GitActionsClient::branch,
    val sync: (
        wsUrl: String,
        token: String?,
        cwd: String,
        action: String,
        remote: String?,
        setUpstream: Boolean,
        confirmed: Boolean,
    ) -> Result<GitActionResultUi> = GitActionsClient::sync,
    val pollGitStatus: (
        wsUrl: String,
        token: String?,
        cwd: String,
        lastEtag: String?,
    ) -> GitStatusPollResult = GitActionsClient::pollGitStatus,
)

data class GitActionsHost(
    val wsUrl: String,
    val token: String?,
    val cwd: String,
    val onRefresh: () -> Unit,
    val api: GitActionsApi = GitActionsApi(),
    val coordinator: GitActionsCoordinator? = null,
)

internal fun isSafeRemoteActionUrl(rawUrl: String): Boolean {
    val trimmed = rawUrl.trim()
    if (trimmed.isEmpty()) return false
    val uri = runCatching { URI(trimmed) }.getOrNull() ?: return false
    val scheme = uri.scheme?.lowercase() ?: return false
    val host = uri.host?.lowercase()?.takeIf { it.isNotBlank() } ?: return false
    if (!uri.rawUserInfo.isNullOrEmpty()) return false
    return when (scheme) {
        "https" -> true
        "http" -> host == "localhost" || host == "127.0.0.1" || host == "::1" || host == "[::1]"
        else -> false
    }
}

internal object GitActionsClient {
    private const val MAX_RESPONSE_BYTES = 256 * 1024
    private const val LOCAL_TIMEOUT_MS = 18_000
    private const val NETWORK_TIMEOUT_MS = 48_000
    private const val HTTP_OK_START = 200
    private const val HTTP_OK_END = 299
    private const val HTTP_NOT_MODIFIED = 304
    private const val HTTP_NOT_FOUND = 404
    private const val POLL_TIMEOUT_MS = 8_000

    private fun parseBranches(arr: JSONArray?): List<GitBranchEntryUi> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val b = arr.optJSONObject(i) ?: continue
                val name = b.optString("name", "").trim()
                if (name.isEmpty()) continue
                add(
                    GitBranchEntryUi(
                        name = name,
                        isCurrent = b.optBoolean("is_current", false),
                        upstream = b.optString("upstream", "").trim().ifEmpty { null },
                        ahead = b.optInt("ahead", 0),
                        behind = b.optInt("behind", 0),
                    ),
                )
            }
        }
    }

    private fun parseStashes(arr: JSONArray?): List<GitStashEntryUi> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val s = arr.optJSONObject(i) ?: continue
                val refName = s.optString("ref_name", "").trim()
                if (refName.isEmpty()) continue
                add(
                    GitStashEntryUi(
                        refName = refName,
                        index = s.optInt("index", i),
                        message = s.optString("message", "").trim(),
                        age = s.optString("age", "").trim(),
                    ),
                )
            }
        }
    }

    fun parseRepoMeta(obj: JSONObject): GitRepoMetaUi {
        val remotesArr = obj.optJSONArray("remotes")
        val remotes = buildList {
            if (remotesArr != null) {
                for (i in 0 until remotesArr.length()) {
                    remotesArr.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let(::add)
                }
            }
        }
        return GitRepoMetaUi(
            isRepo = obj.optBoolean("is_repo", false),
            repoRoot = obj.optString("repo_root", "").trim().ifEmpty { null },
            branch = obj.optString("branch", "").trim().ifEmpty { null },
            detached = obj.optBoolean("detached", false),
            upstream = obj.optString("upstream", "").trim().ifEmpty { null },
            remotes = remotes,
            ahead = obj.optInt("ahead", 0),
            behind = obj.optInt("behind", 0),
            branches = parseBranches(obj.optJSONArray("branches")),
            stashes = parseStashes(obj.optJSONArray("stashes")),
            stagedCount = obj.optInt("staged_count", 0),
            unstagedCount = obj.optInt("unstaged_count", 0),
            untrackedCount = obj.optInt("untracked_count", 0),
        )
    }

    fun parseActionResult(obj: JSONObject): GitActionResultUi {
        val urlsArr = obj.optJSONArray("remote_urls")
        val urls = buildList {
            if (urlsArr != null) {
                for (i in 0 until urlsArr.length()) {
                    val u = urlsArr.optJSONObject(i) ?: continue
                    val url = u.optString("url", "").trim()
                    if (!isSafeRemoteActionUrl(url)) continue
                    val label = u.optString("label", "").trim().ifEmpty { "Open Pull Request" }
                    add(RemoteActionUrlUi(url = url, label = label))
                }
            }
        }
        return GitActionResultUi(
            ok = obj.optBoolean("ok", true),
            action = obj.optString("action", ""),
            summary = obj.optString("summary", "Git action completed."),
            output = obj.optString("output", ""),
            remoteUrls = urls,
        )
    }

    fun parseGitStatusJson(obj: JSONObject): GitStatusUi {
        val arr = obj.optJSONArray("files")
        val files = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val o = arr.optJSONObject(i) ?: continue
                    val path = o.optString("path", "")
                    if (path.isBlank()) continue
                    add(
                        GitFileChangeUi(
                            path = path,
                            status = o.optString("status", "M"),
                            staged = o.optBoolean("staged", false),
                            added = o.optInt("added", 0),
                            removed = o.optInt("removed", 0),
                            binary = o.optBoolean("binary", false),
                            oldPath = o.optString("old_path", "").trim().ifEmpty { null },
                            indexStatus = o.optString("index_status", "").trim().ifEmpty { null },
                            worktreeStatus = o.optString("worktree_status", "").trim().ifEmpty { null },
                        ),
                    )
                }
            }
        }
        return GitStatusUi(
            isRepo = obj.optBoolean("is_repo", false),
            branch = obj.optString("branch", "").trim().ifEmpty { null },
            ahead = obj.optInt("ahead", 0),
            behind = obj.optInt("behind", 0),
            files = files,
        )
    }

    fun pollGitStatus(
        wsUrl: String,
        token: String?,
        cwd: String,
        lastEtag: String?,
    ): GitStatusPollResult {
        val qs = "cwd=${URLEncoder.encode(cwd.trim(), "UTF-8")}"
        for (base in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/workspace/git")) {
            val res = pollGitStatusOnce("$base?$qs", token, lastEtag)
            if (res != null) return res
        }
        return GitStatusPollResult.Error
    }

    private fun pollGitStatusOnce(
        url: String,
        token: String?,
        lastEtag: String?,
    ): GitStatusPollResult? = runCatching {
        val conn = (URL(url).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = 4000
            readTimeout = POLL_TIMEOUT_MS
            instanceFollowRedirects = false
            setRequestProperty("Accept", "application/json")
            if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
            if (!lastEtag.isNullOrBlank()) setRequestProperty("If-None-Match", lastEtag)
        }
        try {
            val code = conn.responseCode
            when {
                code == HTTP_NOT_MODIFIED -> GitStatusPollResult.NotModified
                code in HTTP_OK_START..HTTP_OK_END -> {
                    val text = conn.inputStream?.use { String(readBounded(it), Charsets.UTF_8) }.orEmpty()
                    val etag = conn.getHeaderField("ETag")?.trim()?.takeIf { it.isNotEmpty() }
                    GitStatusPollResult.Updated(parseGitStatusJson(JSONObject(text.ifBlank { "{}" })), etag)
                }
                code == HTTP_NOT_FOUND -> null
                else -> GitStatusPollResult.Error
            }
        } finally {
            conn.disconnect()
        }
    }.getOrNull()

    fun fetchMeta(wsUrl: String, token: String?, cwd: String): Result<GitRepoMetaUi> {
        val q = "cwd=${URLEncoder.encode(cwd.trim(), "UTF-8")}"
        val obj = WorkspaceClient.getJson(wsUrl, token, "/workspace/git/meta", q, readTimeoutMs = LOCAL_TIMEOUT_MS)
            ?: return Result.failure(IllegalStateException("Could not load repository metadata."))
        return Result.success(parseRepoMeta(obj))
    }

    fun stage(wsUrl: String, token: String?, cwd: String, paths: List<String>, all: Boolean): Result<GitActionResultUi> {
        val payload = JSONObject().apply {
            put("cwd", cwd.trim())
            put("all", all)
            if (paths.isNotEmpty()) put("paths", JSONArray(paths))
        }
        return postAction(wsUrl, token, "/workspace/git/stage", payload, LOCAL_TIMEOUT_MS)
    }

    fun unstage(wsUrl: String, token: String?, cwd: String, paths: List<String>, all: Boolean): Result<GitActionResultUi> {
        val payload = JSONObject().apply {
            put("cwd", cwd.trim())
            put("all", all)
            if (paths.isNotEmpty()) put("paths", JSONArray(paths))
        }
        return postAction(wsUrl, token, "/workspace/git/unstage", payload, LOCAL_TIMEOUT_MS)
    }

    fun discard(wsUrl: String, token: String?, cwd: String, paths: List<String>): Result<GitActionResultUi> {
        val payload = JSONObject().apply {
            put("cwd", cwd.trim())
            put("paths", JSONArray(paths))
            put("confirmed", true)
        }
        return postAction(wsUrl, token, "/workspace/git/discard", payload, LOCAL_TIMEOUT_MS)
    }

    fun commit(wsUrl: String, token: String?, cwd: String, message: String, stageAll: Boolean): Result<GitActionResultUi> {
        val payload = JSONObject().apply {
            put("cwd", cwd.trim())
            put("message", message)
            put("stage_all", stageAll)
        }
        return postAction(wsUrl, token, "/workspace/git/commit", payload, LOCAL_TIMEOUT_MS)
    }

    @Suppress("LongParameterList")
    fun stash(
        wsUrl: String,
        token: String?,
        cwd: String,
        action: String,
        message: String? = null,
        includeUntracked: Boolean = true,
        stashRef: String? = null,
        confirmed: Boolean = false,
    ): Result<GitActionResultUi> {
        val payload = JSONObject().apply {
            put("cwd", cwd.trim())
            put("action", action)
            message?.trim()?.takeIf { it.isNotEmpty() }?.let { put("message", it) }
            put("include_untracked", includeUntracked)
            stashRef?.trim()?.takeIf { it.isNotEmpty() }?.let { put("stash_ref", it) }
            put("confirmed", confirmed)
        }
        return postAction(wsUrl, token, "/workspace/git/stash", payload, LOCAL_TIMEOUT_MS)
    }

    fun branch(wsUrl: String, token: String?, cwd: String, action: String, name: String): Result<GitActionResultUi> {
        val payload = JSONObject().apply {
            put("cwd", cwd.trim())
            put("action", action)
            put("name", name.trim())
        }
        return postAction(wsUrl, token, "/workspace/git/branch", payload, LOCAL_TIMEOUT_MS)
    }

    @Suppress("LongParameterList")
    fun sync(
        wsUrl: String,
        token: String?,
        cwd: String,
        action: String,
        remote: String? = null,
        setUpstream: Boolean = false,
        confirmed: Boolean = false,
    ): Result<GitActionResultUi> {
        val payload = JSONObject().apply {
            put("cwd", cwd.trim())
            put("action", action)
            remote?.trim()?.takeIf { it.isNotEmpty() }?.let { put("remote", it) }
            put("set_upstream", setUpstream)
            put("confirmed", confirmed)
        }
        return postAction(wsUrl, token, "/workspace/git/sync", payload, NETWORK_TIMEOUT_MS)
    }

    private fun readBounded(stream: InputStream): ByteArray {
        val buf = ByteArrayOutputStream()
        val chunk = ByteArray(4096)
        var total = 0
        while (total < MAX_RESPONSE_BYTES) {
            val n = stream.read(chunk)
            if (n <= 0) break
            val take = minOf(n, MAX_RESPONSE_BYTES - total)
            buf.write(chunk, 0, take)
            total += take
        }
        return buf.toByteArray()
    }

    private sealed interface PostAttemptOutcome {
        data class Success(val result: GitActionResultUi) : PostAttemptOutcome
        data class TerminalFailure(val message: String, val cause: Throwable? = null) : PostAttemptOutcome
        data class RetryableFallback(val message: String) : PostAttemptOutcome
    }

    private fun postOnce(
        url: String,
        token: String?,
        bodyBytes: ByteArray,
        readTimeoutMs: Int,
    ): PostAttemptOutcome {
        var requestSent = false
        val attempt = runCatching {
            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                connectTimeout = 5000
                readTimeout = readTimeoutMs
                instanceFollowRedirects = false
                doOutput = true
                setRequestProperty("Accept", "application/json")
                setRequestProperty("Content-Type", "application/json")
                if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
            }
            try {
                conn.outputStream.use { out ->
                    requestSent = true
                    out.write(bodyBytes)
                    out.flush()
                }
                val code = conn.responseCode
                val stream = if (code in HTTP_OK_START..HTTP_OK_END) conn.inputStream else conn.errorStream
                val text = stream?.use { String(readBounded(it), Charsets.UTF_8) }.orEmpty()
                if (code in HTTP_OK_START..HTTP_OK_END) {
                    return PostAttemptOutcome.Success(parseActionResult(JSONObject(text.ifBlank { "{}" })))
                }
                val serverMsg = runCatching { JSONObject(text).optString("error", "") }.getOrNull()
                    ?.takeIf { it.isNotBlank() }
                val errMsg = serverMsg ?: "Request failed (HTTP $code)"
                if (code == HTTP_NOT_FOUND) {
                    PostAttemptOutcome.RetryableFallback(errMsg)
                } else {
                    PostAttemptOutcome.TerminalFailure(errMsg)
                }
            } finally {
                conn.disconnect()
            }
        }
        return attempt.getOrElse { err ->
            val errMsg = err.message?.takeIf { it.isNotBlank() } ?: "Unable to reach host"
            val canFallback = !requestSent && (err is ConnectException || err is UnknownHostException)
            if (canFallback) {
                PostAttemptOutcome.RetryableFallback(errMsg)
            } else {
                PostAttemptOutcome.TerminalFailure(errMsg, err)
            }
        }
    }

    internal fun postAction(
        wsUrl: String,
        token: String?,
        endpoint: String,
        payload: JSONObject,
        readTimeoutMs: Int,
    ): Result<GitActionResultUi> {
        var lastErr = "Unable to reach host"
        val bodyBytes = payload.toString().toByteArray(Charsets.UTF_8)
        for (url in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
            when (val outcome = postOnce(url, token, bodyBytes, readTimeoutMs)) {
                is PostAttemptOutcome.Success -> return Result.success(outcome.result)
                is PostAttemptOutcome.TerminalFailure ->
                    return Result.failure(IllegalStateException(outcome.message, outcome.cause))
                is PostAttemptOutcome.RetryableFallback -> lastErr = outcome.message
            }
        }
        return Result.failure(IllegalStateException(lastErr))
    }
}
