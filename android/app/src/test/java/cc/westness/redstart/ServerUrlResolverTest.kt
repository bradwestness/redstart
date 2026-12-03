package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ServerUrlResolverTest {
    @Test
    fun infersAgentIdFromNamedEndpoint() {
        assertEquals(
            "qwen",
            ServerUrlResolver.inferAgentIdFromUrl("wss://bazzite.tailc8ba29.ts.net/acp/qwen"),
        )
        assertEquals(
            "agy",
            ServerUrlResolver.inferAgentIdFromUrl("wss://bazzite.tailc8ba29.ts.net:8444/acp/agy"),
        )
        assertNull(
            ServerUrlResolver.inferAgentIdFromUrl("wss://bazzite.tailc8ba29.ts.net/acp"),
        )
    }

    @Test
    fun buildsAgentWsUrlAcrossSubpathAndRootProxies() {
        assertEquals(
            "wss://bazzite.tailc8ba29.ts.net/acp/qwen",
            ServerUrlResolver.buildAgentWsUrl("wss://bazzite.tailc8ba29.ts.net/acp", "/acp/qwen"),
        )
        assertEquals(
            "wss://bazzite.tailc8ba29.ts.net/acp/agy",
            ServerUrlResolver.buildAgentWsUrl("wss://bazzite.tailc8ba29.ts.net/acp/qwen", "/acp/agy"),
        )
        assertEquals(
            "wss://bazzite.tailc8ba29.ts.net:8444/acp/qwen",
            ServerUrlResolver.buildAgentWsUrl("wss://bazzite.tailc8ba29.ts.net:8444/acp", "/acp/qwen"),
        )
        assertEquals(
            "wss://bazzite.tailc8ba29.ts.net:8444/acp/qwen",
            ServerUrlResolver.buildAgentWsUrl("wss://bazzite.tailc8ba29.ts.net:8444/", "/acp/qwen"),
        )
    }

    @Test
    fun derivesAgentsHttpCandidatesForBothSubpathAndRoot() {
        assertEquals(
            listOf(
                "https://bazzite.tailc8ba29.ts.net/acp/agents",
                "https://bazzite.tailc8ba29.ts.net/agents",
            ),
            ServerUrlResolver.candidateAgentsHttpUrls("wss://bazzite.tailc8ba29.ts.net/acp"),
        )
        assertEquals(
            listOf(
                "https://bazzite.tailc8ba29.ts.net:8444/acp/agents",
                "https://bazzite.tailc8ba29.ts.net:8444/agents",
            ),
            ServerUrlResolver.candidateAgentsHttpUrls("wss://bazzite.tailc8ba29.ts.net:8444/acp/qwen"),
        )
        assertEquals(
            listOf("http://127.0.0.1:9123/agents"),
            ServerUrlResolver.candidateAgentsHttpUrls("ws://127.0.0.1:9123/ws"),
        )
    }
}
