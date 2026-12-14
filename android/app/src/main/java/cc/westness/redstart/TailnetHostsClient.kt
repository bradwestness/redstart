package cc.westness.redstart

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.redstart_core.CoreTailnetDiscoveredHost
import uniffi.redstart_core.CoreTailnetHostsSnapshot
import uniffi.redstart_core.coreFetchTailnetHosts
import uniffi.redstart_core.coreParseTailnetHosts

data class TailnetDiscoveredHost(
    val hostName: String,
    val dnsName: String,
    val os: String,
    val webUrl: String,
    val wsUrl: String,
    val authRequired: Boolean,
    val agentRunning: Boolean,
    val online: Boolean,
    val relay: String? = null,
    val tailscaleAuth: Boolean = false,
    val hostId: String? = null,
    val role: String? = null,
    val tags: List<String> = emptyList(),
    val meshVerified: Boolean = false,
)

data class TailnetHostsSnapshot(
    val selfHostId: String?,
    val selfHostName: String?,
    val selfTailnetDnsName: String?,
    val tailnetName: String?,
    val tailscaleAvailable: Boolean,
    val discoveredPeers: List<TailnetDiscoveredHost>,
)

private fun CoreTailnetDiscoveredHost.toUi(): TailnetDiscoveredHost = TailnetDiscoveredHost(
    hostName = hostName,
    dnsName = dnsName,
    os = os,
    webUrl = webUrl,
    wsUrl = wsUrl,
    authRequired = authRequired,
    agentRunning = agentRunning,
    online = online,
    relay = relay,
    tailscaleAuth = tailscaleAuth,
    hostId = hostId,
    role = role,
    tags = tags,
    meshVerified = meshVerified,
)

private fun CoreTailnetHostsSnapshot.toUi(): TailnetHostsSnapshot = TailnetHostsSnapshot(
    selfHostId = selfHostId,
    selfHostName = selfHostName,
    selfTailnetDnsName = selfTailnetDnsName,
    tailnetName = tailnetName,
    tailscaleAvailable = tailscaleAvailable,
    discoveredPeers = discoveredPeers.map(CoreTailnetDiscoveredHost::toUi),
)

/**
 * Thin UniFFI facade over `redstart-core`'s `GET /api/hosts` Tailscale discovery client.
 */
internal object TailnetHostsClient {
    suspend fun fetch(
        wsUrl: String,
        token: String?,
        refresh: Boolean = false,
    ): TailnetHostsSnapshot? = withContext(Dispatchers.IO) {
        coreFetchTailnetHosts(wsUrl, token, refresh)?.toUi()
    }

    internal fun parseJson(raw: String): TailnetHostsSnapshot? =
        coreParseTailnetHosts(raw)?.toUi()
}
