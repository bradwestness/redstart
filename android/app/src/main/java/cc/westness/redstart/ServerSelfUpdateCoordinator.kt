package cc.westness.redstart

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.atomic.AtomicLong

data class ServerUpdateCheckUi(
    val eligible: Boolean,
    val currentVersion: String,
    val latestVersion: String?,
    val latestTag: String?,
    val updateAvailable: Boolean,
    val assetAvailable: Boolean = true,
    val reason: String?,
)

sealed interface ServerUpdateCheckOutcome {
    data class Checked(val result: ServerUpdateCheckUi) : ServerUpdateCheckOutcome
    data class Failed(val error: String) : ServerUpdateCheckOutcome
}

data class ServerUpdateApplyUi(
    val updated: Boolean,
    val restarting: Boolean,
    val fromVersion: String,
    val toVersion: String,
    val tag: String,
    val message: String,
)

sealed interface ServerUpdateOutcome {
    data class Applied(val result: ServerUpdateApplyUi) : ServerUpdateOutcome
    data class Failed(val error: String) : ServerUpdateOutcome
}

sealed interface ServerHealthProbe {
    data class Reachable(val serverVersion: String?) : ServerHealthProbe
    data object Unreachable : ServerHealthProbe
}

internal interface ServerSelfUpdateTransport {
    fun checkForUpdate(wsUrl: String, token: String?): ServerUpdateCheckOutcome
    fun checkForUpdate(wsUrl: String, token: String?, force: Boolean): ServerUpdateCheckOutcome =
        checkForUpdate(wsUrl, token)
    fun triggerSelfUpdate(wsUrl: String, token: String?): ServerUpdateOutcome
    fun probeHealth(wsUrl: String, token: String?): ServerHealthProbe
}

internal object ServerSelfUpdateApi : ServerSelfUpdateTransport {
    private const val CONNECT_TIMEOUT_MS = 5_000
    private const val CHECK_TIMEOUT_MS = 15_000
    private const val UPDATE_TIMEOUT_MS = 105_000
    private const val HEALTH_TIMEOUT_MS = 4_000
    private const val MAX_RESPONSE_BYTES = 64 * 1024

    override fun checkForUpdate(wsUrl: String, token: String?): ServerUpdateCheckOutcome =
        checkForUpdate(wsUrl, token, force = false)

    override fun checkForUpdate(
        wsUrl: String,
        token: String?,
        force: Boolean,
    ): ServerUpdateCheckOutcome {
        if (wsUrl.isBlank()) return ServerUpdateCheckOutcome.Failed("No host URL configured.")
        var lastError = "Could not check for updates."
        val path = if (force) "/api/server/update/check?force=1" else "/api/server/update/check"
        for (endpoint in ServerUrlResolver.candidateHttpEndpoints(wsUrl, path)) {
            val attempt = runCatching { executeGet(endpoint, token, CHECK_TIMEOUT_MS) }
            val result = attempt.getOrNull()
            if (result != null) {
                val parsed = interpretCheckResponse(result.first, result.second)
                if (parsed != null) return parsed
                lastError = "Update check failed (HTTP ${result.first})."
            } else {
                lastError = attempt.exceptionOrNull()?.message?.takeIf { it.isNotBlank() } ?: lastError
            }
        }
        return ServerUpdateCheckOutcome.Failed(lastError)
    }

    override fun triggerSelfUpdate(wsUrl: String, token: String?): ServerUpdateOutcome {
        if (wsUrl.isBlank()) return ServerUpdateOutcome.Failed("No host URL configured.")
        var lastError = "Failed contacting host server."
        for (endpoint in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/server/update")) {
            val attempt = runCatching { executePost(endpoint, token) }
            val result = attempt.getOrNull()
            if (result != null) {
                val parsed = interpretPostResponse(result.first, result.second)
                if (parsed != null) return parsed
                lastError = "Server returned HTTP ${result.first}."
            } else {
                lastError = attempt.exceptionOrNull()?.message?.takeIf { it.isNotBlank() } ?: lastError
            }
        }
        return ServerUpdateOutcome.Failed(lastError)
    }

