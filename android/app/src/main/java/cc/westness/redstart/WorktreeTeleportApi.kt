package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import uniffi.redstart_core.CoreMatrixCommandPreset
import uniffi.redstart_core.CoreMatrixLegResult
import uniffi.redstart_core.CoreMatrixRunSnapshot
import uniffi.redstart_core.CoreMatrixTargetHost
import uniffi.redstart_core.CoreMatrixTargetsSnapshot
import uniffi.redstart_core.CorePulledMatrixArtifact
import uniffi.redstart_core.CoreStartMatrixRunRequest
import uniffi.redstart_core.CoreTeleportResult
import uniffi.redstart_core.CoreTeleportWorktreeRequest
import uniffi.redstart_core.RedstartException
import uniffi.redstart_core.coreFetchMatrixRun
import uniffi.redstart_core.coreFetchMatrixTargets
import uniffi.redstart_core.coreParseMatrixRun
import uniffi.redstart_core.coreParseMatrixTargets
import uniffi.redstart_core.coreParseTeleportResult
import uniffi.redstart_core.coreStartMatrixRun
import uniffi.redstart_core.coreTeleportWorktree

data class MatrixCommandPresetUi(
    val label: String,
    val command: String,
)

data class MatrixTargetHostUi(
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val isSelf: Boolean,
    val online: Boolean,
    val os: String,
    val arch: String,
    val hasRepo: Boolean,
    val repoPath: String?,
    val agents: List<String>,
)

data class MatrixTargetsSnapshotUi(
    val selfHostId: String,
    val repoName: String?,
    val branch: String?,
    val isDirty: Boolean,
    val hosts: List<MatrixTargetHostUi>,
    val presets: List<MatrixCommandPresetUi>,
)

data class TeleportResultUi(
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val isSelf: Boolean,
    val agentId: String?,
    val sessionId: String?,
    val draftId: String?,
    val handoffPrompt: String?,
    val worktreePath: String,
    val branch: String,
    val headSha: String,
    val wipApplied: Boolean,
    val importedCheckpoints: Int,
    val bundleBytes: Int,
    val filesChangedSummary: String?,
)

data class PulledMatrixArtifactUi(
    val relPath: String,
    val localPath: String?,
    val bytes: Int,
    val sha256: String?,
    val verified: Boolean,
    val error: String?,
)

data class MatrixLegResultUi(
    val legId: String,
    val label: String,
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val isSelf: Boolean,
    val os: String,
    val arch: String,
    val mode: String,
    val command: String?,
    val prompt: String?,
    val status: String,
    val exitCode: Int?,
    val timedOut: Boolean,
    val durationMs: Long,
    val stdoutTail: String,
    val stderrTail: String,
    val error: String?,
    val worktreePath: String?,
    val worktreeCleaned: Boolean,
    val branch: String?,
    val bundleBytes: Int,
    val artifacts: List<PulledMatrixArtifactUi>,
    val sessionId: String?,
    val agentId: String?,
)

data class MatrixRunSnapshotUi(
    val matrixId: String,
    val repoName: String,
    val branch: String,
    val headSha: String,
    val cwd: String,
    val status: String,
    val createdAt: Long,
    val finishedAt: Long?,
    val legs: List<MatrixLegResultUi>,
)

data class TeleportRequestTarget(
    val cwd: String,
    val sessionId: String? = null,
    val sourceAgentId: String? = null,
)

private fun CoreMatrixTargetHost.toUi(): MatrixTargetHostUi = MatrixTargetHostUi(
    hostId = hostId,
    hostName = hostName,
    hostWebUrl = hostWebUrl,
    isSelf = isSelf,
    online = online,
    os = os,
    arch = arch,
    hasRepo = hasRepo,
    repoPath = repoPath,
    agents = agents,
)

private fun CoreMatrixCommandPreset.toUi(): MatrixCommandPresetUi =
    MatrixCommandPresetUi(label = label, command = command)

private fun CoreMatrixTargetsSnapshot.toUi(): MatrixTargetsSnapshotUi = MatrixTargetsSnapshotUi(
    selfHostId = selfHostId,
    repoName = repoName,
    branch = branch,
    isDirty = isDirty,
    hosts = hosts.map(CoreMatrixTargetHost::toUi),
    presets = presets.map(CoreMatrixCommandPreset::toUi),
)

