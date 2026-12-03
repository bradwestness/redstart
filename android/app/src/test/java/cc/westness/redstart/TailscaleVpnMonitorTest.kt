package cc.westness.redstart

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TailscaleVpnMonitorTest {
    @Test
    fun detectsTailscaleMagicDnsAndCgnatUrls() {
        assertTrue(TailscaleDetector.isTailscaleUrl("wss://bazzite.tailc8ba29.ts.net/acp"))
        assertTrue(TailscaleDetector.isTailscaleUrl("wss://100.64.0.1:8444/acp"))
        assertTrue(TailscaleDetector.isTailscaleUrl("wss://100.127.255.254/acp"))
        assertTrue(TailscaleDetector.isTailscaleUrl("wss://[fd7a:115c:a1e0::1]:8444/acp"))

        assertFalse(TailscaleDetector.isTailscaleUrl("ws://127.0.0.1:9123/acp"))
        assertFalse(TailscaleDetector.isTailscaleUrl("wss://100.63.0.1/acp"))
        assertFalse(TailscaleDetector.isTailscaleUrl("wss://100.128.0.1/acp"))
        assertFalse(TailscaleDetector.isTailscaleUrl("wss://example.com/acp"))
        assertFalse(TailscaleDetector.isTailscaleUrl(""))
    }

    @Test
    fun detectsTailscaleInterfaceAddresses() {
        assertTrue(TailscaleDetector.isTailscaleAddress("100.100.100.100"))
        assertTrue(TailscaleDetector.isTailscaleAddress("fd7a:115c:a1e0::ab12%tun0"))
        assertFalse(TailscaleDetector.isTailscaleAddress("192.168.1.50"))
        assertFalse(TailscaleDetector.isTailscaleAddress("fe80::1"))
    }

    @Test
    fun identifiesUnreachableNetworkErrors() {
        assertTrue(TailscaleDetector.isLikelyUnreachableError("failed to lookup address information: No address associated with hostname"))
        assertTrue(TailscaleDetector.isLikelyUnreachableError("connection timed out after 20 seconds"))
        assertTrue(TailscaleDetector.isLikelyUnreachableError("Network is unreachable"))
        assertFalse(TailscaleDetector.isLikelyUnreachableError("HTTP 401 Unauthorized"))
        assertFalse(TailscaleDetector.isLikelyUnreachableError(null))
    }
}
