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
}
