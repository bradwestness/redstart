package cc.westness.redstart

import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay

internal data class PeerUpdatePollTarget(
    val hostId: String,
    val hostName: String,
    val fromVersion: String?,
    val targetVersion: String?,
    var sawDown: Boolean = false,
)

internal class FleetUpdatePoller(
    private val selfInitialDelayMs: Long = 1_200L,
    private val selfPollDelayMs: Long = 750L,
    private val selfMaxAttempts: Int = 45,
    private val peerPollDelayMs: Long = 2_500L,
    private val peerMaxAttempts: Int = 36,
) {
    internal fun isPeerSettled(host: FleetHostHealthUi, target: PeerUpdatePollTarget): Boolean {
        if (!host.online) return false
        val ver = host.serverVersion?.trim().orEmpty()
        val from = target.fromVersion?.trim().orEmpty()
        val desired = target.targetVersion?.trim().orEmpty()
        if (desired.isNotEmpty() && ver == desired && desired != from) return true
        if (from.isNotEmpty() && ver.isNotEmpty() && ver != from) return true
        return target.sawDown && !host.updateAvailable
    }

    @Suppress("LongParameterList")
    suspend fun pollSelfRestart(
        url: String,
        token: String?,
        fromVersion: String?,
        targetVersion: String?,
        isActiveHost: () -> Boolean,
        probeHealth: suspend (String, String?) -> ServerHealthProbe,
    ): Pair<Boolean, String?> {
        if (selfInitialDelayMs > 0L) delay(selfInitialDelayMs)
        val from = fromVersion?.trim().orEmpty()
        val desired = targetVersion?.trim().orEmpty()
        var sawDown = false
        for (attempt in 1..selfMaxAttempts) {
            if (!isActiveHost()) return false to null
            when (val probe = probeHealth(url, token)) {
                is ServerHealthProbe.Reachable -> {
                    val ver = probe.serverVersion?.trim().orEmpty()
                    val changed = (desired.isNotEmpty() && ver == desired && desired != from) ||
                        (from.isNotEmpty() && ver.isNotEmpty() && ver != from)
                    if (sawDown || changed) return true to probe.serverVersion
                }
                ServerHealthProbe.Unreachable -> sawDown = true
            }
            if (attempt < selfMaxAttempts && selfPollDelayMs > 0L) delay(selfPollDelayMs)
        }
        return false to null
    }

    private suspend fun fetchHealthSafely(
        fetchHealth: suspend () -> Pair<List<FleetHostHealthUi>, List<FleetPeerUi>>,
    ): Pair<List<FleetHostHealthUi>, List<FleetPeerUi>>? = try {
        fetchHealth()
    } catch (e: CancellationException) {
        throw e
    } catch (_: Throwable) {
        null
    }

    private fun reconcilePeerHealthTick(
        hosts: List<FleetHostHealthUi>,
        remaining: MutableMap<String, PeerUpdatePollTarget>,
    ) {
        for (host in hosts) {
            val target = remaining[host.hostId] ?: continue
            if (!host.online) {
                target.sawDown = true
            } else if (isPeerSettled(host, target)) {
                remaining.remove(host.hostId)
            }
        }
    }

    @Suppress("LongParameterList")
    suspend fun pollUpdatedPeers(
        targets: List<PeerUpdatePollTarget>,
        isActiveHost: () -> Boolean,
        fetchHealth: suspend () -> Pair<List<FleetHostHealthUi>, List<FleetPeerUi>>,
        onTick: (List<FleetHostHealthUi>, List<FleetPeerUi>) -> Unit,
    ): List<PeerUpdatePollTarget> {
        if (targets.isEmpty()) return emptyList()
        val remaining = LinkedHashMap<String, PeerUpdatePollTarget>(targets.size)
        targets.forEach { remaining[it.hostId] = it }

        for (attempt in 1..peerMaxAttempts) {
            if (!isActiveHost()) return remaining.values.toList()
            if (peerPollDelayMs > 0L) delay(peerPollDelayMs)
            if (!isActiveHost()) return remaining.values.toList()
            val (hosts, peers) = fetchHealthSafely(fetchHealth) ?: continue
            if (!isActiveHost()) return remaining.values.toList()
            onTick(hosts, peers)
            reconcilePeerHealthTick(hosts, remaining)
            if (remaining.isEmpty()) return emptyList()
        }
        return remaining.values.toList()
    }

    private fun isSelfUpdating(
        selfHost: FleetHostHealthUi?,
        includeSelf: Boolean,
        targetHostId: String?,
        res: Result<FleetUpdateApiResult>,
        outcomes: List<FleetUpdateHostOutcome>,
    ): Boolean {
        if (selfHost == null) return false
        if (includeSelf && res.exceptionOrNull() is IOException) return true
        return outcomes.any { it.status == "updating" && (targetHostId != null || it.hostId == selfHost.hostId) }
    }

    private fun buildPeerPollTargets(
        snap: RedstartUiState,
        outcomes: List<FleetUpdateHostOutcome>,
    ): List<PeerUpdatePollTarget> = outcomes.filter { it.status == "updating" }.map { out ->
        val known = snap.fleet.healthHosts.firstOrNull { it.hostId == out.hostId }
        PeerUpdatePollTarget(
            out.hostId,
            out.hostName.ifBlank { known?.hostName ?: out.hostId },
            known?.serverVersion,
            known?.latestVersion,
        )
    }

    private fun formatUpdateResultFeedback(res: Result<FleetUpdateApiResult>, targetHostId: String?): String =
        res.fold(
            onSuccess = { it.summary },
            onFailure = { err ->
                val prefix = if (targetHostId == null) "Rolling update failed" else "Update failed"
                "$prefix: ${err.message}"
            },
        )

    @Suppress("LongParameterList")
    suspend fun runUpdateFlow(
        snap: RedstartUiState,
        targetHostId: String?,
        includeSelf: Boolean,
        selfHost: FleetHostHealthUi?,
        initialHostIds: Set<String>,
        isActiveHost: () -> Boolean,
        triggerUpdate: suspend (RedstartUiState, String?, Boolean) -> Result<FleetUpdateApiResult>,
        probeSelfHealth: suspend (String, String?) -> ServerHealthProbe,
        fetchHealth: suspend () -> Pair<List<FleetHostHealthUi>, List<FleetPeerUi>>,
        updateFleet: ((FleetUiState) -> FleetUiState) -> Unit,
        onSelfRecovered: () -> Unit,
        onRefreshHealth: () -> Unit,
    ) {
        val trackedIds = LinkedHashSet<String>(initialHostIds)
        try {
            if (!isActiveHost()) return
            val res = triggerUpdate(snap, targetHostId, includeSelf)
            if (!isActiveHost()) return
            val outcomes = res.getOrNull()?.results.orEmpty()
            if (selfHost != null && isSelfUpdating(selfHost, includeSelf, targetHostId, res, outcomes)) {
                awaitSelfUpdate(snap, selfHost, isActiveHost, probeSelfHealth, updateFleet, onSelfRecovered)
                return
            }
            val updatingPeers = buildPeerPollTargets(snap, outcomes)
            if (updatingPeers.isNotEmpty()) {
                updatingPeers.forEach { trackedIds.add(it.hostId) }
                awaitPeerUpdates(updatingPeers, isActiveHost, fetchHealth, updateFleet, onRefreshHealth)
                return
            }
            updateFleet { it.copy(feedback = formatUpdateResultFeedback(res, targetHostId)) }
            if (isActiveHost()) onRefreshHealth()
        } finally {
            if (isActiveHost()) {
                updateFleet { it.copy(updatingHostIds = it.updatingHostIds - trackedIds) }
            }
        }
    }

    @Suppress("LongParameterList")
    private suspend fun awaitSelfUpdate(
        snap: RedstartUiState,
        selfHost: FleetHostHealthUi,
        isActiveHost: () -> Boolean,
        probeSelfHealth: suspend (String, String?) -> ServerHealthProbe,
        updateFleet: ((FleetUiState) -> FleetUiState) -> Unit,
        onSelfRecovered: () -> Unit,
    ) {
        val verLabel = selfHost.latestVersion?.takeIf { it.isNotBlank() }?.let { " to v$it" }.orEmpty()
        updateFleet { it.copy(feedback = "Updated$verLabel — waiting for server restart…") }
        val (recovered, newVer) = pollSelfRestart(
            snap.url,
            snap.token,
            selfHost.serverVersion,
            selfHost.latestVersion,
            isActiveHost,
            probeSelfHealth,
        )
        if (!isActiveHost()) return
        val doneMsg = if (recovered) {
            val v = newVer?.takeIf { it.isNotBlank() }?.let { " on v$it" }.orEmpty()
            "Server is back online$v — reconnecting…"
        } else {
            "Server restart is taking longer than expected — refresh once online."
        }
        updateFleet { it.copy(feedback = doneMsg) }
        if (recovered && isActiveHost()) onSelfRecovered()
    }

    @Suppress("LongParameterList")
    private suspend fun awaitPeerUpdates(
        targets: List<PeerUpdatePollTarget>,
        isActiveHost: () -> Boolean,
        fetchHealth: suspend () -> Pair<List<FleetHostHealthUi>, List<FleetPeerUi>>,
        updateFleet: ((FleetUiState) -> FleetUiState) -> Unit,
        onRefreshHealth: () -> Unit,
    ) {
        val peerIds = targets.map { it.hostId }.toSet()
        val names = targets.joinToString(", ") { it.hostName }
        updateFleet { it.copy(updatingHostIds = it.updatingHostIds + peerIds, feedback = "Updating $names — waiting for restart…") }
        val remaining = pollUpdatedPeers(
            targets = targets,
            isActiveHost = isActiveHost,
            fetchHealth = fetchHealth,
            onTick = { hosts, peers -> updateFleet { it.copy(healthHosts = hosts, trustedPeers = peers) } },
        )
        if (!isActiveHost()) return
        val msg = if (remaining.isEmpty()) "Updated $names — back online."
        else "Update still in progress on ${remaining.joinToString(", ") { it.hostName }} — refresh shortly."
        updateFleet { it.copy(feedback = msg) }
        if (isActiveHost()) onRefreshHealth()
    }
}
