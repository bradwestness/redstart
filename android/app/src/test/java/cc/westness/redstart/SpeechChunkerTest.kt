package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Test

class SpeechChunkerTest {
    @Test
    fun streamsSentencesAndStripsMarkdown() {
        val chunker = SpeechChunker()
        val out = mutableListOf<String>()
        out += chunker.append("## Summary\n\nAll **tests** passed in ")
        out += chunker.append("`redstart-core`! Next, check [the wiki](https://redstart.westness.cc). ")
        out += chunker.append("Ready when you are")
        out += chunker.flush()

        assertEquals(
            listOf(
                "Summary",
                "All tests passed in redstart-core!",
                "Next, check the wiki.",
                "Ready when you are",
            ),
            out,
        )
    }

    @Test
    fun skipsFencedCodeBlocksEvenAcrossChunkBoundaries() {
        val chunker = SpeechChunker()
        val out = mutableListOf<String>()
        out += chunker.append("Here is the fix.\n`")
        out += chunker.append("``rust\nfn main() { println!(\"hi\"); }\n`")
        out += chunker.append("``\nEverything compiles cleanly now.")
        out += chunker.flush()

        assertEquals(
            listOf(
                "Here is the fix.",
                "Everything compiles cleanly now.",
            ),
            out,
        )
    }
}
