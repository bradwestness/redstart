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
class UnifiedMenuApiTest {
    @Test
    fun parsesAndFiltersUnifiedSessionsAcrossHostsAndAgents() {
        val json = JSONObject(
            """
            {
              "self_host_id": "h-self",
              "self_host_name": "macbook",
              "has_multiple_hosts": true,
              "hosts": [
                {"host_id": "h-self", "host_name": "macbook", "is_self": true, "reachable": true},
                {"host_id": "h-gpu", "host_name": "gpu-box", "is_self": false, "reachable": true}
              ],
              "agents": [
                {"id": "omp", "label": "omp"},
                {"id": "claude", "label": "Claude"}
              ],
              "sessions": [
                {
                  "host_id": "h-self",
                  "host_name": "macbook",
                  "host_web_url": "https://macbook.ts.net",
                  "host_ws_url": "wss://macbook.ts.net/ws",
                  "is_self": true,
                  "agent_id": "omp",
                  "agent_label": "omp",
                  "session_id": "s-live",
                  "title": "Primary menu",
                  "cwd": "/Users/brad/redstart",
                  "updated_at": 1700000000,
                  "pinned": false,
                  "archived": false,
                  "active_turn": {"label": "Working…"}
                },
                {
                  "host_id": "h-gpu",
                  "host_name": "gpu-box",
                  "host_web_url": "https://gpu-box.ts.net",
                  "host_ws_url": "wss://gpu-box.ts.net/ws",
                  "is_self": false,
                  "agent_id": "claude",
                  "agent_label": "Claude",
                  "session_id": "s-pin",
                  "title": "Train run",
                  "cwd": "/home/brad/ml",
                  "updated_at": 1699999000,
                  "pinned": true,
                  "archived": false
                },
                {
                  "host_id": "h-self",
                  "host_name": "macbook",
                  "is_self": true,
                  "agent_id": "omp",
                  "agent_label": "omp",
                  "session_id": "s-arch",
                  "title": "Archived",
                  "updated_at": 1699000000,
                  "pinned": false,
                  "archived": true
                }
              ],
              "errors": [
                {"host_id": "h-offline", "host_name": "mac-mini", "error": "peer returned HTTP 401 Unauthorized"}
              ]
            }
            """.trimIndent(),
        )
        val snap = UnifiedMenuApi.parseFleetSessionsSnapshot(json)
        assertTrue(snap.hasMultipleHosts)
        assertEquals(2, snap.hosts.size)
        assertEquals(3, snap.sessions.size)
        assertEquals(1, snap.errors.size)
        assertEquals("mac-mini", snap.errors[0].hostName)
        assertEquals("peer returned HTTP 401 Unauthorized", snap.errors[0].error)

        val defaultVisible = UnifiedMenuLogic.filterSessions(snap.sessions, UnifiedFilterState(), "")
        assertEquals(listOf("s-live", "s-pin"), defaultVisible.map { it.sessionId })

        val allVisible = UnifiedMenuLogic.filterSessions(
            snap.sessions,
            UnifiedFilterState(tab = UnifiedFilterTab.ALL),
            "",
        )
        assertEquals(listOf("s-live", "s-pin"), allVisible.map { it.sessionId })

        val recentVisible = UnifiedMenuLogic.filterSessions(
            snap.sessions,
            UnifiedFilterState(tab = UnifiedFilterTab.RECENT),
            "",
        )
        assertEquals(listOf("s-live", "s-pin"), recentVisible.map { it.sessionId })

        val pinnedOnly = UnifiedMenuLogic.filterSessions(
            snap.sessions,
            UnifiedFilterState(tab = UnifiedFilterTab.PINNED),
            "",
        )
        assertEquals(listOf("s-pin"), pinnedOnly.map { it.sessionId })

        val byHost = UnifiedMenuLogic.filterSessions(
            snap.sessions,
            UnifiedFilterState(tab = UnifiedFilterTab.ALL, hostId = "h-gpu"),
            "",
        )
        assertEquals(listOf("s-pin"), byHost.map { it.sessionId })

        val withArchived = UnifiedMenuLogic.filterSessions(
            snap.sessions,
            UnifiedFilterState(tab = UnifiedFilterTab.ALL, includeArchived = true),
            "",
        )
        assertEquals(3, withArchived.size)
        assertEquals(2, UnifiedFilterState(hostId = "h-gpu", includeArchived = true).advancedCount)
        assertEquals("redstart", UnifiedMenuLogic.folderName("/Users/brad/redstart/"))
        assertEquals("2m", UnifiedMenuLogic.formatShortAge(1_700_000_000L, 1_700_000_120_000L))
    }

