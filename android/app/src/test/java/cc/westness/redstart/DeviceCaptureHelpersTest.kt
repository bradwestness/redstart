package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DeviceCaptureHelpersTest {
    @Test
    fun parsesNfcTriggerUriWithAllParameters() {
        val parsed = DeviceCaptureHelpers.parseTriggerUri(
            "redstart://trigger?cwd=%2Fhome%2Fbrad%2Fsource%2Frepos%2Fredstart&prompt=Check+git+status&agent=agy&autoSend=true",
        )
        assertEquals("/home/brad/source/repos/redstart", parsed?.cwd)
        assertEquals("Check git status", parsed?.prompt)
        assertEquals("agy", parsed?.agent)
        assertTrue(parsed?.autoSend == true)
    }

    @Test
    fun parsesPromptOnlyTriggerWithDefaultAutoSendFalse() {
        val parsed = DeviceCaptureHelpers.parseTriggerUri(
            "redstart://trigger?prompt=Check%203D%20printer%20status",
        )
        assertNull(parsed?.cwd)
        assertEquals("Check 3D printer status", parsed?.prompt)
        assertFalse(parsed?.autoSend == true)
    }

    @Test
    fun rejectsNonTriggerOrEmptyUris() {
        assertNull(DeviceCaptureHelpers.parseTriggerUri("redstart://connect?url=wss://host/acp"))
        assertNull(DeviceCaptureHelpers.parseTriggerUri("redstart://trigger"))
        assertNull(DeviceCaptureHelpers.parseTriggerUri("https://example.com"))
        assertNull(DeviceCaptureHelpers.parseTriggerUri(""))
    }

    @Test
    fun formatsLocationContextWithAndWithoutCity() {
        assertEquals(
            "[Location: Austin, TX, US (30.2672, -97.7431)]",
            DeviceCaptureHelpers.formatLocationContext(
                latitude = 30.2672,
                longitude = -97.7431,
                locality = "Austin",
                adminArea = "TX",
                countryCode = "US",
            ),
        )
        assertEquals(
            "[Location: 30.2672, -97.7431]",
            DeviceCaptureHelpers.formatLocationContext(
                latitude = 30.2672,
                longitude = -97.7431,
            ),
        )
    }
}
