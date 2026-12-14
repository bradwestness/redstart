package cc.westness.redstart

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.redstart_core.CoreHostManifest
import uniffi.redstart_core.coreFetchHostManifest
import uniffi.redstart_core.coreParseHostManifest

data class HostManifestInfo(
    val hostId: String,
    val hostName: String,
    val role: String,
    val tailscaleAuthMode: String,
    val tailscaleAuthActive: Boolean,
    val tailscaleTags: List<String>,
    val callerAuthKind: String,
    val callerLogin: String?,
    val callerNodeName: String?,
    val callerCapabilities: List<String>,
) {
    fun summaryTitle(): String {
        val who = callerLogin ?: callerNodeName
        return when (callerAuthKind) {
            "tailscale_owner" -> if (!who.isNullOrBlank()) "Signed in via Tailscale ($who)" else "Signed in via Tailscale"
            "tailscale_peer" -> if (!who.isNullOrBlank()) "Tailscale Mesh Peer ($who)" else "Tailscale Mesh Peer"
            "bearer_token" -> "Authenticated via bearer token"
            "session_cookie" -> "Signed in via session cookie"
            "query_token" -> "Authenticated via query token"
            "no_auth_configured" -> "Open loopback access (no token)"
            else -> "Host authentication unavailable"
        }
    }

    fun summarySubtitle(): String = buildList {
        add("Mode: $tailscaleAuthMode")
        add(if (tailscaleAuthActive) "Tailscale active" else "Tailscale inactive")
        if (role.isNotBlank()) add("Role: $role")
        if (tailscaleTags.isNotEmpty()) add("Tags: ${tailscaleTags.joinToString(", ")}")
    }.joinToString(" · ")
}

private fun CoreHostManifest.toUi(): HostManifestInfo = HostManifestInfo(
    hostId = hostId,
    hostName = hostName,
    role = role,
    tailscaleAuthMode = tailscaleAuthMode,
    tailscaleAuthActive = tailscaleAuthActive,
    tailscaleTags = tailscaleTags,
    callerAuthKind = callerAuthKind,
    callerLogin = callerLogin,
    callerNodeName = callerNodeName,
    callerCapabilities = callerCapabilities,
)

/**
 * Thin UniFFI facade over `redstart-core`'s `GET /api/host/manifest` client.
 */
internal object HostManifestClient {
    suspend fun fetch(wsUrl: String, token: String?): HostManifestInfo? = withContext(Dispatchers.IO) {
        coreFetchHostManifest(wsUrl, token)?.toUi()
    }

    internal fun parseJson(raw: String): HostManifestInfo? = coreParseHostManifest(raw)?.toUi()
}
