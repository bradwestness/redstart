package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class BridgeUrlResolverTest {
    @Test
    fun infersAgentIdFromNamedEndpoint() {
        assertEquals(
            "qwen",
            BridgeUrlResolver.inferAgentIdFromUrl("wss://bazzite.tailc8ba29.ts.net/acp/qwen"),
        )
        assertEquals(
            "agy",
            BridgeUrlResolver.inferAgentIdFromUrl("wss://bazzite.tailc8ba29.ts.net:8444/acp/agy"),
        )
        assertNull(
            BridgeUrlResolver.inferAgentIdFromUrl("wss://bazzite.tailc8ba29.ts.net/acp"),
        )
    }

    @Test
    fun buildsAgentWsUrlAcrossSubpathAndRootProxies() {
        assertEquals(
            "wss://bazzite.tailc8ba29.ts.net/acp/qwen",
            BridgeUrlResolver.buildAgentWsUrl("wss://bazzite.tailc8ba29.ts.net/acp", "/acp/qwen"),
        )
        assertEquals(
            "wss://bazzite.tailc8ba29.ts.net/acp/agy",
            BridgeUrlResolver.buildAgentWsUrl("wss://bazzite.tailc8ba29.ts.net/acp/qwen", "/acp/agy"),
        )
        assertEquals(
            "wss://bazzite.tailc8ba29.ts.net:8444/acp/qwen",
            BridgeUrlResolver.buildAgentWsUrl("wss://bazzite.tailc8ba29.ts.net:8444/acp", "/acp/qwen"),
        )
        assertEquals(
            "wss://bazzite.tailc8ba29.ts.net:8444/acp/qwen",
            BridgeUrlResolver.buildAgentWsUrl("wss://bazzite.tailc8ba29.ts.net:8444/", "/acp/qwen"),
        )
    }

    @Test
    fun derivesAgentsHttpCandidatesForBothSubpathAndRoot() {
        assertEquals(
            listOf(
                "https://bazzite.tailc8ba29.ts.net/acp/agents",
                "https://bazzite.tailc8ba29.ts.net/agents",
            ),
            BridgeUrlResolver.candidateAgentsHttpUrls("wss://bazzite.tailc8ba29.ts.net/acp"),
        )
        assertEquals(
            listOf(
                "https://bazzite.tailc8ba29.ts.net:8444/acp/agents",
                "https://bazzite.tailc8ba29.ts.net:8444/agents",
            ),
            BridgeUrlResolver.candidateAgentsHttpUrls("wss://bazzite.tailc8ba29.ts.net:8444/acp/qwen"),
        )
        assertEquals(
            listOf("http://127.0.0.1:9123/agents"),
            BridgeUrlResolver.candidateAgentsHttpUrls("ws://127.0.0.1:9123/ws"),
        )
    }
}
