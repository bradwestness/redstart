package cc.westness.redstart

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class InlineDiffReviewTest {

    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun computesTurnVsUncommittedSummariesAndResolvesScope() {
        val gitStatus = GitStatusUi(
            isRepo = true,
            branch = "main",
            files = listOf(
                GitFileChangeUi(path = "src/a.rs", status = "M", staged = false, added = 10, removed = 2),
                GitFileChangeUi(path = "src/b.rs", status = "A", staged = true, added = 20, removed = 0),
            ),
        )
        val items = listOf(
            TimelineItem.Chat(id = "u1", sender = "You", body = "first turn"),
            TimelineItem.Tool(
                id = "t0",
                toolCallId = "old",
                title = "edit_file",
                kind = "edit",
                status = "completed",
                detail = "--- a/src/old.rs\n+++ b/src/old.rs\n@@ -1 +1 @@\n-old\n+new",
            ),
            TimelineItem.Chat(id = "u2", sender = "You", body = "second turn"),
            TimelineItem.Tool(
                id = "t1",
                toolCallId = "new",
                title = "edit_file",
                kind = "edit",
                status = "completed",
                detail = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1,2 @@\n-old\n+one\n+two",
            ),
        )

        val uncommitted = InlineDiffReviewLogic.computeUncommittedSummary(gitStatus)
        assertEquals(2, uncommitted.fileCount)
        assertEquals(30, uncommitted.added)
        assertEquals(2, uncommitted.removed)

        val turn = InlineDiffReviewLogic.computeTurnEditSummary(items, "/repo", gitStatus)
        assertEquals(1, turn.fileCount)
        assertEquals(2, turn.added)
        assertEquals(1, turn.removed)
        assertEquals(listOf("src/a.rs"), turn.paths)

        val defaultResolved = InlineDiffReviewLogic.resolveActiveSummaries(
            items = items,
            cwd = "/repo",
            gitStatus = gitStatus,
            reviewState = InlineDiffReviewState(),
        )
        assertEquals(ChangesPillScope.UNCOMMITTED, defaultResolved.active.scope)

        val turnPicked = InlineDiffReviewLogic.resolveActiveSummaries(
            items = items,
            cwd = "/repo",
            gitStatus = gitStatus,
            reviewState = InlineDiffReviewState(preferredScope = ChangesPillScope.TURN, userPickedScope = true),
        )
        assertEquals(ChangesPillScope.TURN, turnPicked.active.scope)
    }

    @Test
    fun formatsMultiFilePromptWithDynamicFencesAndIsolatesCwd() {
        var reviewState = InlineDiffReviewState()
        val (s1, ok1) = InlineDiffReviewLogic.upsertComment(
            state = reviewState,
            cwd = "/repo-a",
            anchor = InlineDiffAnchor("src/z.rs", InlineDiffSide.NEW, 42, codeSnippet = "val x = foo()"),
            commentText = "Handle null case.",
            nextId = "c1",
            nowMs = 1L,
        )
        assertTrue(ok1)
        val (s2, ok2) = InlineDiffReviewLogic.upsertComment(
            state = s1,
            cwd = "/repo-a",
            anchor = InlineDiffAnchor("src/a.rs", InlineDiffSide.OLD, 10, codeSnippet = "val s = \"```md```\""),
            commentText = "Keep compatibility.",
            nextId = "c2",
            nowMs = 2L,
        )
        assertTrue(ok2)
        val (s3, ok3) = InlineDiffReviewLogic.upsertComment(
            state = s2,
            cwd = "/repo-a",
            anchor = InlineDiffAnchor(
                path = "src/a.rs",
                side = InlineDiffSide.HUNK,
                lineStart = 5,
                hunkHeader = "@@ -5,2 +5,3 @@ fun run()",
                codeSnippet = "@@ -5,2 +5,3 @@ fun run()",
            ),
            commentText = "Extract helper.",
            nextId = "c3",
            nowMs = 3L,
        )
        assertTrue(ok3)
        val (s4, ok4) = InlineDiffReviewLogic.upsertComment(
            state = s3,
            cwd = "/repo-b",
            anchor = InlineDiffAnchor("other.rs", InlineDiffSide.NEW, 1, codeSnippet = "fn o() {}"),
            commentText = "Other workspace.",
            nextId = "c4",
            nowMs = 4L,
        )
        assertTrue(ok4)
        reviewState = s4

        val repoAComments = InlineDiffReviewLogic.commentsForCwd(reviewState.comments, "/repo-a")
        assertEquals(3, repoAComments.size)

        val prompt = InlineDiffReviewLogic.formatReviewPrompt(repoAComments)
        assertTrue(prompt.contains("### `src/a.rs`"))
        assertTrue(prompt.contains("### `src/z.rs`"))
        assertTrue(prompt.indexOf("### `src/a.rs`") < prompt.indexOf("### `src/z.rs`"))
        assertTrue(prompt.contains("**Hunk** (`@@ -5,2 +5,3 @@ fun run()`)"))
        assertTrue(prompt.contains("**Old line 10** (`src/a.rs:10`, removed)"))
        assertTrue(prompt.contains("````"))
        assertTrue(prompt.contains("**Line 42** (`src/z.rs:42`)"))
        assertFalse(prompt.contains("other.rs"))
    }

    @Test
    fun coordinatorDispatchesReviewAndHostSwitchClearsReviewState() {
        val dispatched = mutableListOf<String>()
        val flow = MutableStateFlow(RedstartUiState(cwd = "/repo"))
        val coord = InlineDiffReviewCoordinator(flow) { dispatched.add(it) }

        assertTrue(
            coord.upsertComment(
                InlineDiffAnchor("src/Main.kt", InlineDiffSide.NEW, 15, codeSnippet = "println(x)"),
                "Use logger instead.",
            ),
        )
        assertEquals(1, flow.value.inlineReview.comments.size)
        assertTrue(coord.sendReview())
        assertEquals(1, dispatched.size)
        assertTrue(dispatched.first().contains("src/Main.kt:15"))
        assertTrue(flow.value.inlineReview.comments.isEmpty())

        assertTrue(
            coord.upsertComment(
                InlineDiffAnchor("src/Main.kt", InlineDiffSide.NEW, 20, codeSnippet = "return"),
                "Pending comment before host switch",
            ),
        )
        val afterSwitch = SessionLifecycleReducers.applyConnectStart(
            current = flow.value,
            trimmedUrl = "wss://other.ts.net/ws",
            cwd = "/other",
            token = null,
            hostName = "other",
            isAutoReconnect = false,
            switchingTarget = true,
            switchingHost = true,
        )
        assertTrue(afterSwitch.inlineReview.comments.isEmpty())
    }

    @Test
    fun composeChangesPillAndInlineDiffCommentCardsRenderAndRespond() {
        var toggled = false
        var sent = false
        val summary = ChangesPillSummary(
            scope = ChangesPillScope.UNCOMMITTED,
            fileCount = 2,
            added = 12,
            removed = 3,
            paths = listOf("src/a.rs", "src/b.rs"),
        )
        val pillData = ChangesPillUiData(
            active = summary,
            hasTurn = true,
            hasUncommitted = true,
            queuedCommentCount = 1,
            onOpenChanges = {},
            onToggleScope = { toggled = true },
            onOpenReviewQueue = {},
            onSendReview = { sent = true },
        )
        val comment = InlineDiffComment(
            id = "c1",
            cwd = "/repo",
            path = "src/a.rs",
            side = InlineDiffSide.NEW,
            lineStart = 2,
            codeSnippet = "val b = 2",
            comment = "Prefer immutable list",
        )
        val actions = InlineDiffReviewActions(
            comments = listOf(comment),
            onUpsertComment = { _, _, _ -> true },
            onRemoveComment = {},
            onClearComments = {},
            onSendReview = { true },
        )

        composeRule.setContent {
            androidx.compose.foundation.layout.Column {
                androidx.compose.foundation.layout.Row {
                    ChangesReviewPillRow(pillData)
                }
                StructuredDiffTable(
                    patch = "@@ -1,1 +1,2 @@\n val a = 1\n+val b = 2",
                    highlight = null,
                    filePath = "src/a.rs",
                    reviewActions = actions,
                )
            }
        }

        composeRule.onNodeWithText("+12").assertIsDisplayed()
        composeRule.onNodeWithText("-3").assertIsDisplayed()
        composeRule.onNodeWithText("2 files").assertIsDisplayed()
        composeRule.onNodeWithText("All").performClick()
        assertTrue(toggled)
        composeRule.onNodeWithText("Review (1)").assertIsDisplayed()
        composeRule.onNodeWithText("Send").performClick()
        assertTrue(sent)
        composeRule.onNodeWithText("Prefer immutable list").assertIsDisplayed()
    }

    @Test
    fun preservesTopLevelAAndBDirectoriesInPathsAndPrompts() {
        assertEquals("a/foo.ts", InlineDiffReviewLogic.normalizeDiffPath("a/foo.ts"))
        assertEquals("b/bar.ts", InlineDiffReviewLogic.normalizeDiffPath("b/bar.ts"))
        assertEquals("a/foo.ts", InlineDiffReviewLogic.normalizeDiffPath("/repo/a/foo.ts", "/repo"))

        val gitStatus = GitStatusUi(
            isRepo = true,
            branch = "main",
            files = listOf(
                GitFileChangeUi(path = "a/foo.ts", status = "M", staged = false, added = 2, removed = 1),
                GitFileChangeUi(path = "b/bar.ts", status = "M", staged = false, added = 1, removed = 0),
                GitFileChangeUi(path = "src/other.ts", status = "M", staged = false, added = 5, removed = 2),
            ),
        )
        val uncommitted = InlineDiffReviewLogic.computeUncommittedSummary(gitStatus)
        assertEquals(listOf("a/foo.ts", "b/bar.ts", "src/other.ts"), uncommitted.paths)

        val diff = """
            diff --git a/a/foo.ts b/a/foo.ts
            --- a/a/foo.ts
            +++ b/a/foo.ts
            @@ -1,2 +1,3 @@
             const x = 1;
            -const y = 2;
            +const y = 3;
            +const z = 4;
            diff --git a/b/bar.ts b/b/bar.ts
            --- a/b/bar.ts
            +++ b/b/bar.ts
            @@ -1,1 +1,2 @@
             export const ok = true;
            +export const extra = 1;
        """.trimIndent()
        val items = listOf(
            TimelineItem.Chat(id = "u1", sender = "You", body = "edit a and b"),
            TimelineItem.Tool(
                id = "t1",
                toolCallId = "ed-ab",
                title = "edit_file",
                kind = "edit",
                status = "completed",
                detail = diff,
            ),
        )
        val turn = InlineDiffReviewLogic.computeTurnEditSummary(items, "/repo", gitStatus)
        assertEquals(2, turn.fileCount)
        assertEquals(3, turn.added)
        assertEquals(1, turn.removed)
        assertEquals(listOf("a/foo.ts", "b/bar.ts"), turn.paths)

        val (reviewState, ok) = InlineDiffReviewLogic.upsertComment(
            state = InlineDiffReviewState(),
            cwd = "/repo",
            anchor = InlineDiffAnchor("a/foo.ts", InlineDiffSide.NEW, 3, codeSnippet = "const z = 4;"),
            commentText = "Keep top-level a/ path.",
            nextId = "c-a",
        )
        assertTrue(ok)
        val prompt = InlineDiffReviewLogic.formatReviewPrompt(reviewState.comments)
        assertTrue(prompt.contains("### `a/foo.ts`"))
    }

    @Test
    fun turnDiffParserHandlesInHunkPlusMinusLinesAndPlainMultiFileDiffs() {
        val inHunkItems = listOf(
            TimelineItem.Chat(id = "u1", sender = "You", body = "edit counter"),
            TimelineItem.Tool(
                id = "t1",
                toolCallId = "ed-hunk",
                title = "edit_file",
                kind = "edit",
                status = "completed",
                detail = """
                    diff --git a/src/counter.c b/src/counter.c
                    --- a/src/counter.c
                    +++ b/src/counter.c
                    @@ -1,1 +1,1 @@
                    --- note
                    +++ count;
                    @@ -10,1 +10,2 @@
                     return count;
                    +++ total;
                """.trimIndent(),
            ),
        )
        val inHunk = InlineDiffReviewLogic.computeTurnEditSummary(inHunkItems, "/repo", null)
        assertEquals(1, inHunk.fileCount)
        assertEquals(listOf("src/counter.c"), inHunk.paths)
        assertEquals(2, inHunk.added)
        assertEquals(1, inHunk.removed)

        val plainMultiItems = listOf(
            TimelineItem.Chat(id = "u1", sender = "You", body = "plain multi"),
            TimelineItem.Tool(
                id = "t1",
                toolCallId = "ed-multi",
                title = "apply_patch",
                kind = "edit",
                status = "completed",
                detail = """
                    --- a/one.rs
                    +++ b/one.rs
                    @@ -1,1 +1,1 @@
                    -old_one
                    +new_one
                    --- a/deleted.rs
                    +++ /dev/null
                    @@ -1,2 +0,0 @@
                    -gone_a
                    -gone_b
                """.trimIndent(),
            ),
        )
        val plainMulti = InlineDiffReviewLogic.computeTurnEditSummary(plainMultiItems, "/repo", null)
        assertEquals(2, plainMulti.fileCount)
        assertEquals(listOf("one.rs", "deleted.rs"), plainMulti.paths)
        assertEquals(1, plainMulti.added)
        assertEquals(3, plainMulti.removed)

        val plainRenameItems = listOf(
            TimelineItem.Chat(id = "u1", sender = "You", body = "plain rename"),
            TimelineItem.Tool(
                id = "t1",
                toolCallId = "ed-rename",
                title = "apply_patch",
                kind = "edit",
                status = "completed",
                detail = """
                    --- a/old.rs
                    +++ b/new.rs
                    @@ -1,1 +1,1 @@
                    -before
                    +after
                """.trimIndent(),
            ),
        )
        val plainRename = InlineDiffReviewLogic.computeTurnEditSummary(plainRenameItems, "/repo", null)
        assertEquals(1, plainRename.fileCount)
        assertEquals(listOf("new.rs"), plainRename.paths)
        assertEquals(1, plainRename.added)
        assertEquals(1, plainRename.removed)
    }

    @Test
    fun turnScopedMultiFileChangesPillDispatchesAndFiltersStackedDiff() {
        val singleTurn = ChangesPillSummary(ChangesPillScope.TURN, 1, 2, 0, listOf("a/foo.ts"))
        assertEquals(ChangesOpenTarget.SingleDiff("a/foo.ts"), resolveChangesOpenTarget(singleTurn))

        val multiTurn = ChangesPillSummary(ChangesPillScope.TURN, 2, 3, 1, listOf("a/foo.ts", "src/b.rs"))
        assertEquals(
            ChangesOpenTarget.AllChanges(mode = "working", filterPaths = listOf("a/foo.ts", "src/b.rs")),
            resolveChangesOpenTarget(multiTurn),
        )

        val multiUncommitted = ChangesPillSummary(
            ChangesPillScope.UNCOMMITTED,
            3,
            8,
            2,
            listOf("a/foo.ts", "src/b.rs", "src/other.rs"),
        )
        assertEquals(
            ChangesOpenTarget.AllChanges(mode = "working", filterPaths = null),
            resolveChangesOpenTarget(multiUncommitted),
        )

        val allFiles = listOf(
            CommitFileStatUi(path = "a/foo.ts", added = 2, removed = 1, binary = false, status = "M"),
            CommitFileStatUi(path = "src/b.rs", added = 1, removed = 0, binary = false, status = "M"),
            CommitFileStatUi(path = "src/other.rs", added = 5, removed = 1, binary = false, status = "M"),
        )
        val allChanges = GitAllChangesUi(
            mode = "working",
            baseRef = null,
            headRef = null,
            files = allFiles,
            filterPaths = listOf("a/foo.ts", "src/b.rs"),
        )
        val diff = """
            diff --git a/a/foo.ts b/a/foo.ts
            --- a/a/foo.ts
            +++ b/a/foo.ts
            @@ -1 +1,2 @@
            -old_a
            +new_a
            +extra_a
            diff --git a/src/b.rs b/src/b.rs
            --- a/src/b.rs
            +++ b/src/b.rs
            @@ -1 +1,2 @@
             keep_b
            +added_b
            diff --git a/src/other.rs b/src/other.rs
            --- a/src/other.rs
            +++ b/src/other.rs
            @@ -1 +1 @@
            -old_other
            +new_other
        """.trimIndent()

        var selectedMode: String? = null
        composeRule.setContent {
            StackedDiffReviewBody(
                scopeKey = "review:/repo:working::",
                files = allChanges.files,
                diffContent = diff,
                highlight = null,
                truncated = false,
                truncatedLabel = "truncated",
                emptyLabel = "Working tree clean.",
                headerContent = { viewed, total ->
                    AllChangesHeaderCard(
                        allChanges = allChanges,
                        viewedCount = viewed,
                        totalCount = total,
                        onSelectMode = { mode -> selectedMode = mode },
                    )
                },
                filterPaths = allChanges.filterPaths,
            )
        }

        composeRule.onNodeWithText("Current turn · 2 files").assertIsDisplayed()
        composeRule.onNodeWithText("+3").assertIsDisplayed()
        assertTrue(composeRule.onAllNodesWithText("other.rs", substring = true).fetchSemanticsNodes().isEmpty())
        composeRule.onNodeWithText("Working tree").performClick()
        assertEquals("working", selectedMode)
    }
}
