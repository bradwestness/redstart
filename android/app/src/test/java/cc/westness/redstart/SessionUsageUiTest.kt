package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.redstart_core.RedstartEvent

class SessionUsageUiTest {

    @Test
    fun mergePreservesMaxTokensWhenPromptResultOmitsContextWindow() {
        val fromUpdate = SessionUsageUi().merge(
            RedstartEvent.UsageUpdated(
                sessionId = "s-1",
                usedTokens = 10_452u,
                maxTokens = 1_048_576u,
                inputTokens = null,
                outputTokens = null,
                thoughtTokens = null,
                cachedReadTokens = null,
                cachedWriteTokens = null,
                costAmount = 0.04,
                costCurrency = "USD",
                rateLimitLabel = "five_hour",
                rateLimitStatus = "allowed",
                rateLimitUtilization = 0.34,
                rateLimitResetsAt = "2026-12-04T19:00:00Z",
            ),
        )
        val merged = fromUpdate.merge(
            RedstartEvent.UsageUpdated(
                sessionId = "s-1",
                usedTokens = 10_452u,
                maxTokens = 0u,
                inputTokens = 10_429u,
                outputTokens = 23u,
                thoughtTokens = 20u,
                cachedReadTokens = 6_200u,
                cachedWriteTokens = 0u,
                costAmount = null,
                costCurrency = null,
                rateLimitLabel = null,
                rateLimitStatus = null,
                rateLimitUtilization = null,
                rateLimitResetsAt = null,
            ),
        )

        assertEquals(10_452uL, merged.usedTokens)
        assertEquals(1_048_576uL, merged.maxTokens)
        assertEquals(10_429uL, merged.inputTokens)
        assertEquals(23uL, merged.outputTokens)
        assertEquals(20uL, merged.thoughtTokens)
        assertEquals(6_200uL, merged.cachedReadTokens)
        assertEquals(0.04, merged.costAmount!!, 0.0001)
        assertEquals("five_hour", merged.rateLimitLabel)
        assertEquals(0.34, merged.rateLimitUtilization!!, 0.0001)
    }
}