    @Test
    fun parsesLaunchTargetsAndRecommendsHostMatchingPreferredAgent() {
        val json = JSONObject(
            """
            {
              "self_host_id": "macbook",
              "self_host_name": "macbook",
              "has_multiple_hosts": true,
              "hosts": [
                {"host_id": "macbook", "host_name": "macbook", "is_self": true, "online": true, "agents": [{"id": "omp", "name": "omp", "is_default": true}]},
                {"host_id": "gpu-box", "host_name": "gpu-box", "is_self": false, "online": true, "can_wake": true, "agents": [{"id": "claude", "name": "Claude", "is_default": true}]}
              ],
              "repos": [
                {
                  "key": "git:github.com/brad/redstart",
                  "name": "redstart",
                  "recommended_host_id": "macbook",
                  "locations": [
                    {"host_id": "macbook", "host_name": "macbook", "is_self": true, "path": "/Users/brad/redstart", "online": true, "score": 155, "agents": ["omp"]},
                    {"host_id": "gpu-box", "host_name": "gpu-box", "is_self": false, "path": "/home/brad/redstart", "online": true, "can_wake": true, "score": 150, "agents": ["claude"]}
                  ]
                }
              ]
            }
            """.trimIndent(),
        )
        val targets = UnifiedMenuApi.parseLaunchTargetsSnapshot(json)
        assertTrue(targets.hasMultipleHosts)
        assertEquals("macbook", UnifiedMenuLogic.pickRecommendedHost(targets.repos.first(), "omp")?.hostId)
        assertEquals("gpu-box", UnifiedMenuLogic.pickRecommendedHost(targets.repos.first(), "claude")?.hostId)

        val launched = UnifiedMenuApi.parseFleetLaunchResult(
            JSONObject("""{"is_self":false,"host_id":"gpu-box","host_name":"gpu-box","host_web_url":"https://gpu-box.ts.net","host_ws_url":"wss://gpu-box.ts.net/ws","agent_id":"claude","session_id":"s-42","cwd":"/home/brad/redstart","waking":false}"""),
        )
        assertFalse(launched.isSelf)
        assertEquals("s-42", launched.sessionId)
        assertEquals("claude", launched.agentId)
    }

