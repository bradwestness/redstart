package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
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

    @Test
    fun preservesPreEncodedPathSegmentsWithoutDoubleEncoding() {
        val seg = ServerUrlResolver.encodePathSegment("ses:2026 01/02+3")
        assertEquals("ses%3A2026%2001%2F02%2B3", seg)
        val urls = ServerUrlResolver.candidateHttpEndpoints(
            "wss://my-host.tail12345.ts.net:8444/acp/agy",
            "/api/sessions/$seg/open",
        )
        assertEquals(
            listOf(
                "https://my-host.tail12345.ts.net:8444/acp/api/sessions/ses%3A2026%2001%2F02%2B3/open",
                "https://my-host.tail12345.ts.net:8444/api/sessions/ses%3A2026%2001%2F02%2B3/open",
            ),
            urls,
        )
    }

    @Test
    fun rejectsHostlessAndUserInfoUrls() {
        assertEquals(emptyList<String>(), ServerUrlResolver.candidateHttpEndpoints("ws:///acp", "/agents"))
        assertEquals(emptyList<String>(), ServerUrlResolver.candidateHttpEndpoints("wss://user:pass@host.ts.net/acp", "/agents"))
        assertNull(ServerUrlResolver.normalizedOrigin("wss://user@host.ts.net/acp"))
        assertNull(ServerUrlResolver.normalizedOrigin("ws:///acp"))
    }

    @Test
    fun tokenReuseEnforcesStrictOriginAndPreventsDowngradeOrCrossPortLeak() {
        assertTrue(
            ServerUrlResolver.canReuseTokenFor(
                "wss://workstation.tail12345.ts.net/acp",
                "wss://workstation.tail12345.ts.net:443/acp/claude",
            ),
        )
        assertFalse(
            ServerUrlResolver.canReuseTokenFor(
                "wss://workstation.tail12345.ts.net/acp",
                "ws://workstation.tail12345.ts.net/acp",
            ),
        )
        assertFalse(
            ServerUrlResolver.canReuseTokenFor(
                "wss://workstation.tail12345.ts.net:8444/acp",
                "wss://workstation.tail12345.ts.net:9999/acp",
            ),
        )
        assertFalse(
            ServerUrlResolver.canReuseTokenFor(
                "ws://127.0.0.1:9123/acp",
                "ws://127.0.0.1:9999/acp",
            ),
        )
    }
}