private fun CoreTeleportResult.toUi(): TeleportResultUi = TeleportResultUi(
    hostId = hostId,
    hostName = hostName,
    hostWebUrl = hostWebUrl,
    isSelf = isSelf,
    agentId = agentId,
    sessionId = sessionId,
    draftId = draftId,
    handoffPrompt = handoffPrompt,
    worktreePath = worktreePath,
    branch = branch,
    headSha = headSha,
    wipApplied = wipApplied,
    importedCheckpoints = importedCheckpoints,
    bundleBytes = bundleBytes,
    filesChangedSummary = filesChangedSummary,
)

private fun CorePulledMatrixArtifact.toUi(): PulledMatrixArtifactUi = PulledMatrixArtifactUi(
    relPath = relPath,
    localPath = localPath,
    bytes = bytes,
    sha256 = sha256,
    verified = verified,
    error = error,
)

private fun CoreMatrixLegResult.toUi(): MatrixLegResultUi = MatrixLegResultUi(
    legId = legId,
    label = label,
    hostId = hostId,
    hostName = hostName,
    hostWebUrl = hostWebUrl,
    isSelf = isSelf,
    os = os,
    arch = arch,
    mode = mode,
    command = command,
    prompt = prompt,
    status = status,
    exitCode = exitCode,
    timedOut = timedOut,
    durationMs = durationMs,
    stdoutTail = stdoutTail,
    stderrTail = stderrTail,
    error = error,
    worktreePath = worktreePath,
    worktreeCleaned = worktreeCleaned,
    branch = branch,
    bundleBytes = bundleBytes,
    artifacts = artifacts.map(CorePulledMatrixArtifact::toUi),
    sessionId = sessionId,
    agentId = agentId,
)

private fun CoreMatrixRunSnapshot.toUi(): MatrixRunSnapshotUi = MatrixRunSnapshotUi(
    matrixId = matrixId,
    repoName = repoName,
    branch = branch,
    headSha = headSha,
    cwd = cwd,
    status = status,
    createdAt = createdAt,
    finishedAt = finishedAt,
    legs = legs.map(CoreMatrixLegResult::toUi),
)

object WorktreeTeleportLogic {
    fun formatOsArch(os: String, arch: String): String {
        val osLabel = when (os.trim().lowercase()) {
            "macos", "darwin" -> "macOS"
            "linux" -> "Linux"
            "windows" -> "Windows"
            else -> os.ifBlank { "Unknown" }
        }
        val archLabel = when (arch.trim().lowercase()) {
            "aarch64", "arm64" -> "arm64"
            "x86_64", "amd64" -> "x86_64"
            else -> arch.trim()
        }
        return if (archLabel.isNotBlank() && !archLabel.equals("unknown", ignoreCase = true)) {
            "$osLabel · $archLabel"
        } else {
            osLabel
        }
    }

    fun parseArtifactPaths(raw: String): List<String> = raw
        .split(",", "\n")
        .map { it.trim() }
        .filter { it.isNotEmpty() }
        .take(8)

    fun formatDuration(ms: Long): String {
        if (ms < 1000L) return "${ms.coerceAtLeast(0L)}ms"
        val secs = ms / 1000.0
        return if (secs < 60.0) {
            String.format(java.util.Locale.US, "%.1fs", secs)
        } else {
            val mins = (ms / 60_000L)
            val rem = ((ms % 60_000L) / 1000L)
            "${mins}m ${rem}s"
        }
    }

    fun filterUnsavedLanHosts(
        lanHosts: List<DiscoveredLanHost>,
        savedHosts: List<SavedHostProfile>,
    ): List<DiscoveredLanHost> {
        if (lanHosts.isEmpty() || savedHosts.isEmpty()) return lanHosts
        val savedBases = savedHosts.map { ServerUrlResolver.canonicalHostBaseUrl(it.baseUrl).lowercase() }.toSet()
        val savedNames = savedHosts.mapNotNull { it.name.trim().lowercase().takeIf { n -> n.isNotEmpty() } }.toSet()
        val savedHostsOnly = savedHosts.mapNotNull { extractHostOnly(it.baseUrl) }.toSet()
        val savedServerIds = savedHosts.mapNotNull { it.serverHostId?.trim()?.lowercase()?.takeIf { s -> s.isNotEmpty() } }.toSet()
        return lanHosts.filterNot { lan ->
            val lanBase = ServerUrlResolver.canonicalHostBaseUrl(lan.url).lowercase()
            val lanHost = extractHostOnly(lan.url).orEmpty()
            val lanName = lan.name.trim().lowercase()
            val lanServerId = lan.serverHostId?.trim()?.lowercase().orEmpty()
            lanBase in savedBases ||
                (lanServerId.isNotEmpty() && lanServerId in savedServerIds) ||
                (lanHost.isNotEmpty() && lanHost in savedHostsOnly) ||
                (lanName.isNotEmpty() && lanName in savedNames)
        }
    }