    override fun probeHealth(wsUrl: String, token: String?): ServerHealthProbe {
        if (wsUrl.isBlank()) return ServerHealthProbe.Unreachable
        for (endpoint in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/healthz")) {
            val result = runCatching { executeGet(endpoint, token, HEALTH_TIMEOUT_MS) }.getOrNull() ?: continue
            if (result.first in 200..299) {
                val json = runCatching { if (result.second.isNotBlank()) JSONObject(result.second) else null }.getOrNull()
                val version = json?.optString("server_version")
                    ?.takeIf { it.isNotBlank() && !json.isNull("server_version") }
                return ServerHealthProbe.Reachable(version)
            }
            if (result.first != 404) return ServerHealthProbe.Unreachable
        }
        return ServerHealthProbe.Unreachable
    }

    private fun executeGet(endpoint: String, token: String?, readTimeoutMs: Int): Pair<Int, String> {
        val conn = (URL(endpoint).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = minOf(CONNECT_TIMEOUT_MS, readTimeoutMs)
            readTimeout = readTimeoutMs
            instanceFollowRedirects = false
            setRequestProperty("Accept", "application/json")
            setRequestProperty("Cache-Control", "no-store")
            if (!token.isNullOrBlank()) {
                setRequestProperty("Authorization", "Bearer $token")
            }
        }
        return try {
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            val body = stream?.use { readBoundedUtf8(it) }.orEmpty()
            code to body
        } finally {
            conn.disconnect()
        }
    }

    private fun executePost(endpoint: String, token: String?): Pair<Int, String> {
        val conn = (URL(endpoint).openConnection() as HttpURLConnection).apply {
            requestMethod = "POST"
            doOutput = true
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = UPDATE_TIMEOUT_MS
            instanceFollowRedirects = false
            setRequestProperty("Content-Type", "application/json")
            setRequestProperty("Accept", "application/json")
            if (!token.isNullOrBlank()) {
                setRequestProperty("Authorization", "Bearer $token")
            }
        }
        return try {
            conn.outputStream.use { it.write("{}".toByteArray(Charsets.UTF_8)) }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            val body = stream?.use { readBoundedUtf8(it) }.orEmpty()
            code to body
        } finally {
            conn.disconnect()
        }
    }

    internal fun interpretCheckResponse(code: Int, body: String): ServerUpdateCheckOutcome? {
        if (code == 404) return null
        val json = runCatching { if (body.isNotBlank()) JSONObject(body) else null }.getOrNull()
        if (code in 200..299 && json != null) {
            return ServerUpdateCheckOutcome.Checked(parseCheckJson(json))
        }
        val errMsg = json?.optString("error")?.takeIf { it.isNotBlank() }
            ?: when (code) {
                401, 403 -> "Unauthorized — check your host bearer token."
                else -> "Update check failed (HTTP $code)."
            }
        return ServerUpdateCheckOutcome.Failed(errMsg)
    }

    internal fun interpretPostResponse(code: Int, body: String): ServerUpdateOutcome? {
        if (code == 404) return null
        val json = runCatching { if (body.isNotBlank()) JSONObject(body) else null }.getOrNull()
        if (code in 200..299 && json != null) {
            return ServerUpdateOutcome.Applied(parseApplyJson(json))
        }
        val errMsg = json?.optString("error")?.takeIf { it.isNotBlank() }
            ?: when (code) {
                401, 403 -> "Unauthorized — check your host bearer token."
                409 -> "Self-update is disabled or already running on this host."
                else -> "Server update failed (HTTP $code)."
            }
        return ServerUpdateOutcome.Failed(errMsg)
    }