    @Test
    fun parsesRemoteHostDirectoryListingAndResolvesHostSwitchPaths() {
        val dirJson = JSONObject(
            """
            {
              "current_dir": "/Users/brad/code",
              "parent_dir": "/Users/brad",
              "filter": "red",
              "exists": false,
              "entries": [
                {"name": "redstart", "path": "/Users/brad/code/redstart", "is_git_repo": true},
                {"name": "notes", "path": "/Users/brad/code/notes", "is_git_repo": false},
                {"name": "", "path": "/ignored"}
              ]
            }
            """.trimIndent(),
        )
        val listing = UnifiedMenuApi.parseDirectoryListJson(dirJson)
        assertEquals("/Users/brad/code", listing.currentDir)
        assertEquals("/Users/brad", listing.parentDir)
        assertEquals("red", listing.filter)
        assertFalse(listing.exists)
        assertEquals(2, listing.entries.size)
        assertTrue(listing.entries[0].isGitRepo)
        assertEquals("/Users/brad/code/redstart", listing.entries[0].path)

        val selfHost = LaunchHostUi(
            hostId = "linux-box",
            hostName = "linux-box",
            isSelf = true,
            role = "host",
            online = true,
            canWake = false,
            webUrl = "https://linux.ts.net",
            wsUrl = "wss://linux.ts.net/ws",
            defaultCwd = "/var/home/brad",
            agents = emptyList(),
        )
        val remoteNoDefault = LaunchHostUi(
            hostId = "mac-studio",
            hostName = "mac-studio",
            isSelf = false,
            role = "host",
            online = true,
            canWake = false,
            webUrl = "https://mac.ts.net",
            wsUrl = "wss://mac.ts.net/ws",
            defaultCwd = null,
            agents = emptyList(),
        )
        val targets = LaunchTargetsSnapshotUi(
            selfHostId = "linux-box",
            selfHostName = "linux-box",
            hasMultipleHosts = true,
            hosts = listOf(selfHost, remoteNoDefault),
            repos = listOf(
                UnifiedLaunchRepoUi(
                    key = "git:redstart",
                    name = "redstart",
                    gitRemoteUrl = null,
                    recommendedHostId = "linux-box",
                    locations = listOf(
                        RepoHostLocationUi("linux-box", "linux-box", true, "/var/home/brad/redstart", null, true, false, 150, emptyList()),
                        RepoHostLocationUi("mac-studio", "mac-studio", false, "/Users/brad/code/redstart", null, true, false, 140, emptyList()),
                    ),
                ),
            ),
        )
        assertEquals(
            "",
            resolveHostOverrideSelection(remoteNoDefault, targets, null, "/var/home/brad/local"),
        )
        assertEquals(
            "/Users/brad/code/redstart",
            resolveHostOverrideSelection(remoteNoDefault, targets, "git:redstart", "/var/home/brad/local"),
        )
        assertEquals(
            "/var/home/brad/local",
            resolveHostOverrideSelection(selfHost, targets, null, "/var/home/brad/local"),
        )
        assertEquals(
            listOf("/Users/brad/code/redstart"),
            collectRecentDirectoriesForHost(false, remoteNoDefault, targets, listOf("/var/home/brad/local")),
        )
        assertEquals(
            listOf("/var/home/brad/local"),
            collectRecentDirectoriesForHost(true, selfHost, targets, listOf("/var/home/brad/local")),
        )
    }

    @Test
    fun formatDisplayTitleReplacesRawUuidsWithReadableFallbacks() {
        assertEquals(
            "Fix rate limiter",
            UnifiedMenuLogic.formatDisplayTitle(
                "Fix rate limiter",
                "/home/alex/beacon-api",
                "2ffd2edc-75c7-4912-939b-091dae0657da",
            ),
        )
        assertEquals(
            "beacon-api",
            UnifiedMenuLogic.formatDisplayTitle(
                "2ffd2edc-75c7-4912-939b-091dae0657da",
                "/home/alex/beacon-api",
                "2ffd2edc-75c7-4912-939b-091dae0657da",
            ),
        )
        assertEquals(
            "Untitled session",
            UnifiedMenuLogic.formatDisplayTitle(
                null,
                "",
                "31d141da-1569-4242-942a-e769336e86fb",
            ),
        )
    }

