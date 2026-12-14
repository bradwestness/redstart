package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import uniffi.redstart_core.CoreDirectoryList
import uniffi.redstart_core.CoreFleetLaunchResult
import uniffi.redstart_core.CoreFleetSessionsSnapshot
import uniffi.redstart_core.CoreLaunchTargetsSnapshot
import uniffi.redstart_core.RedstartException
import uniffi.redstart_core.coreFetchFleetSessions
import uniffi.redstart_core.coreFetchHostDirectories
import uniffi.redstart_core.coreFetchLaunchTargets
import uniffi.redstart_core.coreLaunchFleetSession
import uniffi.redstart_core.coreParseDirectoryList
import uniffi.redstart_core.coreParseFleetLaunchResult
import uniffi.redstart_core.coreParseFleetSessions
import uniffi.redstart_core.coreParseLaunchTargets
import uniffi.redstart_core.coreParseRemoteSessionMeta
import uniffi.redstart_core.coreUpdateRemoteSessionMeta

private fun CoreDirectoryList.toUiDir(): DirectoryListUi = DirectoryListUi(
    currentDir = currentDir,
    parentDir = parentDir,
    filter = filter,
    exists = exists,
    entries = entries.map { DirectoryEntryUi(name = it.name, path = it.path, isGitRepo = it.isGitRepo) },
)

private fun CoreFleetSessionsSnapshot.toUi(): FleetSessionsSnapshotUi = FleetSessionsSnapshotUi(
    selfHostId = selfHostId,
    selfHostName = selfHostName,
    hasMultipleHosts = hasMultipleHosts,
    hosts = hosts.map { FleetSessionHostUi(it.hostId, it.hostName, it.isSelf, it.reachable) },
    agents = agents.map { FleetSessionAgentUi(it.id, it.label) },
    sessions = sessions.map {
        UnifiedSessionUi(
            hostId = it.hostId,
            hostName = it.hostName,
            hostWebUrl = it.hostWebUrl,
            hostWsUrl = it.hostWsUrl,
            isSelf = it.isSelf,
            agentId = it.agentId,
            agentLabel = it.agentLabel,
            sessionId = it.sessionId,
            title = it.title,
            cwd = it.cwd,
            updatedAt = it.updatedAt,
            pinned = it.pinned,
            archived = it.archived,
            activeTurnLabel = it.activeTurnLabel,
            liveState = it.liveState,
        )
    },
    errors = errors.map { FleetSessionHostErrorUi(it.hostId, it.hostName, it.error) },
    catalogRev = catalogRev.coerceAtMost(Long.MAX_VALUE.toULong()).toLong(),
)

private fun CoreLaunchTargetsSnapshot.toUi(): LaunchTargetsSnapshotUi = LaunchTargetsSnapshotUi(
    selfHostId = selfHostId,
    selfHostName = selfHostName,
    hasMultipleHosts = hasMultipleHosts,
    hosts = hosts.map { h ->
        LaunchHostUi(
            hostId = h.hostId,
            hostName = h.hostName,
            isSelf = h.isSelf,
            role = h.role,
            online = h.online,
            canWake = h.canWake,
            webUrl = h.webUrl,
            wsUrl = h.wsUrl,
            defaultCwd = h.defaultCwd,
            agents = h.agents.map { a ->
                LaunchAgentUi(
                    id = a.id,
                    name = a.name,
                    running = a.running,
                    isDefault = a.isDefault,
                    remoteHostId = a.remoteHostId,
                    remoteHostName = a.remoteHostName,
                    remoteAgentId = a.remoteAgentId,
                )
            },
        )
    },
    repos = repos.map { r ->
        UnifiedLaunchRepoUi(
            key = r.key,
            name = r.name,
            gitRemoteUrl = r.gitRemoteUrl,
            recommendedHostId = r.recommendedHostId,
            locations = r.locations.map { l ->
                RepoHostLocationUi(
                    hostId = l.hostId,
                    hostName = l.hostName,
                    isSelf = l.isSelf,
                    path = l.path,
                    branch = l.branch,
                    online = l.online,
                    canWake = l.canWake,
                    score = l.score,
                    agents = l.agents,
                )
            },
        )
    },
)

