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
                "--- crates/redstart-server/src/terminal.rs\n+++ crates/redstart-server/src/terminal.rs\n+pub fn run() {}",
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

    @Test
    fun resolvesLanguageFromCommitLabelsAndToolTitles() {
        assertEquals(
            HighlightLanguage.RUST,
            resolveHighlightLanguage("crates/redstart-server/src/web.rs  +24 -3", "@@ -1,3 +1,5 @@\n+pub fn x() {}"),
        )
        assertEquals(
            HighlightLanguage.RUST,
            resolveHighlightLanguage("lib.rs"),
        )
        assertEquals(
            HighlightLanguage.KOTLIN,
            resolveHighlightLanguage("diff", "diff --git a/MainActivity.kt b/MainActivity.kt\nindex 123..456\n@@ -1 +1 @@\n+val x = 1"),
        )
    }

    @Test
    fun highlightsLineNumberedReadOutput() {
        val line = "599: pub fn build_permission_response(id: u64)"
        val out = highlightCodeLine(line, HighlightLanguage.RUST)
        assertEquals(line, out.text)
        assertTrue(out.spanStyles.any { it.item.color == SyntaxPalette.Dark.comment && it.start == 0 && it.end == 5 })
        assertTrue(out.spanStyles.any { it.item.color == SyntaxPalette.Dark.keyword })
    }

    @Test
    fun formatsArbitraryAndTruncatedToolJsonToKv() {
        val raw = """{"Role":"Auditor","TypeName":"research","steps":[{"status":"done","title":"Audit"}]}"""
        val formatted = formatToolJsonToKv(raw)
        assertTrue(formatted != null && formatted.contains("Role: Auditor"))
        assertTrue(formatted!!.contains("- status: done"))

        val truncated = """{"Prompt":"Perform a ruthless audit of the codebase\n… (truncated)"""
        val partial = formatToolJsonToKv(truncated)
        assertTrue(partial != null && partial.contains("Prompt: Perform a ruthless audit"))
    }

    @Test
    fun parsesWellKnownChecklistAndSubagentTools() {
        val checklistJson = """{"steps":[{"status":"done","title":"Step A"},{"status":"in_progress","title":"Step B"}]}"""
        val parsed = parseWellKnownToolDetail("Run update_steps", checklistJson) as WellKnownToolView.Checklist
        assertEquals(2, parsed.steps.size)
        assertEquals(1, parsed.completedCount)
        assertEquals("Step A", parsed.steps[0].title)

        val checklistKv = "steps:\n  - status: done\n    title: Step One\n  - status: pending\n    title: Step Two"
        val parsedKv = parseWellKnownToolDetail("Run update_steps", checklistKv) as WellKnownToolView.Checklist
        assertEquals(2, parsedKv.steps.size)
        assertEquals(1, parsedKv.completedCount)

        val subagentKv = "Role: Code Auditor\nTypeName: research\nPrompt: Check all files"
        val parsedSub = parseWellKnownToolDetail("Run invoke_subagent", subagentKv) as WellKnownToolView.Subagent
        assertEquals("Code Auditor", parsedSub.role)
        assertEquals("research", parsedSub.typeName)
        assertEquals("Check all files", parsedSub.prompt)
    }

    @Test
    fun parsesAskQuestionFromKvAndJson() {
        val kvPayload = """
            questions:
              - is_multi_select: false
                options:
                  - (Recommended) Inspect first
                  - Archive right away
                question: Which path do you want to take?
        """.trimIndent()
        val parsedKv = parseWellKnownToolDetail("Run ask_question", kvPayload) as WellKnownToolView.QuestionPrompt
        assertEquals(1, parsedKv.questions.size)
        assertEquals("Which path do you want to take?", parsedKv.questions[0].question)
        assertEquals(false, parsedKv.questions[0].multiSelect)
        assertEquals(2, parsedKv.questions[0].options.size)
        assertEquals("(Recommended) Inspect first", parsedKv.questions[0].options[0].label)

        val jsonPayload = """{"questions":[{"question":"Pick targets","is_multi_select":true,"options":["Android","Web UI"]}]}"""
        val parsedJson = parseWellKnownToolDetail("Run ask_question", jsonPayload) as WellKnownToolView.QuestionPrompt
        assertEquals(1, parsedJson.questions.size)
        assertEquals(true, parsedJson.questions[0].multiSelect)
        assertEquals(listOf("Android", "Web UI"), parsedJson.questions[0].options.map { it.label })

        // OpenCode (`question` with `multiple`) & Codex (`request_user_input`)
        val openCodeJson = """{"questions":[{"question":"Deploy where?","header":"Target","multiple":true,"options":[{"label":"Staging","description":"Test env"}]}]}"""
        val parsedOc = parseWellKnownToolDetail("Run question", openCodeJson) as WellKnownToolView.QuestionPrompt
        assertEquals(true, parsedOc.questions[0].multiSelect)
        assertEquals("Target", parsedOc.questions[0].header)
        assertEquals("Test env", parsedOc.questions[0].options[0].description)

        // Codex `update_plan` (`plan` + `step`) & Gemini `write_todos` (`todos` + `description`)
        val codexPlan = """{"plan":[{"step":"Run cargo test","status":"completed"},{"step":"Push branch","status":"in_progress"}]}"""
        val parsedPlan = parseWellKnownToolDetail("Run update_plan", codexPlan) as WellKnownToolView.Checklist
        assertEquals(2, parsedPlan.steps.size)
        assertEquals(1, parsedPlan.completedCount)
        assertEquals("Run cargo test", parsedPlan.steps[0].title)

        val geminiTodos = """{"todos":[{"description":"Inspect logs","status":"pending"}]}"""
        val parsedGemini = parseWellKnownToolDetail("Run write_todos", geminiTodos) as WellKnownToolView.Checklist
        assertEquals("Inspect logs", parsedGemini.steps[0].title)

        // Web fetch & memory tools
        val fetchSummary = parseWellKnownToolDetail("Run web_fetch", "url: https://example.com\nprompt: Summarize") as WellKnownToolView.KeyValueSummary
        assertEquals("Summarize", fetchSummary.body)
        assertTrue(fetchSummary.badges.any { it.contains("example.com") })
    }
}
