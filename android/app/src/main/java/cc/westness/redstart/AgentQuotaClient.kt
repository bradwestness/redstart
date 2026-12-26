package cc.westness.redstart

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.redstart_core.CoreAgentQuotaBucket
import uniffi.redstart_core.CoreAgentQuotaEntry
import uniffi.redstart_core.CoreAgentQuotaGroup
import uniffi.redstart_core.CoreAgentQuotaSnapshot
import uniffi.redstart_core.CoreCancelToken
import uniffi.redstart_core.coreFetchAgentQuota
import uniffi.redstart_core.coreParseAgentQuota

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
    val hostId: String? = null,
    val hostName: String? = null,
)

data class AgentQuotaSnapshotUi(
    val fetchedAt: Long,
    val agents: List<AgentQuotaEntryUi>,
    val hostCount: Int = 1,
)

private fun CoreAgentQuotaBucket.toUi(): AgentQuotaBucketUi = AgentQuotaBucketUi(
    id = id,
    label = label,
    window = window,
    remainingFraction = remainingFraction,
    usedFraction = usedFraction,
    resetTime = resetTime,
    description = description,
)

private fun CoreAgentQuotaGroup.toUi(): AgentQuotaGroupUi = AgentQuotaGroupUi(
    name = name,
    description = description,
    buckets = buckets.map(CoreAgentQuotaBucket::toUi),
)

private fun CoreAgentQuotaEntry.toUi(): AgentQuotaEntryUi = AgentQuotaEntryUi(
    agentId = agentId,
    label = label,
    status = status,
    source = source,
    planType = planType,
    description = description,
    groups = groups.map(CoreAgentQuotaGroup::toUi),
    error = error,
    fetchedAt = fetchedAt,
    cached = cached,
    hostId = hostId,
    hostName = hostName,
)

private fun CoreAgentQuotaSnapshot.toUi(): AgentQuotaSnapshotUi = AgentQuotaSnapshotUi(
    fetchedAt = fetchedAt,
    agents = agents.map(CoreAgentQuotaEntry::toUi),
    hostCount = hostCount.toInt().coerceAtLeast(1),
)

/**
 * Thin UniFFI facade over `redstart-core`'s `/api/agents/quota` client with cooperative
 * coroutine cancellation via [CoreCancelToken].
 */
internal object AgentQuotaClient {
    suspend fun fetch(
        wsUrl: String,
        token: String?,
        agentId: String? = null,
        forceRefresh: Boolean = false,
        scope: String? = null,
    ): AgentQuotaSnapshotUi? = coroutineScope {
        if (wsUrl.isBlank()) return@coroutineScope null
        val cancelToken = CoreCancelToken()
        var closed = false
        val cancelWatcher = launch(Dispatchers.Default, start = CoroutineStart.UNDISPATCHED) {
            try {
                awaitCancellation()
            } finally {
                synchronized(cancelToken) {
                    if (!closed) cancelToken.cancel()
                }
            }
        }
        try {
            val snapshot = withContext(Dispatchers.IO) {
                ensureActive()
                coreFetchAgentQuota(wsUrl, token, agentId, forceRefresh, scope, cancelToken)?.toUi()
            }
            ensureActive()
            snapshot
        } finally {
            cancelWatcher.cancel()
            synchronized(cancelToken) {
                closed = true
                cancelToken.close()
            }
        }
    }
}

internal fun parseAgentQuotaResponse(rawJson: String): AgentQuotaSnapshotUi? =
    coreParseAgentQuota(rawJson)?.toUi()
