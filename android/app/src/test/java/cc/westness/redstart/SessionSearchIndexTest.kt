package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SessionSearchIndexTest {
    @Test
    fun buildsSafePrefixFtsQueryFromPunctuatedInput() {
        assertNull(buildFtsQuery("  / - ! "))
        assertEquals("session* close*", buildFtsQuery("session/close"))
        assertEquals("clippy* pedantic* terminal* rs*", buildFtsQuery("Clippy pedantic terminal.rs!"))
    }

    @Test
    fun indexesAndSearchesConversationTurnsWithSnippets() {
        val context = RuntimeEnvironment.getApplication()
        val index = SessionSearchIndex(context)
        try {
            index.indexSession(
                sessionId = "sess-rust",
                items = listOf(
                    TimelineItem.Chat(id = "1", sender = "You", body = "Fix the clippy pedantic warning in terminal.rs"),
                    TimelineItem.Chat(id = "2", sender = "Agent", body = "Extracted spawn_pipe_reader to shorten handle_create."),
                ),
            )
            index.indexSession(
                sessionId = "sess-ui",
                items = listOf(
                    TimelineItem.Chat(id = "3", sender = "You", body = "Make the push to talk button full height"),
                ),
            )

            val rustHits = index.search("spawn_pipe")
            assertEquals(setOf("sess-rust"), rustHits.keys)
            assertTrue(rustHits["sess-rust"].orEmpty().contains("spawn_pipe_reader"))

            val uiHits = index.search("push talk")
            assertEquals(setOf("sess-ui"), uiHits.keys)
            assertTrue(uiHits["sess-ui"].orEmpty().contains("push to talk"))
        } finally {
            index.close()
        }
    }
}
