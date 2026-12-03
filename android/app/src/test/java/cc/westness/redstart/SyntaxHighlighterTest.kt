package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SyntaxHighlighterTest {
    @Test
    fun resolvesLanguageFromHintAndDiffFileHeader() {
        assertEquals(HighlightLanguage.RUST, resolveHighlightLanguage("rust"))
        assertEquals(HighlightLanguage.KOTLIN, resolveHighlightLanguage("kt"))
        assertEquals(HighlightLanguage.JS_TS, resolveHighlightLanguage("tsx"))
        assertEquals(HighlightLanguage.HTML_XML, resolveHighlightLanguage("html"))
        assertEquals(
            HighlightLanguage.RUST,
            resolveHighlightLanguage(
                "diff",
                "--- crates/redstart-bridge/src/terminal.rs\n+++ crates/redstart-bridge/src/terminal.rs\n+pub fn run() {}",
            ),
        )
        assertEquals(
            HighlightLanguage.KOTLIN,
            resolveHighlightLanguage(
                "",
                "--- a/android/app/src/main/java/cc/westness/redstart/MainActivity.kt\n+++ b/android/app/src/main/java/cc/westness/redstart/MainActivity.kt",
            ),
        )
    }

    @Test
    fun highlightsRustKeywordsStringsCommentsAndAttributes() {
        val annotated = highlightCodeBlock(
            """
            #[derive(Debug)]
            pub fn greet(name: &str) -> String {
                // say hello
                format!("hi {name}")
            }
            """.trimIndent(),
            HighlightLanguage.RUST,
        )
        assertTrue(annotated.text.contains("pub fn greet"))
        assertTrue(annotated.spanStyles.size >= 8)
    }

    @Test
    fun highlightsJsonKeysAndValues() {
        val annotated = highlightCodeLine("""  "method": "session/load", // rpc""", HighlightLanguage.JSON)
        assertEquals("""  "method": "session/load", // rpc""", annotated.text)
        assertTrue(annotated.spanStyles.size >= 4)
    }

    @Test
    fun highlightsHtmlDoctypeAndMalformedTagsWithoutLooping() {
        val samples = listOf(
            "<!DOCTYPE html>",
            "<!-- comment -->",
            "<> </> < >",
            """<div class="hero">Hello</div>""",
        )
        samples.forEach { sample ->
            val out = highlightCodeLine(sample, HighlightLanguage.HTML_XML)
            assertEquals(sample, out.text)
        }
    }
}
