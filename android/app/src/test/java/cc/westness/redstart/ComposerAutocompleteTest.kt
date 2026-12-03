package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ComposerAutocompleteTest {

    @Test
    fun findActiveFileMentionHandlesBoundariesAndEmails() {
        assertEquals(ActiveFileMention(0, 1, ""), findActiveFileMention("@"))
        assertEquals(ActiveFileMention(8, 12, "web"), findActiveFileMention("look at @web"))
        assertEquals(ActiveFileMention(5, 11, "src/m"), findActiveFileMention("see (@src/m"))
        assertEquals(
            ActiveFileMention(4, 9, "main"),
            findActiveFileMention("fix @main right now", caret = 9),
        )
        assertNull(findActiveFileMention("email user@example.com"))
        assertNull(findActiveFileMention("check @web.rs next"))
        assertNull(findActiveFileMention("plain text without at"))
    }

    @Test
    fun filterWorkspaceFileMentionsRanksBasenameDirtyAndFuzzy() {
        val files = listOf(
            "crates/redstart-server/src/server.rs",
            "crates/redstart-server/src/web.rs",
            "crates/redstart-server/src/web_assets.rs",
            "crates/redstart-server/assets/web.css",
            "README.md",
        )
        val dirty = mapOf(
            "crates/redstart-server/src/web_assets.rs" to "M",
        )

        // Bare @ puts dirty files first.
        val bare = filterWorkspaceFileMentions("", files, dirty)
        assertEquals("crates/redstart-server/src/web_assets.rs", bare.first().path)
        assertEquals("M", bare.first().gitStatus)

        // Basename prefix ranks ahead of path matches; dirty tie-breaks ahead of clean.
        val web = filterWorkspaceFileMentions("web", files, dirty)
        assertEquals("crates/redstart-server/src/web_assets.rs", web[0].path)
        assertEquals("crates/redstart-server/src/web.rs", web[1].path)
        assertEquals("crates/redstart-server/assets/web.css", web[2].path)

        // Subsequence fuzzy match finds web_assets.rs from "w_a".
        val fuzzy = filterWorkspaceFileMentions("w_a", files, dirty)
        assertEquals(listOf("crates/redstart-server/src/web_assets.rs"), fuzzy.map { it.path })
    }

    @Test
    fun applyFileMentionReplacesOnlyActiveToken() {
        val input = "please check @web in detail"
        val mention = findActiveFileMention(input, caret = 17)!!
        assertEquals(
            "please check @crates/redstart-server/src/web.rs in detail",
            applyFileMention(input, mention, "crates/redstart-server/src/web.rs"),
        )

        val tailInput = "review @read"
        val tailMention = findActiveFileMention(tailInput)!!
        assertEquals(
            "review @README.md ",
            applyFileMention(tailInput, tailMention, "README.md"),
        )
    }
}