private fun CoreFleetLaunchResult.toUi(): FleetLaunchResultUi = FleetLaunchResultUi(
    isSelf = isSelf,
    hostId = hostId,
    hostName = hostName,
    hostWebUrl = hostWebUrl,
    hostWsUrl = hostWsUrl,
    agentId = agentId,
    sessionId = sessionId,
    cwd = cwd,
    waking = waking,
)

/**
 * Thin UniFFI facade over `redstart-core`'s unified fleet menu & smart-launch REST clients.
 */
internal object UnifiedMenuApi {
    suspend fun fetchFleetSessions(
        wsUrl: String,
        token: String?,
        includeArchived: Boolean = false,
    ): FleetSessionsSnapshotUi? = withContext(Dispatchers.IO) {
        coreFetchFleetSessions(wsUrl, token, includeArchived)?.toUi()
    }

    suspend fun fetchLaunchTargets(
        wsUrl: String,
        token: String?,
    ): LaunchTargetsSnapshotUi? = withContext(Dispatchers.IO) {
        coreFetchLaunchTargets(wsUrl, token)?.toUi()
    }

    suspend fun fetchHostDirectories(
        wsUrl: String,
        token: String?,
        hostId: String,
        path: String? = null,
    ): DirectoryListUi? = withContext(Dispatchers.IO) {
        coreFetchHostDirectories(wsUrl, token, hostId, path)?.toUiDir()
    }

    fun parseDirectoryListJson(obj: JSONObject): DirectoryListUi =
        coreParseDirectoryList(obj.toString())?.toUiDir()
            ?: DirectoryListUi("/", null, "", false, emptyList())

    suspend fun launchSession(
        wsUrl: String,
        token: String?,
        hostId: String?,
        agentId: String?,
        cwd: String?,
    ): Result<FleetLaunchResultUi> = withContext(Dispatchers.IO) {
        mapRedstartResult { coreLaunchFleetSession(wsUrl, token, hostId, agentId, cwd).toUi() }
    }

    suspend fun updateRemoteSessionMeta(
        wsUrl: String,
        token: String?,
        hostId: String,
        sessionId: String,
        pinned: Boolean? = null,
        archived: Boolean? = null,
    ): Result<Pair<Boolean?, Boolean?>> = withContext(Dispatchers.IO) {
        mapRedstartResult {
            val res = coreUpdateRemoteSessionMeta(wsUrl, token, hostId, sessionId, pinned, archived)
            Pair(res.pinned, res.archived)
        }
    }

    private inline fun <T> mapRedstartResult(block: () -> T): Result<T> =
        runCatching(block).fold(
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

    internal fun parseRemoteSessionMetaResult(
        obj: JSONObject,
        requestedPinned: Boolean?,
        requestedArchived: Boolean?,
    ): Pair<Boolean?, Boolean?> {
        val res = coreParseRemoteSessionMeta(obj.toString(), requestedPinned, requestedArchived)
        return Pair(res.pinned, res.archived)
    }

    fun patchSnapshotSessionMeta(
        snapshot: FleetSessionsSnapshotUi,
        hostId: String,
        sessionId: String,
        pinned: Boolean?,
        archived: Boolean?,
    ): FleetSessionsSnapshotUi = snapshot.copy(
        sessions = snapshot.sessions.map { item ->
            if (!item.isSelf && item.hostId == hostId && item.sessionId == sessionId) {
                item.copy(
                    pinned = pinned ?: item.pinned,
                    archived = archived ?: item.archived,
                )
            } else {
                item
            }
        },
    )

    fun parseFleetSessionsSnapshot(obj: JSONObject): FleetSessionsSnapshotUi =
        coreParseFleetSessions(obj.toString())?.toUi()
            ?: FleetSessionsSnapshotUi("", "", false, emptyList(), emptyList(), emptyList(), emptyList())

    fun parseLaunchTargetsSnapshot(obj: JSONObject): LaunchTargetsSnapshotUi =
        coreParseLaunchTargets(obj.toString())?.toUi()
            ?: LaunchTargetsSnapshotUi("", "", false, emptyList(), emptyList())

    fun parseFleetLaunchResult(obj: JSONObject): FleetLaunchResultUi =
        coreParseFleetLaunchResult(obj.toString())?.toUi()
            ?: FleetLaunchResultUi(false, "", "", "", "", "", null, "", false)
}
