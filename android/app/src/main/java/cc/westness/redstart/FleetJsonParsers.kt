package cc.westness.redstart

import org.json.JSONObject
import uniffi.redstart_core.CoreFleetAttentionItem
import uniffi.redstart_core.CoreFleetHostHealth
import uniffi.redstart_core.CoreFleetInboxResult
import uniffi.redstart_core.CoreFleetPeer
import uniffi.redstart_core.CoreFleetScheduleItem
import uniffi.redstart_core.CoreFleetSchedulesResult
import uniffi.redstart_core.CoreFleetSearchHit
import uniffi.redstart_core.CoreFleetSearchResult
import uniffi.redstart_core.CoreScheduledTask
import uniffi.redstart_core.coreParseFleetHealth
import uniffi.redstart_core.coreParseFleetInbox
import uniffi.redstart_core.coreParseFleetPeer
import uniffi.redstart_core.coreParseFleetPeers
import uniffi.redstart_core.coreParseFleetSchedules
import uniffi.redstart_core.coreParseFleetSearch

private fun CoreScheduledTask.toFleetTaskUi(): ScheduledTaskUi = ScheduledTaskUi(
    id = id,
    name = name,
    prompt = prompt,
    cronExpr = cronExpr,
    agentId = agentId,
    cwd = cwd,
    reuseSession = reuseSession,
    enabled = enabled,
    lastRunAt = lastRunAt,
    lastStatus = lastStatus,
    lastError = lastError,
    lastSessionId = lastSessionId,
    lastPreview = lastPreview,
    nextRunAt = nextRunAt,
)

internal fun CoreFleetAttentionItem.toUi(): FleetAttentionItemUi = FleetAttentionItemUi(
    hostId = hostId,
    hostName = hostName,
    hostWebUrl = hostWebUrl,
    hostWsUrl = hostWsUrl,
    isSelf = isSelf,
    item = item.toUi(),
)

internal fun CoreFleetInboxResult.toUi(): FleetInboxApiResult = FleetInboxApiResult(
    items = items.map(CoreFleetAttentionItem::toUi),
    hostCount = hostCount,
    reachableHosts = reachableHosts,
)

internal fun CoreFleetHostHealth.toUi(): FleetHostHealthUi = FleetHostHealthUi(
    peerId = peerId,
    hostId = hostId,
    hostName = hostName,
    webUrl = webUrl,
    wsUrl = wsUrl,
    isSelf = isSelf,
    online = online,
    latencyMs = latencyMs,
    serverVersion = serverVersion,
    latestVersion = latestVersion,
    updateAvailable = updateAvailable,
    canSelfUpdate = canSelfUpdate,
    hostOs = hostOs,
    cpuUsagePct = cpuUsagePct,
    memUsedMb = memUsedMb,
    memTotalMb = memTotalMb,
    gpuName = gpuName,
    gpuMemUsedMb = gpuMemUsedMb,
    gpuMemTotalMb = gpuMemTotalMb,
    activeTurns = activeTurns,
    installedAgents = installedAgents,
    runningAgents = runningAgents,
    canWake = canWake,
    macAddress = macAddress,
    error = error,
)

internal fun CoreFleetPeer.toUi(): FleetPeerUi = FleetPeerUi(
    id = id,
    name = name,
    webUrl = webUrl,
    wsUrl = wsUrl,
    hostId = hostId,
    tailnetDnsName = tailnetDnsName,
    hasToken = hasToken,
    macAddress = macAddress,
    wolBroadcast = wolBroadcast,
    canWake = canWake,
    enabled = enabled,
    source = source,
    role = role,
    tailscaleTags = tailscaleTags,
)

internal fun CoreFleetScheduleItem.toUi(): FleetScheduleItemUi = FleetScheduleItemUi(
    hostId = hostId,
    hostName = hostName,
    hostWebUrl = hostWebUrl,
    isSelf = isSelf,
    task = task.toFleetTaskUi(),
)

internal fun CoreFleetSchedulesResult.toUi(): FleetSchedulesApiResult = FleetSchedulesApiResult(
    schedules = schedules.map(CoreFleetScheduleItem::toUi),
    hostCount = hostCount,
    reachableHosts = reachableHosts,
)

internal fun CoreFleetSearchHit.toUi(): FleetSearchHitUi = FleetSearchHitUi(
    hostId = hostId,
    hostName = hostName,
    hostWebUrl = hostWebUrl,
    hostWsUrl = hostWsUrl,
    isSelf = isSelf,
    sessionId = sessionId,
    agentId = agentId,
    sessionTitle = sessionTitle,
    cwd = cwd,
    snippet = snippet,
)

internal fun CoreFleetSearchResult.toUi(): FleetSearchApiResult = FleetSearchApiResult(
    hits = hits.map(CoreFleetSearchHit::toUi),
    searchedHosts = searchedHosts,
)

/**
 * Thin UniFFI facade over `redstart-core`'s fleet JSON parsers.
 */
internal object FleetJsonParsers {
    fun parseFleetInbox(json: JSONObject): FleetInboxApiResult =
        coreParseFleetInbox(json.toString())?.toUi()
            ?: FleetInboxApiResult(emptyList(), 1, 1)

    fun parseFleetHealth(json: JSONObject): List<FleetHostHealthUi> =
        coreParseFleetHealth(json.toString())?.map(CoreFleetHostHealth::toUi).orEmpty()

    fun parseFleetPeers(json: JSONObject): List<FleetPeerUi> =
        coreParseFleetPeers(json.toString())?.map(CoreFleetPeer::toUi).orEmpty()

    fun parsePeerObject(o: JSONObject): FleetPeerUi =
        coreParseFleetPeer(o.toString())?.toUi()
            ?: FleetPeerUi("", "", "", "", null, null, false, null, null, false, true, "manual", null, emptyList())

    fun parseFleetSchedules(json: JSONObject): FleetSchedulesApiResult =
        coreParseFleetSchedules(json.toString())?.toUi()
            ?: FleetSchedulesApiResult(emptyList(), 1, 1)

    fun parseFleetSearch(json: JSONObject): FleetSearchApiResult =
        coreParseFleetSearch(json.toString())?.toUi()
            ?: FleetSearchApiResult(emptyList(), 1)
}
