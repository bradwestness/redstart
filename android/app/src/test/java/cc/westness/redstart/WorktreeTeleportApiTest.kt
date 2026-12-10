package cc.westness.redstart

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WorktreeTeleportApiTest {
    @Test
    fun parsesMatrixTargetsTeleportResultAndMatrixRun() {
        val targets = WorktreeTeleportLogic.parseMatrixTargets(
            JSONObject(
                """
                {
                  "self_host_id": "h-linux",
                  "repo_name": "redstart",
                  "branch": "feat/demo",
                  "is_dirty": true,
                  "hosts": [
                    {
                      "host_id": "h-linux",
                      "host_name": "bazzite",
                      "host_web_url": "https://bazzite.tail.ts.net",
                      "is_self": true,
                      "online": true,
                      "os": "linux",
                      "arch": "x86_64",
                      "has_repo": true,
                      "agents": ["omp", "claude"]
                    },
                    {
                      "host_id": "h-mac",
                      "host_name": "macbook",
                      "host_web_url": "https://macbook.tail.ts.net",
                      "is_self": false,
                      "online": true,
                      "os": "macos",
                      "arch": "aarch64",
                      "has_repo": false,
                      "agents": ["omp"]
                    }
                  ],
                  "presets": [
                    { "label": "cargo test", "command": "cargo test" }
                  ]
                }
                """.trimIndent(),
            ),
        )
        assertEquals("redstart", targets.repoName)
        assertTrue(targets.isDirty)
        assertEquals(2, targets.hosts.size)
        assertEquals("macOS · arm64", WorktreeTeleportLogic.formatOsArch(targets.hosts[1].os, targets.hosts[1].arch))
        assertEquals("Linux · x86_64", WorktreeTeleportLogic.formatOsArch(targets.hosts[0].os, targets.hosts[0].arch))
        assertEquals(listOf("a/b", "c/d"), WorktreeTeleportLogic.parseArtifactPaths("a/b, c/d\n "))

        val tp = WorktreeTeleportLogic.parseTeleportResult(
            JSONObject(
                """
                {
                  "host_id": "h-mac",
                  "host_name": "macbook",
                  "host_web_url": "https://macbook.tail.ts.net",
                  "is_self": false,
                  "agent_id": "omp",
                  "session_id": "s-99",
                  "draft_id": "draft-1",
                  "handoff_prompt": "Continuing work teleported from bazzite.",
                  "worktree_path": "/Users/brad/redstart/.redstart-worktrees/teleport-demo-1",
                  "branch": "teleport/demo-1",
                  "head_sha": "abcdef0123456789",
                  "wip_applied": true,
                  "imported_checkpoints": 2,
                  "bundle_bytes": 4096
                }
                """.trimIndent(),
            ),
        )
        assertEquals("s-99", tp.sessionId)
        assertEquals("Continuing work teleported from bazzite.", tp.handoffPrompt)
        assertTrue(tp.wipApplied)
        assertEquals(2, tp.importedCheckpoints)

        val run = WorktreeTeleportLogic.parseMatrixRun(
            JSONObject(
                """
                {
                  "matrix_id": "mtx-1",
                  "repo_name": "redstart",
                  "branch": "main",
                  "head_sha": "12345678",
                  "cwd": "/repo",
                  "status": "passed",
                  "created_at": 1700000000,
                  "legs": [
                    {
                      "leg_id": "leg-1",
                      "label": "macbook (macos/aarch64)",
                      "host_id": "h-mac",
                      "host_name": "macbook",
                      "host_web_url": "https://macbook.tail.ts.net",
                      "is_self": false,
                      "os": "macos",
                      "arch": "aarch64",
                      "mode": "command",
                      "command": "cargo test",
                      "status": "passed",
                      "exit_code": 0,
                      "timed_out": false,
                      "duration_ms": 2300,
                      "stdout_tail": "ok",
                      "stderr_tail": "",
                      "worktree_cleaned": true,
                      "bundle_bytes": 2048,
                      "artifacts": [
                        { "rel_path": "dist/bin", "local_path": "/repo/.redstart-artifacts/mtx-1/macbook/dist/bin", "bytes": 512, "sha256": "deadbeef", "verified": true }
                      ]
                    }
                  ]
                }
                """.trimIndent(),
            ),
        )
        assertEquals("passed", run.status)
        assertEquals(1, run.legs.size)
        assertTrue(run.legs[0].artifacts[0].verified)
        assertEquals("2.3s", WorktreeTeleportLogic.formatDuration(run.legs[0].durationMs))
    }

    @Test
    fun filtersAlreadySavedHostsFromNearbyOnLan() {
        val saved = listOf(
            SavedHostProfile(id = "1", name = "bazzite", baseUrl = "wss://bazzite.tailc8ba29.ts.net"),
            SavedHostProfile(id = "2", name = "ML-J1QVPM2FW9", baseUrl = "wss://ml-j1qvpm2fw9.tailc8ba29.ts.net:8444"),
        )
        val lan = listOf(
            DiscoveredLanHost(name = "bazzite", url = "wss://bazzite.tailc8ba29.ts.net", cwd = null),
            DiscoveredLanHost(name = "ML-J1QVPM2FW9", url = "ws://192.168.1.50:8444", cwd = null),
            DiscoveredLanHost(name = "pi-lab", url = "ws://192.168.1.99:8444", cwd = null),
        )
        val filtered = WorktreeTeleportLogic.filterUnsavedLanHosts(lan, saved)
        assertEquals(1, filtered.size)
        assertEquals("pi-lab", filtered[0].name)
        assertFalse(filtered.any { it.name == "bazzite" })
    }
}
