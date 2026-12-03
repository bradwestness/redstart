package cc.westness.redstart

import java.net.URI

/**
 * Pure URL helpers for deriving multi-agent WebSocket and `/agents` HTTP endpoints
 * across both root-proxied (`:8444/acp`) and subpath-proxied (`:443/acp`) Tailscale Serve setups.
 */
object ServerUrlResolver {
    fun inferAgentIdFromUrl(wsUrl: String): String? {
        val path = runCatching { URI(wsUrl).path }.getOrNull()?.trimEnd('/') ?: return null
        val idx = path.indexOf("/acp/")
        if (idx >= 0) {
            return path.substring(idx + 5).substringBefore('/').takeIf { it.isNotBlank() }
        }
        return null
    }

    fun buildAgentWsUrl(currentWsUrl: String, wsPath: String): String {
        return runCatching {
            val uri = URI(currentWsUrl)
            val agentId = wsPath.trimEnd('/').substringAfterLast('/')
            val curPath = uri.path.orEmpty().trimEnd('/')
            val newPath = when {
                curPath.contains("/acp/") -> "${curPath.substringBefore("/acp/")}/acp/$agentId"
                curPath.endsWith("/acp") -> "$curPath/$agentId"
                curPath.endsWith("/ws") -> "${curPath.removeSuffix("/ws")}/acp/$agentId"
                curPath.isEmpty() -> "/acp/$agentId"
                else -> "$curPath/acp/$agentId"
            }
            val base = URI(uri.scheme, uri.userInfo, uri.host, uri.port, newPath, null, null).toString()
            buildString {
                append(base)
                if (!uri.rawQuery.isNullOrEmpty()) {
                    append('?')
                    append(uri.rawQuery)
                }
                if (!uri.rawFragment.isNullOrEmpty()) {
                    append('#')
                    append(uri.rawFragment)
                }
            }
        }.getOrDefault(currentWsUrl)
    }

    fun candidateAgentsHttpUrls(wsUrl: String): List<String> =
        candidateHttpEndpoints(wsUrl, "/agents")

    fun candidateHttpEndpoints(wsUrl: String, endpointPath: String): List<String> {
        val cleanEndpoint = if (endpointPath.startsWith("/")) endpointPath else "/$endpointPath"
        return runCatching {
            val uri = URI(wsUrl)
            val httpScheme = when (uri.scheme?.lowercase()) {
                "wss" -> "https"
                "ws" -> "http"
                else -> return emptyList()
            }
            val curPath = uri.path.orEmpty().trimEnd('/')
            val acpRoot = when {
                curPath.contains("/acp/") -> "${curPath.substringBefore("/acp/")}/acp"
                curPath.endsWith("/acp") -> curPath
                curPath.endsWith("/ws") -> curPath.removeSuffix("/ws")
                else -> curPath
            }
            val strippedRoot = acpRoot.removeSuffix("/acp")
            listOf(
                URI(httpScheme, uri.userInfo, uri.host, uri.port, "$acpRoot$cleanEndpoint", null, null).toString(),
                URI(httpScheme, uri.userInfo, uri.host, uri.port, "$strippedRoot$cleanEndpoint", null, null).toString(),
            ).distinct()
        }.getOrDefault(emptyList())
    }
}
