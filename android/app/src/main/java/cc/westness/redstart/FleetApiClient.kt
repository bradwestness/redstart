package cc.westness.redstart

import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.redstart_core.CoreFleetHostHealth
import uniffi.redstart_core.CoreFleetPeer
import uniffi.redstart_core.CoreFleetPermissionPayload
import uniffi.redstart_core.CoreKeyValuePair
import uniffi.redstart_core.CoreSaveFleetPeerRequest
import uniffi.redstart_core.RedstartException
import uniffi.redstart_core.coreDeleteFleetPeer
import uniffi.redstart_core.coreFetchFleetHealth
import uniffi.redstart_core.coreFetchFleetInbox
import uniffi.redstart_core.coreFetchFleetPeers
import uniffi.redstart_core.coreFetchFleetSchedules
import uniffi.redstart_core.coreFetchSyncedPrefs
import uniffi.redstart_core.coreMarkFleetRead
import uniffi.redstart_core.corePushSyncedPrefs
import uniffi.redstart_core.coreResolveFleetRun
import uniffi.redstart_core.coreResolveFleetWait
import uniffi.redstart_core.coreRespondFleetElicitation
import uniffi.redstart_core.coreRespondFleetPermission
import uniffi.redstart_core.coreRunFleetSchedule
import uniffi.redstart_core.coreRunFleetSync
import uniffi.redstart_core.coreSaveFleetPeer
import uniffi.redstart_core.coreSearchFleet
import uniffi.redstart_core.coreToggleFleetSchedule
import uniffi.redstart_core.coreTriggerFleetUpdate
import uniffi.redstart_core.coreWakeFleetPeer

internal data class FleetInboxApiResult(
    val items: List<FleetAttentionItemUi>,
    val hostCount: Int,
    val reachableHosts: Int,
)

internal data class FleetSchedulesApiResult(
    val schedules: List<FleetScheduleItemUi>,
    val hostCount: Int,
    val reachableHosts: Int,
)

internal data class FleetSearchApiResult(
    val hits: List<FleetSearchHitUi>,
    val searchedHosts: Int,
)

internal data class FleetSyncApiResult(
    val peersSynced: Int,
    val peersFailed: Int,
)

internal data class FleetPermissionPayload(
    val hostId: String,
    val agentId: String,
    val sessionId: String,
    val requestIdJson: String,
    val optionId: String?,
    val cancelled: Boolean,
)

internal data class FleetWakeApiResult(
    val ok: Boolean,
    val detail: String,
    val relayedVia: String?,
)

internal data class FleetUpdateHostOutcome(
    val hostId: String,
    val hostName: String,
    val ok: Boolean,
    val status: String,
    val detail: String,
)

internal data class FleetUpdateApiResult(
    val summary: String,
    val results: List<FleetUpdateHostOutcome>,
)

/**
 * Thin UniFFI facade over `redstart-core`'s `/api/fleet/` endpoints.
 */
internal object FleetApiClient {
    suspend fun fetchFleetInbox(wsUrl: String, token: String?): FleetInboxApiResult? =
        withContext(Dispatchers.IO) { coreFetchFleetInbox(wsUrl, token)?.toUi() }

    suspend fun fetchFleetHealth(
        wsUrl: String,
        token: String?,
        checkUpdates: Boolean = false,
    ): List<FleetHostHealthUi>? = withContext(Dispatchers.IO) {
        coreFetchFleetHealth(wsUrl, token, checkUpdates)?.map(CoreFleetHostHealth::toUi)
    }

    suspend fun fetchFleetPeers(wsUrl: String, token: String?): List<FleetPeerUi>? =
        withContext(Dispatchers.IO) { coreFetchFleetPeers(wsUrl, token)?.map(CoreFleetPeer::toUi) }

    @Suppress("LongParameterList")
    suspend fun saveFleetPeer(
        wsUrl: String,
        token: String?,
        name: String,
        urlOrPairing: String,
        peerToken: String?,
        macAddress: String?,
        wolBroadcast: String?,
        enabled: Boolean = true,
        hostId: String? = null,
        tailnetDnsName: String? = null,
    ): Result<FleetPeerUi> = ioCoreResult {
        coreSaveFleetPeer(
            wsUrl,
            token,
            CoreSaveFleetPeerRequest(
                name = name,
                urlOrPairing = urlOrPairing,
                peerToken = peerToken,
                macAddress = macAddress,
                wolBroadcast = wolBroadcast,
                enabled = enabled,
                hostId = hostId,
                tailnetDnsName = tailnetDnsName,
            ),
        ).toUi()
    }

    suspend fun deleteFleetPeer(wsUrl: String, token: String?, peerId: String): Boolean =
        withContext(Dispatchers.IO) { coreDeleteFleetPeer(wsUrl, token, peerId) }