    internal fun parseCheckJson(obj: JSONObject): ServerUpdateCheckUi = ServerUpdateCheckUi(
        eligible = obj.optBoolean("eligible", false),
        currentVersion = obj.optString("current_version", ""),
        latestVersion = obj.optString("latest_version").takeIf { it.isNotBlank() && !obj.isNull("latest_version") },
        latestTag = obj.optString("latest_tag").takeIf { it.isNotBlank() && !obj.isNull("latest_tag") },
        updateAvailable = obj.optBoolean("update_available", false),
        assetAvailable = obj.optBoolean("asset_available", true),
        reason = obj.optString("reason").takeIf { it.isNotBlank() && !obj.isNull("reason") },
    )

    internal fun parseApplyJson(obj: JSONObject): ServerUpdateApplyUi = ServerUpdateApplyUi(
        updated = obj.optBoolean("updated", false),
        restarting = obj.optBoolean("restarting", false),
        fromVersion = obj.optString("from_version", ""),
        toVersion = obj.optString("to_version", ""),
        tag = obj.optString("tag", ""),
        message = obj.optString("message").takeIf { it.isNotBlank() } ?: "Server update completed.",
    )

    private fun readBoundedUtf8(stream: InputStream): String {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(4096)
        var total = 0
        while (total < MAX_RESPONSE_BYTES) {
            val n = stream.read(buf, 0, minOf(buf.size, MAX_RESPONSE_BYTES - total))
            if (n <= 0) break
            out.write(buf, 0, n)
            total += n
        }
        return String(out.toByteArray(), Charsets.UTF_8)
    }
}

