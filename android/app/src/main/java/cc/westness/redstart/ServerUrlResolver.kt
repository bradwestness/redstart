package cc.westness.redstart

import java.net.URI
import java.net.URLEncoder
import java.util.Locale

data class NormalizedOrigin(
    val scheme: String,
    val host: String,
    val port: Int,
)

/**
 * Pure URL helpers for deriving multi-agent WebSocket and `/agents` HTTP endpoints
 * across both root-proxied (`:8444/acp`) and subpath-proxied (`:443/acp`) Tailscale Serve setups.
 */
object ServerUrlResolver {
    private const val DEFAULT_WSS_PORT = 443
    private const val DEFAULT_WS_PORT = 80

    fun encodePathSegment(segment: String): String =
        URLEncoder.encode(segment, "UTF-8").replace("+", "%20")

    internal fun parseValidatedWsUri(rawUrl: String): URI? {
        val trimmed = rawUrl.trim()
        if (trimmed.isEmpty() || IntentSecurityHelper.containsForbiddenChars(trimmed, allowNewlines = false)) {
            return null
        }
        val uri = runCatching { URI(trimmed) }.getOrNull() ?: return null
        val scheme = uri.scheme?.lowercase(Locale.ROOT)
        if (scheme != "wss" && scheme != "ws") return null
        if (uri.rawUserInfo != null) return null
        val host = uri.host
        val authority = uri.rawAuthority
        if (host.isNullOrBlank() || authority.isNullOrBlank()) return null
        return uri
    }

    fun normalizedOrigin(rawUrl: String): NormalizedOrigin? {
        val uri = parseValidatedWsUri(rawUrl) ?: return null
        val scheme = uri.scheme.lowercase(Locale.ROOT)
        val host = uri.host.lowercase(Locale.ROOT)
        val port = if (uri.port > 0) {
            uri.port
        } else if (scheme == "wss") {
            DEFAULT_WSS_PORT
        } else {
            DEFAULT_WS_PORT
        }
        return NormalizedOrigin(scheme = scheme, host = host, port = port)
    }

    fun canReuseTokenFor(savedUrl: String, targetUrl: String): Boolean {
        val saved = normalizedOrigin(savedUrl) ?: return false
        val target = normalizedOrigin(targetUrl) ?: return false
        if (saved.scheme == "wss" && target.scheme != "wss") return false
        return saved == target
    }

    fun inferAgentIdFromUrl(wsUrl: String): String? {
        val path = runCatching { URI(wsUrl).path }.getOrNull()?.trimEnd('/') ?: return null
        val idx = path.indexOf("/acp/")
        if (idx >= 0) {
            return path.substring(idx + 5).substringBefore('/').takeIf { it.isNotBlank() }
        }
        return null
    }

    fun buildAgentWsUrl(currentWsUrl: String, wsPath: String): String {
        val uri = parseValidatedWsUri(currentWsUrl) ?: return currentWsUrl
        val agentId = wsPath.trimEnd('/').substringAfterLast('/')
        if (agentId.isBlank() || IntentSecurityHelper.containsForbiddenChars(agentId, allowNewlines = false)) {
            return currentWsUrl
        }
        val curPath = uri.rawPath.orEmpty().trimEnd('/')
        val encodedAgent = encodePathSegment(agentId)
        val newPath = when {
            curPath.contains("/acp/") -> "${curPath.substringBefore("/acp/")}/acp/$encodedAgent"
            curPath.endsWith("/acp") -> "$curPath/$encodedAgent"
            curPath.endsWith("/ws") -> "${curPath.removeSuffix("/ws")}/acp/$encodedAgent"
            curPath.isEmpty() -> "/acp/$encodedAgent"
            else -> "$curPath/acp/$encodedAgent"
        }
        return buildString {
            append(uri.scheme.lowercase(Locale.ROOT))
            append("://")
            append(uri.rawAuthority)
            append(newPath)
            if (!uri.rawQuery.isNullOrEmpty()) {
                append('?')
                append(uri.rawQuery)
            }
            if (!uri.rawFragment.isNullOrEmpty()) {
                append('#')
                append(uri.rawFragment)
            }
        }
    }

    fun candidateAgentsHttpUrls(wsUrl: String): List<String> =
        candidateHttpEndpoints(wsUrl, "/agents")

    fun candidateHttpEndpoints(wsUrl: String, endpointPath: String): List<String> {
        val cleanEndpoint = if (endpointPath.startsWith("/")) endpointPath else "/$endpointPath"
        val uri = parseValidatedWsUri(wsUrl) ?: return emptyList()
        val httpScheme = if (uri.scheme.equals("wss", ignoreCase = true)) "https" else "http"
        val authority = uri.rawAuthority?.takeIf { it.isNotBlank() } ?: return emptyList()
        val curPath = uri.rawPath.orEmpty().trimEnd('/')
        val acpRoot = when {
            curPath.contains("/acp/") -> "${curPath.substringBefore("/acp/")}/acp"
            curPath.endsWith("/acp") -> curPath
            curPath.endsWith("/ws") -> curPath.removeSuffix("/ws")
            else -> curPath
        }
        val strippedRoot = acpRoot.removeSuffix("/acp")
        return listOf(
            "$httpScheme://$authority$acpRoot$cleanEndpoint",
            "$httpScheme://$authority$strippedRoot$cleanEndpoint",
        ).distinct()
    }
}
