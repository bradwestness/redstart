package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class GoldenContractsTest {
    private fun loadFixture(name: String): JSONObject {
        val candidates = listOf(
            File("../../crates/redstart-protocol/tests/fixtures/$name"),
            File("../crates/redstart-protocol/tests/fixtures/$name"),
            File("crates/redstart-protocol/tests/fixtures/$name"),
        )
        val file = candidates.firstOrNull { it.isFile }
            ?: error("Could not locate fixture $name from ${File(".").absolutePath}")
        return JSONObject(file.readText())
    }

    private fun optNullableString(obj: JSONObject, key: String): String? =
        if (obj.isNull(key) || !obj.has(key)) null else obj.getString(key)

    private fun optNullableInt(obj: JSONObject, key: String): Int? =
        if (obj.isNull(key) || !obj.has(key)) null else obj.getInt(key)

    private fun toIntTripleList(arr: JSONArray): List<List<Int>> =
        (0 until arr.length()).map { i ->
            val t = arr.getJSONArray(i)
            listOf(t.getInt(0), t.getInt(1), t.getInt(2))
        }

    private fun toStringList(arr: JSONArray): List<String> =
        (0 until arr.length()).map { arr.getString(it) }

    @Test
    fun unifiedMenuGoldenContractMatchesAndroid() {
        val fixture = loadFixture("unified_menu_golden.json")
        verifyLiveRankAndFormatting(fixture)
        verifyRecommendedHosts(fixture)
        verifyFilterSortAndPartition(fixture)
    }

    private fun verifyLiveRankAndFormatting(fixture: JSONObject) {
        val liveCases = fixture.getJSONArray("live_rank_cases")
        for (i in 0 until liveCases.length()) {
            val c = liveCases.getJSONObject(i)
            val ui = UnifiedSessionUi(
                hostId = "h",
                hostName = "h",
                hostWebUrl = "",
                hostWsUrl = "",
                isSelf = true,
                agentId = "agy",
                agentLabel = "Agy",
                sessionId = "s",
                title = null,
                cwd = null,
                updatedAt = 1L,
                pinned = false,
                archived = false,
                activeTurnLabel = if (c.getBoolean("has_active_turn")) "Running" else null,
                liveState = optNullableString(c, "live_state"),
            )
            assertEquals(c.getInt("expected_rank"), ui.liveRank)
            assertEquals(c.getBoolean("expected_live"), ui.isLive)
        }

        val folderCases = fixture.getJSONArray("folder_name_cases")
        for (i in 0 until folderCases.length()) {
            val c = folderCases.getJSONObject(i)
            assertEquals(c.getString("expected"), UnifiedMenuLogic.folderName(optNullableString(c, "cwd")))
        }

        val titleCases = fixture.getJSONArray("title_cases")
        for (i in 0 until titleCases.length()) {
            val c = titleCases.getJSONObject(i)
            assertEquals(
                c.getString("expected"),
                UnifiedMenuLogic.formatDisplayTitle(
                    optNullableString(c, "title"),
                    optNullableString(c, "cwd"),
                    c.getString("session_id"),
                ),
            )
        }

        val ageCases = fixture.getJSONArray("short_age_cases")
        for (i in 0 until ageCases.length()) {
            val c = ageCases.getJSONObject(i)
            assertEquals(
                c.getString("expected"),
                UnifiedMenuLogic.formatShortAge(c.getLong("epoch_secs"), c.getLong("now_ms")),
            )
        }
    }

    private fun verifyRecommendedHosts(fixture: JSONObject) {
        val recCases = fixture.getJSONArray("recommended_host_cases")
        for (i in 0 until recCases.length()) {
            val c = recCases.getJSONObject(i)
            val locsJson = c.getJSONArray("locations")
            val locs = (0 until locsJson.length()).map { j ->
                val l = locsJson.getJSONObject(j)
                RepoHostLocationUi(
                    hostId = l.getString("host_id"),
                    hostName = l.getString("host_id"),
                    isSelf = false,
                    path = "/repo",
                    branch = null,
                    online = true,
                    canWake = false,
                    score = l.getInt("score"),
                    agents = toStringList(l.getJSONArray("agents")),
                )
            }
            val repo = UnifiedLaunchRepoUi(
                key = "git:example/repo",
                name = "repo",
                gitRemoteUrl = null,
                recommendedHostId = "",
                locations = locs,
            )
            val picked = UnifiedMenuLogic.pickRecommendedHost(repo, optNullableString(c, "preferred_agent_id"))
            assertEquals(optNullableString(c, "expected_host_id"), picked?.hostId)
        }
    }

    private fun verifyFilterSortAndPartition(fixture: JSONObject) {
        val sessionsJson = fixture.getJSONArray("sessions")
        val sessions = (0 until sessionsJson.length()).map { i ->
            val s = sessionsJson.getJSONObject(i)
            UnifiedSessionUi(
                hostId = s.getString("host_id"),
                hostName = s.getString("host_name"),
                hostWebUrl = "",
                hostWsUrl = "",
                isSelf = s.getBoolean("is_self"),
                agentId = s.getString("agent_id"),
                agentLabel = s.getString("agent_label"),
                sessionId = s.getString("session_id"),
                title = optNullableString(s, "title"),
                cwd = optNullableString(s, "cwd"),
                updatedAt = s.getLong("updated_at"),
                pinned = s.getBoolean("pinned"),
                archived = s.getBoolean("archived"),
                activeTurnLabel = if (s.getBoolean("has_active_turn")) "Running" else null,
                liveState = optNullableString(s, "live_state"),
            )
        }
        val cases = fixture.getJSONArray("filter_sort_cases")
        for (i in 0 until cases.length()) {
            val c = cases.getJSONObject(i)
            val name = c.getString("name")
            val f = c.getJSONObject("filters")
            val tab = UnifiedFilterTab.fromStored(f.getString("tab"))
            val filters = UnifiedFilterState(
                tab = tab,
                hostId = optNullableString(f, "host_id"),
                agentId = optNullableString(f, "agent_id"),
                includeArchived = f.getBoolean("include_archived"),
            )
            val snippetsJson = c.getJSONObject("snippets")
            val snippets = buildMap<String, String> {
                val keys = snippetsJson.keys()
                while (keys.hasNext()) {
                    val k = keys.next()
                    put(k, snippetsJson.getString(k))
                }
            }
            val recentLimit = if (c.has("recent_limit") && !c.isNull("recent_limit")) c.getInt("recent_limit") else null
            val activeSessionId = optNullableString(c, "active_session_id")
            val activeAgentId = optNullableString(c, "active_agent_id")
            val filtered = UnifiedMenuLogic.filterSessions(
                sessions = sessions,
                filters = filters,
                query = c.getString("query"),
                searchSnippets = snippets,
                activeSessionId = activeSessionId,
                activeAgentId = activeAgentId,
                recentLimit = recentLimit,
            )
            assertEquals(name, toStringList(c.getJSONArray("expected_ids")), filtered.map { it.sessionId })

            val part = UnifiedMenuLogic.partitionLiveAndRecent(filtered, tab)
            assertEquals("$name dividers", c.getBoolean("expected_show_dividers"), part.showDividers)
            assertEquals("$name live", toStringList(c.getJSONArray("expected_live_ids")), part.live.map { it.sessionId })
            assertEquals("$name recent", toStringList(c.getJSONArray("expected_recent_ids")), part.recent.map { it.sessionId })
        }
    }

    @Test
    fun diffAndFoldGoldenContractMatchesAndroid() {
        val fixture = loadFixture("diff_and_fold_golden.json")
        verifyStructuredDiffRows(fixture)
        verifyCodeFolds(fixture)
    }

    private fun verifyStructuredDiffRows(fixture: JSONObject) {
        val cases = fixture.getJSONArray("structured_rows_cases")
        for (i in 0 until cases.length()) {
            val c = cases.getJSONObject(i)
            val name = c.getString("name")
            val patch = toStringList(c.getJSONArray("lines")).joinToString("\n")
            val rows = parseStructuredDiffRows(patch)
            val expectedRows = c.getJSONArray("expected_rows")
            assertEquals(name, expectedRows.length(), rows.size)
            for (j in 0 until expectedRows.length()) {
                val e = expectedRows.getJSONObject(j)
                val a = rows[j]
                assertEquals("$name[$j].kind", e.getString("kind"), a.kind.name.lowercase())
                assertEquals("$name[$j].oldLine", optNullableInt(e, "old_line"), a.oldLine)
                assertEquals("$name[$j].newLine", optNullableInt(e, "new_line"), a.newLine)
                assertEquals("$name[$j].sign", e.getString("sign"), a.sign)
                assertEquals("$name[$j].code", e.getString("code"), a.code)
                assertEquals("$name[$j].shift", e.getInt("shift_utf16"), a.spanShift)
                assertEquals("$name[$j].hunkOldStart", optNullableInt(e, "hunk_old_start"), a.hunkOldStart)
                assertEquals("$name[$j].hunkOldCount", optNullableInt(e, "hunk_old_count"), a.hunkOldCount)
                assertEquals("$name[$j].hunkNewStart", optNullableInt(e, "hunk_new_start"), a.hunkNewStart)
                assertEquals("$name[$j].hunkNewCount", optNullableInt(e, "hunk_new_count"), a.hunkNewCount)
            }
        }
    }

    private fun verifyCodeFolds(fixture: JSONObject) {
        val normCases = fixture.getJSONArray("fold_normalize_cases")
        for (i in 0 until normCases.length()) {
            val c = normCases.getJSONObject(i)
            val raw = toIntTripleList(c.getJSONArray("raw_folds")).map { FoldRangeUi(it[0], it[1], it[2]) }
            val actual = normalizeFoldRanges(raw, c.getInt("row_count")).map { listOf(it.start, it.end, it.kind) }
            assertEquals(c.getString("name"), toIntTripleList(c.getJSONArray("expected")), actual)
        }

        val rebaseCases = fixture.getJSONArray("fold_rebase_cases")
        for (i in 0 until rebaseCases.length()) {
            val c = rebaseCases.getJSONObject(i)
            val raw = toIntTripleList(c.getJSONArray("raw_folds")).map { FoldRangeUi(it[0], it[1], it[2]) }
            val origJson = c.getJSONArray("orig_indices")
            val orig = (0 until origJson.length()).map { idx ->
                if (origJson.isNull(idx)) -1 else origJson.getInt(idx)
            }
            val actual = sliceAndRebaseFolds(raw, orig).map { listOf(it.start, it.end, it.kind) }
            assertEquals(c.getString("name"), toIntTripleList(c.getJSONArray("expected")), actual)
        }

        val visCases = fixture.getJSONArray("fold_visibility_cases")
        for (i in 0 until visCases.length()) {
            val c = visCases.getJSONObject(i)
            val folds = toIntTripleList(c.getJSONArray("folds")).map { FoldRangeUi(it[0], it[1], it[2]) }
            val foldByStart = folds.associateBy { it.start }
            val collapsedJson = c.getJSONArray("collapsed_starts")
            val collapsed = (0 until collapsedJson.length()).map { collapsedJson.getInt(it) }.toSet()
            val rowCount = c.getInt("row_count")
            val visible = computeVisibleFoldIndices(rowCount, foldByStart, collapsed).toSet()
            val hidden = (0 until rowCount).map { it !in visible }
            val expHiddenJson = c.getJSONArray("expected_hidden")
            val expHidden = (0 until expHiddenJson.length()).map { expHiddenJson.getBoolean(it) }
            assertEquals(c.getString("name"), expHidden, hidden)

            val expTopJson = c.getJSONArray("expected_top_level_starts")
            val expTop = (0 until expTopJson.length()).map { expTopJson.getInt(it) }
            assertEquals(expTop, foldTopLevelStarts(folds).toList())

            val expCommJson = c.getJSONArray("expected_comment_and_import_starts")
            val expComm = (0 until expCommJson.length()).map { expCommJson.getInt(it) }
            assertEquals(expComm, foldCommentAndImportStarts(folds).toList())
        }

        val labelCases = fixture.getJSONArray("fold_label_cases")
        for (i in 0 until labelCases.length()) {
            val c = labelCases.getJSONObject(i)
            assertEquals(c.getString("expected"), foldSummaryLabel(c.getInt("hidden_count"), c.getInt("kind")))
        }
    }

    @Test
    fun streamingTextGoldenContractMatchesAndroid() {
        val fixture = loadFixture("streaming_text_golden.json")

        val healCases = fixture.getJSONArray("heal_cases")
        for (i in 0 until healCases.length()) {
            val c = healCases.getJSONObject(i)
            val input = c.getString("input")
            assertEquals("heal($input)", c.getString("expected"), healStreamingMarkdown(input))
        }

        val prefixCases = fixture.getJSONArray("frozen_prefix_cases")
        for (i in 0 until prefixCases.length()) {
            val c = prefixCases.getJSONObject(i)
            val split = splitFrozenMarkdownPrefix(c.getString("input"))
            assertEquals(c.getString("expected_prefix"), split.prefix)
            assertEquals(c.getString("expected_tail"), split.tail)
        }

        val structuredCases = fixture.getJSONArray("frozen_structured_cases")
        for (i in 0 until structuredCases.length()) {
            val c = structuredCases.getJSONObject(i)
            val split = splitFrozenStructuredPrefix(c.getString("input"))
            assertEquals(c.getString("expected_prefix"), split.prefix)
            assertEquals(c.getString("expected_tail"), split.tail)
        }

        val scrollCases = fixture.getJSONArray("smooth_scroll_cases")
        for (i in 0 until scrollCases.length()) {
            val c = scrollCases.getJSONObject(i)
            val actual = computeSmoothScrollStepPx(
                c.getDouble("remaining_px").toFloat(),
                c.getDouble("dt_secs"),
            )
            assertEquals(c.getDouble("expected_step"), actual.toDouble(), 1e-3)
        }

        val advanceCases = fixture.getJSONArray("advance_reveal_cases")
        for (i in 0 until advanceCases.length()) {
            val c = advanceCases.getJSONObject(i)
            val actual = advanceStreamingLength(
                c.getInt("displayed"),
                c.getString("target"),
                c.getDouble("dt_secs"),
            )
            assertEquals(c.getInt("expected"), actual)
        }
    }
}