internal class ServerSelfUpdateCoordinator(
    private val scope: CoroutineScope,
    private val stateProvider: () -> RedstartUiState,
    private val updateState: ((RedstartUiState) -> RedstartUiState) -> Unit,
    private val transport: ServerSelfUpdateTransport = ServerSelfUpdateApi,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val initialRestartDelayMs: Long = DEFAULT_INITIAL_RESTART_DELAY_MS,
    private val restartPollIntervalMs: Long = DEFAULT_RESTART_POLL_INTERVAL_MS,
    private val maxRestartPollAttempts: Int = DEFAULT_MAX_RESTART_POLL_ATTEMPTS,
    private val onReconnectAfterRestart: (RedstartUiState) -> Unit,
) {
    private val opGen = AtomicLong(0L)
    private var activeJob: Job? = null

    fun cancelForHostSwitch() {
        opGen.incrementAndGet()
        activeJob?.cancel()
        activeJob = null
    }

    fun checkForUpdate() {
        val cur = stateProvider()
        if (cur.isUpdatingServer || cur.url.isBlank()) return
        val targetUrl = cur.url
        val targetOrigin = ServerUrlResolver.normalizedOrigin(targetUrl)
        val startVersion = cur.serverHandshake?.serverVersion?.takeIf { it.isNotBlank() }
        val startHadHandshake = cur.serverHandshake != null
        val token = cur.token
        val myGen = opGen.incrementAndGet()
        activeJob?.cancel()
        updateState {
            it.copy(
                isUpdatingServer = true,
                serverUpdateAvailable = false,
                serverUpdateNotice = "Checking for server updates…",
            )
        }
        activeJob = scope.launch {
            val outcome = withContext(ioDispatcher) {
                transport.checkForUpdate(targetUrl, token, force = true)
            }
            val available = isInstallableUpdate(outcome)
            val notice = formatCheckOutcome(outcome)
            val outcomeCurrentVersion = (outcome as? ServerUpdateCheckOutcome.Checked)
                ?.result?.currentVersion?.takeIf { it.isNotBlank() }
            updateIfCurrent(myGen, targetOrigin, targetUrl) { st ->
                if (isHandshakeStale(st, startHadHandshake, startVersion, outcomeCurrentVersion)) {
                    st.copy(
                        isUpdatingServer = false,
                        serverUpdateAvailable = false,
                        serverUpdateNotice = null,
                    )
                } else {
                    st.copy(
                        isUpdatingServer = false,
                        serverUpdateAvailable = available,
                        serverUpdateNotice = notice,
                    )
                }
            }
        }
    }

    fun triggerUpdate() {
        val cur = stateProvider()
        if (cur.isUpdatingServer || cur.url.isBlank()) return
        if (cur.serverHandshake?.isSelfUpdateSupported() != true) {
            updateState {
                it.copy(
                    serverUpdateAvailable = false,
                    serverUpdateNotice = "Self-update is not enabled on this host.",
                )
            }
            return
        }
        val targetUrl = cur.url
        val targetOrigin = ServerUrlResolver.normalizedOrigin(targetUrl)
        val startVersion = cur.serverHandshake.serverVersion?.takeIf { it.isNotBlank() }
        val token = cur.token
        val myGen = opGen.incrementAndGet()
        activeJob?.cancel()
        updateState {
            it.copy(
                isUpdatingServer = true,
                serverUpdateNotice = "Downloading & verifying latest redstart-server…",
            )
        }
        activeJob = scope.launch {
            val outcome = withContext(ioDispatcher) { transport.triggerSelfUpdate(targetUrl, token) }
            handleOutcome(myGen, targetOrigin, targetUrl, token, startVersion, outcome)
        }
    }

    private suspend fun handleOutcome(
        myGen: Long,
        targetOrigin: NormalizedOrigin?,
        targetUrl: String,
        token: String?,
        startVersion: String?,
        outcome: ServerUpdateOutcome,
    ) {
        when (outcome) {
            is ServerUpdateOutcome.Applied -> {
                val res = outcome.result
                if (!res.restarting) {
                    updateIfCurrent(myGen, targetOrigin, targetUrl) { st ->
                        st.copy(
                            isUpdatingServer = false,
                            serverUpdateAvailable = false,
                            serverUpdateNotice = res.message,
                        )
                    }
                    return
                }
                updateIfCurrent(myGen, targetOrigin, targetUrl) { st ->
                    st.copy(
                        isUpdatingServer = true,
                        serverUpdateNotice = "Updated to v${res.toVersion} — waiting for server restart…",
                    )
                }
                val recovered = waitForServerRestart(myGen, targetOrigin, targetUrl, token, res)
                if (myGen != opGen.get()) return
                if (recovered) {
                    updateIfCurrent(myGen, targetOrigin, targetUrl) { st ->
                        st.copy(
                            isUpdatingServer = false,
                            serverUpdateAvailable = false,
                            serverUpdateNotice = "Updated to v${res.toVersion} — reconnecting…",
                        )
                    }
                    val latest = stateProvider()
                    if (myGen == opGen.get() && matchesTargetHost(latest.url, targetOrigin, targetUrl)) {
                        onReconnectAfterRestart(latest)
                    }
                } else {
                    updateIfCurrent(myGen, targetOrigin, targetUrl) { st ->
                        st.copy(
                            isUpdatingServer = false,
                            serverUpdateAvailable = false,
                            serverUpdateNotice = "Server restart is taking longer than expected — tap Retry once online.",
                        )
                    }
                }
            }
            is ServerUpdateOutcome.Failed -> {
                updateIfCurrent(myGen, targetOrigin, targetUrl) { st ->
                    val stale = isHandshakeStale(st, startHadHandshake = true, startVersion = startVersion)
                    st.copy(
                        isUpdatingServer = false,
                        serverUpdateAvailable = if (stale) false else st.serverUpdateAvailable,
                        serverUpdateNotice = if (stale) null else outcome.error,
                    )
                }
            }
        }
    }

    private suspend fun waitForServerRestart(
        myGen: Long,
        targetOrigin: NormalizedOrigin?,
        targetUrl: String,
        token: String?,
        applied: ServerUpdateApplyUi,
    ): Boolean {
        delay(initialRestartDelayMs)
        var sawDown = false
        for (attempt in 1..maxRestartPollAttempts) {
            if (myGen != opGen.get() || !matchesTargetHost(stateProvider().url, targetOrigin, targetUrl)) {
                return false
            }
            when (val probe = withContext(ioDispatcher) { transport.probeHealth(targetUrl, token) }) {
                is ServerHealthProbe.Reachable -> {
                    val versionChanged = applied.toVersion.isNotBlank() &&
                        probe.serverVersion == applied.toVersion &&
                        applied.toVersion != applied.fromVersion
                    if (sawDown || versionChanged) return true
                }
                ServerHealthProbe.Unreachable -> sawDown = true
            }
            if (attempt < maxRestartPollAttempts) delay(restartPollIntervalMs)
        }
        return false
    }

    private fun updateIfCurrent(
        myGen: Long,
        targetOrigin: NormalizedOrigin?,
        targetUrl: String,
        transform: (RedstartUiState) -> RedstartUiState,
    ) {
        if (myGen != opGen.get()) return
        updateState { st ->
            if (myGen != opGen.get() || !matchesTargetHost(st.url, targetOrigin, targetUrl)) st else transform(st)
        }
    }

    private fun isHandshakeStale(
        state: RedstartUiState,
        startHadHandshake: Boolean,
        startVersion: String?,
        outcomeCurrentVersion: String? = null,
    ): Boolean {
        val hs = state.serverHandshake
        if (hs?.isSelfUpdateSupported() != true) return true
        val currentVersion = hs.serverVersion?.takeIf { it.isNotBlank() }
        if (startHadHandshake && currentVersion != startVersion) return true
        if (currentVersion != null && outcomeCurrentVersion != null && currentVersion != outcomeCurrentVersion) {
            return true
        }
        return false
    }

    private fun matchesTargetHost(
        currentUrl: String,
        targetOrigin: NormalizedOrigin?,
        targetUrl: String,
    ): Boolean {
        if (targetOrigin != null) {
            return ServerUrlResolver.normalizedOrigin(currentUrl) == targetOrigin
        }
        return currentUrl == targetUrl
    }

    private fun formatCheckOutcome(outcome: ServerUpdateCheckOutcome): String = when (outcome) {
        is ServerUpdateCheckOutcome.Failed -> outcome.error
        is ServerUpdateCheckOutcome.Checked -> {
            val result = outcome.result
            when {
                !result.eligible -> {
                    val reason = result.reason ?: "Self-update is not enabled on this host."
                    if (result.updateAvailable && !result.latestVersion.isNullOrBlank()) {
                        "Update available: v${result.latestVersion} (running v${result.currentVersion}). $reason"
                    } else {
                        reason
                    }
                }
                result.updateAvailable && result.assetAvailable && !result.latestVersion.isNullOrBlank() ->
                    "Update available: v${result.latestVersion} (running v${result.currentVersion})."
                !result.latestVersion.isNullOrBlank() && !result.assetAvailable ->
                    "Release v${result.latestVersion} has no prebuilt binary for this host."
                !result.latestVersion.isNullOrBlank() -> "Host is up to date (v${result.currentVersion})."
                else -> "No tagged server release found yet."
            }
        }
    }

    companion object {
        private const val DEFAULT_INITIAL_RESTART_DELAY_MS = 1_500L
        private const val DEFAULT_RESTART_POLL_INTERVAL_MS = 750L
        private const val DEFAULT_MAX_RESTART_POLL_ATTEMPTS = 38

        internal fun isInstallableUpdate(outcome: ServerUpdateCheckOutcome): Boolean =
            outcome is ServerUpdateCheckOutcome.Checked &&
                outcome.result.eligible &&
                outcome.result.updateAvailable &&
                outcome.result.assetAvailable &&
                !outcome.result.latestVersion.isNullOrBlank()
    }
}