    private fun extractHostOnly(rawUrl: String): String? = runCatching {
        val normalized = if ("://" in rawUrl) rawUrl else "https://$rawUrl"
        java.net.URI(normalized).host?.trim()?.lowercase()?.takeIf { it.isNotEmpty() }
    }.getOrNull()

    fun parseMatrixTargets(obj: JSONObject): MatrixTargetsSnapshotUi =
        coreParseMatrixTargets(obj.toString())?.toUi()
            ?: MatrixTargetsSnapshotUi("", null, null, false, emptyList(), emptyList())

    fun parseTeleportResult(obj: JSONObject): TeleportResultUi =
        coreParseTeleportResult(obj.toString())?.toUi()
            ?: TeleportResultUi("", "", "", false, null, null, null, null, "", "", "", false, 0, 0, null)

    fun parseMatrixRun(obj: JSONObject): MatrixRunSnapshotUi =
        coreParseMatrixRun(obj.toString())?.toUi()
            ?: MatrixRunSnapshotUi("", "", "", "", "", "running", 0L, null, emptyList())
}

/**
 * Thin UniFFI facade over `redstart-core`'s `/api/fleet/teleport` & `/api/fleet/matrix*` clients.
 */
object WorktreeTeleportApi {
    suspend fun fetchMatrixTargets(wsUrl: String, token: String?, cwd: String?): Result<MatrixTargetsSnapshotUi> =
        ioTeleportResult { coreFetchMatrixTargets(wsUrl, token, cwd).toUi() }

    @Suppress("LongParameterList")
    suspend fun teleportWorktree(
        wsUrl: String,
        token: String?,
        targetHostId: String,
        cwd: String,
        sessionId: String?,
        sourceAgentId: String?,
        targetAgentId: String?,
        includeWip: Boolean,
        includeCheckpoints: Boolean,
    ): Result<TeleportResultUi> = ioTeleportResult {
        coreTeleportWorktree(
            wsUrl,
            token,
            CoreTeleportWorktreeRequest(
                targetHostId = targetHostId,
                cwd = cwd,
                sessionId = sessionId,
                sourceAgentId = sourceAgentId,
                targetAgentId = targetAgentId,
                includeWip = includeWip,
                includeCheckpoints = includeCheckpoints,
            ),
        ).toUi()
    }

    @Suppress("LongParameterList")
    suspend fun startMatrixRun(
        wsUrl: String,
        token: String?,
        cwd: String,
        hostIds: List<String>,
        command: String,
        artifactPaths: List<String>,
        includeWip: Boolean,
        keepWorktree: Boolean,
    ): Result<MatrixRunSnapshotUi> = ioTeleportResult {
        coreStartMatrixRun(
            wsUrl,
            token,
            CoreStartMatrixRunRequest(
                cwd = cwd,
                hostIds = hostIds,
                command = command,
                artifactPaths = artifactPaths,
                includeWip = includeWip,
                keepWorktree = keepWorktree,
            ),
        ).toUi()
    }

    suspend fun fetchMatrixRun(wsUrl: String, token: String?, matrixId: String): Result<MatrixRunSnapshotUi> =
        ioTeleportResult { coreFetchMatrixRun(wsUrl, token, matrixId).toUi() }

    private suspend inline fun <T> ioTeleportResult(crossinline block: () -> T): Result<T> =
        withContext(Dispatchers.IO) {
            runCatching { block() }.fold(
                onSuccess = { Result.success(it) },
                onFailure = { err ->
                    if (err is CancellationException) throw err
                    val mapped = if (err is RedstartException) {
                        IllegalStateException(formatRedstartError(err), err)
                    } else {
                        err
                    }
                    Result.failure(mapped)
                },
            )
        }
}