    suspend fun respondFleetPermission(
        wsUrl: String,
        token: String?,
        payload: FleetPermissionPayload,
    ): Result<Unit> = ioCoreResult {
        coreRespondFleetPermission(
            wsUrl,
            token,
            CoreFleetPermissionPayload(
                hostId = payload.hostId,
                agentId = payload.agentId,
                sessionId = payload.sessionId,
                requestIdJson = payload.requestIdJson,
                optionId = payload.optionId,
                cancelled = payload.cancelled,
            ),
        )
    }

    suspend fun respondFleetElicitation(
        wsUrl: String,
        token: String?,
        hostId: String,
        agentId: String,
        sessionId: String,
        requestIdJson: String,
        action: String,
    ): Result<Unit> = ioCoreResult {
        coreRespondFleetElicitation(wsUrl, token, hostId, agentId, sessionId, requestIdJson, action)
    }

    suspend fun markFleetRead(
        wsUrl: String,
        token: String?,
        hostId: String,
        sessionId: String?,
    ): Result<Unit> = ioCoreResult {
        coreMarkFleetRead(wsUrl, token, hostId, sessionId)
    }

    suspend fun resolveFleetRun(
        wsUrl: String,
        token: String?,
        hostId: String,
        runId: String,
        action: String,
    ): Result<Unit> = ioCoreResult {
        coreResolveFleetRun(wsUrl, token, hostId, runId, action)
    }

    suspend fun resolveFleetWait(
        wsUrl: String,
        token: String?,
        hostId: String,
        waitId: String,
        request: ParkedWaitActionRequest,
    ): Result<Unit> = ioCoreResult {
        coreResolveFleetWait(wsUrl, token, hostId, waitId, request.toCore())
    }

    suspend fun fetchFleetSchedules(wsUrl: String, token: String?): FleetSchedulesApiResult? =
        withContext(Dispatchers.IO) { coreFetchFleetSchedules(wsUrl, token)?.toUi() }

    suspend fun runFleetSchedule(
        wsUrl: String,
        token: String?,
        hostId: String,
        scheduleId: String,
    ): Result<Unit> = ioCoreResult { coreRunFleetSchedule(wsUrl, token, hostId, scheduleId) }

    suspend fun toggleFleetSchedule(
        wsUrl: String,
        token: String?,
        hostId: String,
        scheduleId: String,
        enabled: Boolean,
    ): Result<Unit> = ioCoreResult { coreToggleFleetSchedule(wsUrl, token, hostId, scheduleId, enabled) }

    suspend fun searchFleet(wsUrl: String, token: String?, query: String): FleetSearchApiResult? =
        withContext(Dispatchers.IO) { coreSearchFleet(wsUrl, token, query)?.toUi() }

    suspend fun triggerFleetUpdate(
        wsUrl: String,
        token: String?,
        hostId: String? = null,
        includeSelf: Boolean = false,
    ): Result<FleetUpdateApiResult> = ioCoreResult {
        val res = coreTriggerFleetUpdate(wsUrl, token, hostId, includeSelf)
        FleetUpdateApiResult(
            summary = res.summary,
            results = res.results.map {
                FleetUpdateHostOutcome(
                    hostId = it.hostId,
                    hostName = it.hostName,
                    ok = it.ok,
                    status = it.status,
                    detail = it.detail,
                )
            },
        )
    }

    suspend fun wakeFleetPeer(wsUrl: String, token: String?, peerId: String): Result<FleetWakeApiResult> =
        ioCoreResult {
            val res = coreWakeFleetPeer(wsUrl, token, peerId)
            FleetWakeApiResult(ok = res.ok, detail = res.detail, relayedVia = res.relayedVia)
        }

    suspend fun runFleetSync(wsUrl: String, token: String?): Result<FleetSyncApiResult> = ioCoreResult {
        val res = coreRunFleetSync(wsUrl, token)
        FleetSyncApiResult(peersSynced = res.peersSynced, peersFailed = res.peersFailed)
    }

    suspend fun fetchSyncedPrefs(wsUrl: String, token: String?): Map<String, String>? =
        withContext(Dispatchers.IO) {
            coreFetchSyncedPrefs(wsUrl, token)?.associate { it.key to it.value }
        }

    suspend fun pushSyncedPrefs(wsUrl: String, token: String?, prefs: Map<String, String>): Boolean =
        withContext(Dispatchers.IO) {
            corePushSyncedPrefs(wsUrl, token, prefs.map { (k, v) -> CoreKeyValuePair(k, v) })
        }

    private suspend inline fun <T> ioCoreResult(crossinline block: () -> T): Result<T> =
        withContext(Dispatchers.IO) {
            runCatching { block() }.fold(
                onSuccess = { Result.success(it) },
                onFailure = { err ->
                    if (err is CancellationException) throw err
                    val mapped = when (err) {
                        is RedstartException.ConnectionFailed -> IOException(formatRedstartError(err), err)
                        is RedstartException -> IllegalStateException(formatRedstartError(err), err)
                        else -> err
                    }
                    Result.failure(mapped)
                },
            )
        }
}
