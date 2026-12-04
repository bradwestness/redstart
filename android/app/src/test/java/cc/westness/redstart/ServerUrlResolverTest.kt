package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ServerUrlResolverTest {
    @Test
    fun infersAgentIdFromNamedEndpoint() {
        assertEquals(
            "qwen",
            ServerUrlResolver.inferAgentIdFromUrl("wss://my-host.tail12345.ts.net/acp/qwen"),
        )
        assertEquals(
            "agy",
            ServerUrlResolver.inferAgentIdFromUrl("wss://my-host.tail12345.ts.net:8444/acp/agy"),
        )
        assertNull(
            ServerUrlResolver.inferAgentIdFromUrl("wss://my-host.tail12345.ts.net/acp"),
        )
    }

    @Test
    fun buildsAgentWsUrlAcrossSubpathAndRootProxies() {
        assertEquals(
            "wss://my-host.tail12345.ts.net/acp/qwen",
            ServerUrlResolver.buildAgentWsUrl("wss://my-host.tail12345.ts.net/acp", "/acp/qwen"),
        )
        assertEquals(
            "wss://my-host.tail12345.ts.net/acp/agy",
            ServerUrlResolver.buildAgentWsUrl("wss://my-host.tail12345.ts.net/acp/qwen", "/acp/agy"),
        )
        assertEquals(
            "wss://my-host.tail12345.ts.net:8444/acp/qwen",
            ServerUrlResolver.buildAgentWsUrl("wss://my-host.tail12345.ts.net:8444/acp", "/acp/qwen"),
        )
        assertEquals(
            "wss://my-host.tail12345.ts.net:8444/acp/qwen",
            ServerUrlResolver.buildAgentWsUrl("wss://my-host.tail12345.ts.net:8444/", "/acp/qwen"),
        )
    }

    @Test
    fun derivesAgentsHttpCandidatesForBothSubpathAndRoot() {
        assertEquals(
            listOf(
                "https://my-host.tail12345.ts.net/acp/agents",
                "https://my-host.tail12345.ts.net/agents",
            ),
            ServerUrlResolver.candidateAgentsHttpUrls("wss://my-host.tail12345.ts.net/acp"),
        )
        assertEquals(
            listOf(
                "https://my-host.tail12345.ts.net:8444/acp/agents",
                "https://my-host.tail12345.ts.net:8444/agents",
            ),
            ServerUrlResolver.candidateAgentsHttpUrls("wss://my-host.tail12345.ts.net:8444/acp/qwen"),
        )
        assertEquals(
            listOf("http://127.0.0.1:9123/agents"),
            ServerUrlResolver.candidateAgentsHttpUrls("ws://127.0.0.1:9123/ws"),
        )
    }
}