    @Test
    fun liveFirstSortingIncludesLiveExternalPartitionsDividersAndParsesStickyPrefs() {
        fun mk(
            id: String,
            updatedAt: Long,
            pinned: Boolean = false,
            liveState: String? = null,
            activeTurn: String? = null,
        ) = UnifiedSessionUi(
            hostId = "h1",
            hostName = "mac",
            hostWebUrl = "https://mac.ts.net",
            hostWsUrl = "wss://mac.ts.net/acp",
            isSelf = false,
            agentId = "omp",
            agentLabel = "Oh My Pi",
            sessionId = id,
            title = id,
            cwd = "/repo",
            updatedAt = updatedAt,
            pinned = pinned,
            archived = false,
            activeTurnLabel = activeTurn,
            liveState = liveState,
        )

        val idleNewer = mk("idle-new", updatedAt = 5000)
        val pinnedIdle = mk("pinned-idle", updatedAt = 1000, pinned = true).copy(isSelf = true)
        val liveExternal = mk("live-ext", updatedAt = 2000, liveState = "live_external")
        val liveLocal = mk("live-loc", updatedAt = 3000, liveState = "live_local")
        val activeTurn = mk("active", updatedAt = 500, activeTurn = "Running")

        assertTrue(liveExternal.isLive)
        assertEquals(1, liveExternal.liveRank)
        assertEquals(2, activeTurn.liveRank)

        val sorted = UnifiedMenuLogic.filterSessions(
            listOf(idleNewer, pinnedIdle, liveExternal, liveLocal, activeTurn),
            UnifiedFilterState(tab = UnifiedFilterTab.ALL),
            "",
        )
        assertEquals(
            listOf("active", "live-loc", "live-ext", "pinned-idle", "idle-new"),
            sorted.map { it.sessionId },
        )

        val recentCapped = UnifiedMenuLogic.filterSessions(
            sorted,
            UnifiedFilterState(tab = UnifiedFilterTab.RECENT),
            "",
            activeSessionId = "pinned-idle",
            recentLimit = 1,
        )
        assertEquals(
            listOf("active", "live-loc", "live-ext", "idle-new", "pinned-idle"),
            recentCapped.map { it.sessionId },
        )

        val recentWithoutActive = UnifiedMenuLogic.filterSessions(
            sorted,
            UnifiedFilterState(tab = UnifiedFilterTab.RECENT),
            "",
            recentLimit = 1,
        )
        assertEquals(
            listOf("active", "live-loc", "live-ext", "idle-new"),
            recentWithoutActive.map { it.sessionId },
        )

        val recentSearchAll = UnifiedMenuLogic.filterSessions(
            sorted,
            UnifiedFilterState(tab = UnifiedFilterTab.RECENT),
            "pinned-idle",
            recentLimit = 1,
        )
        assertEquals(listOf("pinned-idle"), recentSearchAll.map { it.sessionId })

        val partAll = UnifiedMenuLogic.partitionLiveAndRecent(sorted, UnifiedFilterTab.ALL)
        assertTrue(partAll.showDividers)
        assertEquals(3, partAll.live.size)
        assertEquals(2, partAll.recent.size)

        val partRecent = UnifiedMenuLogic.partitionLiveAndRecent(recentWithoutActive, UnifiedFilterTab.RECENT)
        assertTrue(partRecent.showDividers)
        assertEquals(3, partRecent.live.size)
        assertEquals(1, partRecent.recent.size)

        val partPinned = UnifiedMenuLogic.partitionLiveAndRecent(sorted, UnifiedFilterTab.PINNED)
        assertFalse(partPinned.showDividers)

        assertEquals(UnifiedFilterTab.RECENT, UnifiedFilterTab.fromStored("live"))
        assertEquals(UnifiedFilterTab.RECENT, UnifiedFilterTab.fromStored("recent"))
        assertEquals(UnifiedFilterTab.PINNED, UnifiedFilterTab.fromStored("pinned"))
        assertEquals(UnifiedFilterTab.ALL, UnifiedFilterTab.fromStored("all"))
        assertEquals(UnifiedFilterTab.RECENT, UnifiedFilterTab.fromStored(null))
        assertEquals(UnifiedFilterTab.RECENT, UnifiedFilterState().tab)
        assertEquals("No sessions yet.", UnifiedMenuLogic.emptyListMessage("", UnifiedFilterTab.RECENT))
        assertEquals("No pinned sessions.", UnifiedMenuLogic.emptyListMessage("", UnifiedFilterTab.PINNED))
        assertEquals("No sessions yet.", UnifiedMenuLogic.emptyListMessage("", UnifiedFilterTab.ALL))
        assertEquals("No matching sessions.", UnifiedMenuLogic.emptyListMessage("foo", UnifiedFilterTab.RECENT))
        assertEquals("No matching pinned sessions.", UnifiedMenuLogic.emptyListMessage("foo", UnifiedFilterTab.PINNED))
        assertEquals("No matching sessions.", UnifiedMenuLogic.emptyListMessage("foo", UnifiedFilterTab.ALL))
        assertEquals(0, normalizeAutoArchiveDays("0"))
        assertEquals(7, normalizeAutoArchiveDays("7"))
        assertEquals(14, normalizeAutoArchiveDays("14"))
        assertEquals(30, normalizeAutoArchiveDays("30"))
        assertEquals(0, normalizeAutoArchiveDays("99"))
    }
}
