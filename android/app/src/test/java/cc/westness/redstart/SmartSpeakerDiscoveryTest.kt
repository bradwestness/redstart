package cc.westness.redstart

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class SmartSpeakerDiscoveryTest {
    @Test
    fun parseSpeakerDiscoverResponseDecodesSpeakersAndTtsStatus() {
        val raw = JSONObject(
            """
            {
              "speakers": [
                {
                  "id": "nest-1",
                  "name": "Office Nest Mini",
                  "model": "Google Nest Mini",
                  "host": "192.168.1.42",
                  "port": 8009,
                  "url": "cast://192.168.1.42:8009"
                }
              ],
              "tts": {
                "neural_configured": true,
                "neural_host": "127.0.0.1:8880",
                "os_fallback": "espeak-ng",
                "ready": true
              }
            }
            """.trimIndent(),
        )
        val parsed = PushApiClient.parseSpeakerDiscoverResponse(raw)
        assertEquals(1, parsed.speakers.size)
        assertEquals("Office Nest Mini", parsed.speakers[0].name)
        assertEquals("cast://192.168.1.42:8009", parsed.speakers[0].url)
        assertEquals(8009, parsed.speakers[0].port)
        assertTrue(parsed.tts.neuralConfigured)
        assertEquals("127.0.0.1:8880", parsed.tts.neuralHost)
        assertTrue(parsed.tts.ready)
    }

    @Test
    fun wellKnownToolParserRecognizesSpeakOnSpeaker() {
        val view = parseWellKnownToolDetail(
            title = "speak_on_speaker",
            detail = "text: Build passed on main\nspeaker: Office",
        )
        assertTrue(view is WellKnownToolView.KeyValueSummary)
        val summary = view as WellKnownToolView.KeyValueSummary
        assertFalse(summary.body.isNullOrBlank())
    }
}
