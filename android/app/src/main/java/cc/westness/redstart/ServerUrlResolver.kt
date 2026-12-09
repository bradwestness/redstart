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
        if (trimmed.isEmpty() ||
            trimmed.contains('\\') ||
            IntentSecurityHelper.containsForbiddenChars(trimmed, allowNewlines = false)
        ) {
            return null
        }
        val uri = runCatching { URI(trimmed) }.getOrNull() ?: return null
        val scheme = uri.scheme?.lowercase(Locale.ROOT)
        if (scheme != "wss" && scheme != "ws") return null
        if (uri.rawUserInfo != null) return null
        val host = uri.host
        val authority = uri.rawAuthority
        if (host.isNullOrBlank() || authority.isNullOrBlank()) return null
        if (hasUnsafePathTraversal(uri.rawPath.orEmpty())) return null
        return uri
    }

    private fun hasUnsafePathTraversal(rawPath: String): Boolean {
        if (rawPath.isEmpty()) return false
        if (rawPath.contains("//") || rawPath.contains('\\')) return true
        val lower = rawPath.lowercase(Locale.ROOT)
        if (lower.contains("%2f") || lower.contains("%5c") || lower.contains("%00")) return true
        val trimmed = rawPath.trim('/')
        if (trimmed.isEmpty()) return false
        for (segment in trimmed.split('/')) {
            if (segment.isEmpty()) return true
            val decodedDots = segment.replace("%2e", ".", ignoreCase = true)
            if (decodedDots == "." || decodedDots == "..") return true
        }
        return false
    }

    internal fun isLoopbackHost(rawHost: String?): Boolean {
        val host = rawHost?.trim()?.trim('[', ']')?.lowercase(Locale.ROOT).orEmpty()
        return host == "localhost" || host == "127.0.0.1" || host == "::1"
    }

    internal fun isSafeTokenTransport(rawUrl: String): Boolean {
        val uri = parseValidatedWsUri(rawUrl) ?: return false
        return uri.scheme.equals("wss", ignoreCase = true) || isLoopbackHost(uri.host)
    }

    internal fun isValidAgentSegment(agentId: String): Boolean {
        if (agentId.isBlank()) return false
        if (IntentSecurityHelper.containsForbiddenChars(agentId, allowNewlines = false)) return false
        if (agentId == "." || agentId == "..") return false
        if (agentId.contains('/') || agentId.contains('\\') || agentId.contains('%')) return false
        return true
    }

    internal fun sanitizeAgentId(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        return trimmed.takeIf(::isValidAgentSegment)
    }

    /**
     * If [curPath] ends with `/acp/<single-agent-segment>` (where `<single-agent-segment>` does
     * not contain `/`), returns `Pair(prefixEndingInAcp, agentSegment)`. Otherwise returns `null`.
     */
    private fun splitTrailingAgentPath(curPath: String): Pair<String, String>? {
        if (curPath.endsWith("/acp")) return null
        val idx = curPath.lastIndexOf("/acp/")
        if (idx < 0) return null
        val after = curPath.substring(idx + 5)
        if (after.isEmpty() || after.contains('/')) return null
        return curPath.substring(0, idx + 4) to after
    }

    internal fun hasEmbeddedTokenQuery(rawQuery: String?): Boolean {
        if (rawQuery.isNullOrBlank()) return false
        return rawQuery.split('&').any { pair ->
            if (pair.isEmpty()) return@any false
            val eq = pair.indexOf('=')
            val key = if (eq >= 0) pair.substring(0, eq) else pair
            val value = if (eq >= 0) pair.substring(eq + 1) else ""
            val decodedKey = runCatching { java.net.URLDecoder.decode(key, "UTF-8") }.getOrDefault(key)
            decodedKey.equals("token", ignoreCase = true) && value.isNotEmpty()
        }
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
        if (saved != target) return false
        val savedBase = canonicalHostBaseUrl(savedUrl)
        val targetBase = canonicalHostBaseUrl(targetUrl)
        return savedBase.equals(targetBase, ignoreCase = true)
    }

    /**
     * Normalizes any Redstart WebSocket URL (including agent-specific `/acp/<agentId>` endpoints,
     * `/ws`, default ports, or trailing slashes) to a stable canonical host base URL without
     * query/fragment secrets or agent subpath.
     *
     * Distinct subpath mounts on the same proxy origin (e.g., `/host-a/acp` vs `/host-b/acp`)
     * produce distinct canonical URLs.
     */
    fun canonicalHostBaseUrl(rawUrl: String): String {
        val trimmed = rawUrl.trim()
        val uri = parseValidatedWsUri(trimmed) ?: return trimmed
        val scheme = uri.scheme.lowercase(Locale.ROOT)
        val host = uri.host.lowercase(Locale.ROOT)
        val defaultPort = if (scheme == "wss") DEFAULT_WSS_PORT else DEFAULT_WS_PORT
        val authority = if (uri.port > 0 && uri.port != defaultPort) {
            "$host:${uri.port}"
        } else {
            host
        }
        val curPath = uri.rawPath.orEmpty().trimEnd('/')
        val basePath = splitTrailingAgentPath(curPath)?.first ?: when {
            curPath.endsWith("/acp") -> curPath
            curPath.endsWith("/ws") -> "${curPath.removeSuffix("/ws")}/acp"
            curPath.isEmpty() -> "/acp"
            else -> "$curPath/acp"
        }
        return "$scheme://$authority$basePath"
    }

    /**
     * Builds the target WebSocket URL for a host's canonical [baseUrl] and optional [agentId].
     */
    fun wsUrlForHostAndAgent(baseUrl: String, agentId: String?): String {
        val canonical = canonicalHostBaseUrl(baseUrl)
        val cleanAgent = agentId?.trim()?.takeIf { it.isNotEmpty() } ?: return canonical
        if (!isValidAgentSegment(cleanAgent)) return canonical
        return buildAgentWsUrl(canonical, "/acp/$cleanAgent")
    }

    fun isSameHostTarget(urlA: String, urlB: String): Boolean {
        if (parseValidatedWsUri(urlA) == null || parseValidatedWsUri(urlB) == null) return false
        val a = canonicalHostBaseUrl(urlA)
        val b = canonicalHostBaseUrl(urlB)
        return a.isNotBlank() && a.equals(b, ignoreCase = true)
    }

    fun defaultHostNameForUrl(rawUrl: String): String {
        val uri = parseValidatedWsUri(rawUrl)
        val host = uri?.host?.trim().orEmpty()
        if (host.isBlank()) return "Redstart"
        if (host == "127.0.0.1" || host.equals("localhost", ignoreCase = true)) {
            return "localhost"
        }
        return host.substringBefore('.').ifBlank { host }
    }

    fun displayHostAddress(rawUrl: String): String {
        val uri = parseValidatedWsUri(rawUrl) ?: return rawUrl.trim()
        val scheme = uri.scheme.lowercase(Locale.ROOT)
        val host = uri.host.lowercase(Locale.ROOT)
        val defaultPort = if (scheme == "wss") DEFAULT_WSS_PORT else DEFAULT_WS_PORT
        val authority = if (uri.port > 0 && uri.port != defaultPort) "$host:${uri.port}" else host
        val path = uri.rawPath.orEmpty().trimEnd('/')
        val mountPrefix = splitTrailingAgentPath(path)?.first?.removeSuffix("/acp") ?: when {
            path.endsWith("/acp") -> path.removeSuffix("/acp")
            path.endsWith("/ws") -> path.removeSuffix("/ws")
            else -> path
        }
        return if (mountPrefix.isNotBlank()) "$authority$mountPrefix" else authority
    }

    fun inferAgentIdFromUrl(wsUrl: String): String? {
        val uri = parseValidatedWsUri(wsUrl) ?: return null
        val curPath = uri.rawPath.orEmpty().trimEnd('/')
        val rawAgent = splitTrailingAgentPath(curPath)?.second ?: return null
        return runCatching { java.net.URLDecoder.decode(rawAgent, "UTF-8") }.getOrDefault(rawAgent)
            .takeIf { it.isNotBlank() }
    }

    fun buildAgentWsUrl(currentWsUrl: String, wsPath: String): String {
        val uri = parseValidatedWsUri(currentWsUrl) ?: return currentWsUrl
        val trimmedWsPath = wsPath.trim().trimEnd('/')
        if (trimmedWsPath.isEmpty() || hasUnsafePathTraversal(trimmedWsPath)) return currentWsUrl
        val agentId = splitTrailingAgentPath(trimmedWsPath)?.second
            ?: trimmedWsPath.removePrefix("/").takeUnless { it.contains('/') }
            ?: return currentWsUrl
        if (!isValidAgentSegment(agentId)) return currentWsUrl
        val curPath = uri.rawPath.orEmpty().trimEnd('/')
        val encodedAgent = encodePathSegment(agentId)
        val baseAcpPath = splitTrailingAgentPath(curPath)?.first ?: when {
            curPath.endsWith("/acp") -> curPath
            curPath.endsWith("/ws") -> "${curPath.removeSuffix("/ws")}/acp"
            curPath.isEmpty() -> "/acp"
            else -> "$curPath/acp"
        }
        val newPath = "$baseAcpPath/$encodedAgent"
        val built = buildString {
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
        return if (parseValidatedWsUri(built) != null) built else currentWsUrl
    }

    fun candidateAgentsHttpUrls(wsUrl: String): List<String> =
        candidateHttpEndpoints(wsUrl, "/agents")

    fun candidateHttpEndpoints(wsUrl: String, endpointPath: String): List<String> {
        val cleanEndpoint = if (endpointPath.startsWith("/")) endpointPath else "/$endpointPath"
        val uri = parseValidatedWsUri(wsUrl) ?: return emptyList()
        val httpScheme = if (uri.scheme.equals("wss", ignoreCase = true)) "https" else "http"
        val authority = uri.rawAuthority?.takeIf { it.isNotBlank() } ?: return emptyList()
        val curPath = uri.rawPath.orEmpty().trimEnd('/')
        val acpRoot = splitTrailingAgentPath(curPath)?.first ?: when {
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
