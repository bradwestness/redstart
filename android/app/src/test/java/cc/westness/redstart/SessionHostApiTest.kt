package cc.westness.redstart

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class SessionHostApiTest {
    @Test
    fun parsesCatalogSessionsMetaAndActiveTurns() {
        val raw = JSONObject(
            """
            {
              "agent_id": "agy",
              "sessions": [
                {
                  "session_id": "s-pin",
                  "title": "Pinned Chat",
                  "cwd": "/repo/a",
                  "updated_at": 1700000100,
                  "pinned": true,
                  "archived": false
                },
                {
                  "session_id": "s-arch",
                  "title": "Old Chat",
                  "cwd": "/repo/b",
                  "updated_at": 1700000000,
                  "pinned": false,
                  "archived": true
                }
              ],
              "active_turns": [
                {
                  "agent_id": "agy",
                  "session_id": "s-pin",
                  "label": "Running tests…",
                  "started_at": 1700000200
                }
              ]
            }
            """.trimIndent(),
        )
        val catalog = SessionHostApi.parseCatalogJson(raw)
        assertEquals("agy", catalog.agentId)
        assertEquals(2, catalog.sessions.size)
        assertEquals("s-pin", catalog.sessions[0].id)
        assertEquals("Pinned Chat", catalog.sessions[0].title)
        assertTrue("s-pin" in catalog.pinnedIds)
        assertTrue("s-arch" in catalog.archivedIds)
        assertEquals("Running tests…", catalog.activeTurns["s-pin"]?.label)
    }

    @Test
    fun parsesSessionSnapshotItemsPlanConfigAndActiveTurn() {
        val raw = JSONObject(
            """
            {
              "session_id": "s-1",
              "loaded_from_agent": true,
              "short_circuited": false,
              "replay_seq": 42,
              "items": [
                { "id": "u-1", "kind": "user", "body": "Hello" },
                { "id": "t-1", "kind": "tool", "tool_call_id": "tc1", "title": "search_web", "status": "completed", "detail": "done" },
                { "id": "a-1", "kind": "agent", "thought": "Thinking", "body": "Hi!" }
              ],
              "plan": [
                { "content": "Build", "status": "completed" },
                { "content": "Deploy", "status": "in_progress" }
              ],
              "config_options": [
                {
                  "id": "mode",
                  "name": "Mode",
                  "category": "mode",
                  "currentValue": "plan",
                  "options": [
                    { "value": "default", "name": "Default" },
                    { "value": "plan", "name": "Plan" }
                  ]
                }
              ],
              "active_turn": {
                "agent_id": "agy",
                "session_id": "s-1",
                "label": "Working…",
                "started_at": 1700000300
              }
            }
            """.trimIndent(),
        )
        val snap = SessionHostApi.parseSnapshotJson(raw, "s-1")
        assertTrue(snap.loadedFromAgent)
        assertEquals(42L, snap.replaySeq)
        assertEquals(3, snap.items.size)
        assertTrue(snap.items[1] is TimelineItem.Tool)
        assertEquals(2, snap.plan.size)
        assertEquals("completed", snap.plan[0].status)
        assertEquals(1, snap.configOptions.size)
        assertEquals("plan", snap.configOptions[0].currentValue)
        assertEquals("Working…", snap.activeTurn?.label)
    }

    @Test
    fun applySnapshotToStateIgnoresMismatchedSessionId() {
        val existingItem = TimelineItem.Chat(id = "u-1", sender = "You", body = "Session B")
        val state = RedstartUiState(sessionId = "sess-B", items = listOf(existingItem), isLoadingSession = true)
        val staleSnap = SessionSnapshotUi(
            sessionId = "sess-A",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 1L,
            items = listOf(TimelineItem.Chat(id = "u-old", sender = "You", body = "Session A")),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        val result = SessionHostApi.applySnapshotToState(state, staleSnap, emptyList(), emptyList())
        assertEquals("sess-B", result.sessionId)
        assertEquals(listOf(existingItem), result.items)
        assertTrue(result.isLoadingSession)
    }

    @Test
    fun appendLiveDeltasPreservesResolvedLabelOnPermissionAndElicitationMerge() {
        val base = listOf<TimelineItem>(
            TimelineItem.Permission("p-42", 42uL, "Approve?", emptyList(), resolvedLabel = null),
            TimelineItem.Elicitation("el-7", "7", "form", "Question", resolvedLabel = "Submitted"),
        )
        val deltas = listOf<TimelineItem>(
            TimelineItem.Permission("p-42-live", 42uL, "Approve?", emptyList(), resolvedLabel = "Approved"),
            TimelineItem.Elicitation("el-7-dup", "7", "form", "Question", resolvedLabel = null),
        )
        val merged = SessionHostApi.appendLiveDeltas(base, deltas)
        assertEquals(2, merged.size)
        val perm = merged[0] as TimelineItem.Permission
        assertEquals("p-42", perm.id)
        assertEquals("Approved", perm.resolvedLabel)
        val elicit = merged[1] as TimelineItem.Elicitation
        assertEquals("el-7", elicit.id)
        assertEquals("Submitted", elicit.resolvedLabel)
    }

    @Test
    fun jsonNullValuesNeverBecomeLiteralNullInSnapshotOrPendingElicitations() {
        val raw = JSONObject(
            """
            {
              "session_id": "s-null",
              "loaded_from_agent": true,
              "short_circuited": false,
              "replay_seq": 7,
              "items": [
                { "id": "u-1", "kind": "user", "body": null },
                { "id": "a-1", "kind": "agent", "thought": null, "body": null }
              ],
              "available_commands": [
                { "name": "review", "description": null }
              ],
              "config_options": [
                {
                  "id": "mode",
                  "name": "Mode",
                  "category": null,
                  "currentValue": null,
                  "options": [
                    { "value": "default", "name": "Default", "description": null }
                  ]
                }
              ],
              "pending_elicitations": [
                {
                  "id": 99,
                  "params": {
                    "mode": null,
                    "url": null,
                    "message": "Choose target",
                    "elicitationId": null,
                    "requestedSchema": {
                      "type": "object",
                      "properties": {
                        "env": {
                          "type": "string",
                          "title": null,
                          "description": null,
                          "enum": ["staging", "prod"],
                          "enumNames": [null, "Production"]
                        }
                      },
                      "required": ["env", null]
                    }
                  }
                }
              ],
              "pending_permissions": [
                {
                  "id": 100,
                  "params": {
                    "toolCall": {
                      "title": null,
                      "rawInput": {
                        "questions": [
                          {
                            "question": "Pick one",
                            "header": null,
                            "options": [
                              { "label": "Alpha", "description": null }
                            ]
                          }
                        ]
                      }
                    },
                    "options": [
                      { "optionId": "allow_once", "name": null, "kind": null }
                    ]
                  }
                }
              ]
            }
            """.trimIndent(),
        )
        val snap = SessionHostApi.parseSnapshotJson(raw, "s-null")
        val userChat = snap.items[0] as TimelineItem.Chat
        val agentChat = snap.items[1] as TimelineItem.Chat
        assertEquals("", userChat.body)
        assertEquals("", agentChat.body)
        assertEquals("", agentChat.thought)
        assertEquals("", snap.availableCommands[0].description)
        assertEquals("", snap.configOptions[0].currentValue)

        val perm = snap.items.filterIsInstance<TimelineItem.Permission>().single()
        assertEquals("Permission requested", perm.title)
        assertEquals("allow_once", perm.options[0].name)
        assertEquals(null, perm.options[0].kind)
        assertEquals(null, perm.questions[0].header)
        assertEquals(null, perm.questions[0].options[0].description)

        val elicit = snap.items.filterIsInstance<TimelineItem.Elicitation>().single()
        assertEquals("form", elicit.mode)
        assertEquals(null, elicit.url)
        assertEquals(null, elicit.elicitationId)
        assertEquals(1, elicit.fields.size)
        assertEquals("env", elicit.fields[0].title)
        assertEquals(null, elicit.fields[0].description)
        assertEquals("staging", elicit.fields[0].options[0].label)
        assertEquals("Production", elicit.fields[0].options[1].label)
    }

    @Test
    fun parseSnapshotAndApplyStateAdoptsAuthoritativeCwd() {
        val raw = JSONObject(
            """
            {
              "session_id": "s-omp-cwd",
              "cwd": "/Users/dev/work-repo",
              "loaded_from_agent": true,
              "short_circuited": false,
              "replay_seq": 7,
              "items": [],
              "plan": [],
              "config_options": [],
              "available_commands": []
            }
            """.trimIndent(),
        )
        val snap = SessionHostApi.parseSnapshotJson(raw, "s-omp-cwd")
        assertEquals("/Users/dev/work-repo", snap.cwd)

        val current = RedstartUiState(
            sessionId = "s-omp-cwd",
            cwd = "/private/tmp/stale-dir",
            isLoadingSession = true,
        )
        val updated = SessionHostApi.applySnapshotToState(current, snap, emptyList(), emptyList())
        assertEquals("/Users/dev/work-repo", updated.cwd)
        assertEquals(false, updated.isLoadingSession)
    }

    @Test
    fun sanitizeSessionTitleStripsLeadingPrivateUseGlyphsAndPreservesEmoji() {
        assertEquals(
            "DALLIN: Summarize stories",
            SessionHostApi.sanitizeSessionTitle("\uE702 DALLIN: Summarize stories"),
        )
        assertEquals(
            "SKILL: Work backlog",
            SessionHostApi.sanitizeSessionTitle("\uDB80\uDE4B SKILL: Work backlog"),
        )
        assertEquals("🚀 Deploy v0.2.0", SessionHostApi.sanitizeSessionTitle("🚀 Deploy v0.2.0"))
        assertEquals(null, SessionHostApi.sanitizeSessionTitle("   "))

        val catalog = SessionHostApi.parseCatalogJson(
            JSONObject(
                """
                {
                  "agent_id": "omp",
                  "sessions": [
                    { "session_id": "s-1", "title": "\uE702 GANTT: Plan inputs", "cwd": "/tmp" }
                  ],
                  "active_turns": []
                }
                """.trimIndent(),
            ),
        )
        assertEquals("GANTT: Plan inputs", catalog.sessions.single().title)
    }
}
