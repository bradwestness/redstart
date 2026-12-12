package cc.westness.redstart

import android.content.Context
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.test.core.app.ApplicationProvider
import cc.westness.redstart.ui.theme.ThemePreference
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class FleetCommandCenterTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun fleetJsonParsersDecodeInboxHealthPeersSchedulesAndSearch() {
        val inbox = FleetJsonParsers.parseFleetInbox(
            JSONObject(
                """
                {
                  "host_count": 2,
                  "reachable_hosts": 2,
                  "items": [
                    {
                      "host_id": "gpu-1",
                      "host_name": "gpu-rig",
                      "host_web_url": "https://gpu-rig.ts.net:8444",
                      "host_ws_url": "wss://gpu-rig.ts.net:8444/ws",
                      "is_self": false,
                      "id": "unread:s1",
                      "kind": "unread_turn",
                      "priority": 3,
                      "agent_id": "claude",
                      "agent_label": "Claude",
                      "session_id": "s1",
                      "session_title": "Train LoRA",
                      "summary": "Finished epoch 4",
                      "created_at_ms": 1700000000000
                    }
                  ]
                }
                """.trimIndent(),
            ),
        )
        assertEquals(2, inbox.hostCount)
        assertEquals(1, inbox.items.size)
        assertEquals("gpu-rig · Claude", inbox.items[0].hostAgentBadge)

        val health = FleetJsonParsers.parseFleetHealth(
            JSONObject(
                """
                {
                  "hosts": [
                    {
                      "peer_id": "peer-1",
                      "host_id": "gpu-1",
                      "host_name": "gpu-rig",
                      "web_url": "https://gpu-rig.ts.net:8444",
                      "ws_url": "wss://gpu-rig.ts.net:8444/ws",
                      "is_self": false,
                      "online": true,
                      "latency_ms": 14,
                      "server_version": "0.2.0",
                      "latest_version": "0.3.0",
                      "update_available": true,
                      "can_self_update": true,
                      "cpu_usage_pct": 42.0,
                      "mem_used_mb": 16384,
                      "mem_total_mb": 65536,
                      "gpu": { "name": "RTX 4090", "mem_used_mb": 12288, "mem_total_mb": 24576 },
                      "active_turns": 2,
                      "installed_agents": ["claude", "agy"],
                      "running_agents": ["claude"],
                      "can_wake": true,
                      "mac_address": "AA:BB:CC:DD:EE:FF"
                    }
                  ]
                }
                """.trimIndent(),
            ),
        )
        assertEquals(1, health.size)
        assertTrue(health[0].updateAvailable)
        assertEquals("CPU 42% · RAM 16/64G · VRAM 12/24G · 2 turns · 14ms", formatFleetHostMetricsLine(health[0]))

        val search = FleetJsonParsers.parseFleetSearch(
            JSONObject(
                """
                {
                  "searched_hosts": 2,
                  "hits": [
                    {
                      "host_id": "gpu-1",
                      "host_name": "gpu-rig",
                      "host_web_url": "https://gpu-rig.ts.net:8444",
                      "host_ws_url": "wss://gpu-rig.ts.net:8444/ws",
                      "is_self": false,
                      "session_id": "s-99",
                      "session_title": "CUDA kernel",
                      "snippet": "achieved 980 TFLOPS"
                    }
                  ]
                }
                """.trimIndent(),
            ),
        )
        assertEquals(2, search.searchedHosts)
        assertEquals("s-99", search.hits[0].sessionId)
    }

    @Test
    fun sessionSearchIndexSearchesAcrossAllSavedHostsAndMergesWithoutDuplicates() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val idx = SessionSearchIndex(ctx)
        try {
            idx.indexSessionMessages("s-a", listOf("Agent" to "Rust allocator tuning"), hostId = "host-a")
            idx.indexSessionMessages("s-b", listOf("Agent" to "CUDA allocator benchmark"), hostId = "host-b")

            val hits = idx.searchAllHosts("allocator", limit = 10)
            assertEquals(2, hits.size)
            assertTrue(hits.any { it.hostId == "host-a" && it.sessionId == "s-a" })
            assertTrue(hits.any { it.hostId == "host-b" && it.sessionId == "s-b" })

            val snap = RedstartUiState(
                activeHostId = "host-a",
                hostName = "Workstation",
                savedHosts = listOf(
                    SavedHostProfile(id = "host-a", name = "Workstation", baseUrl = "wss://a.ts.net/ws"),
                    SavedHostProfile(id = "host-b", name = "GPU Rig", baseUrl = "wss://b.ts.net/ws"),
                ),
            )
            val remote = listOf(
                FleetSearchHitUi(
                    hostId = "host-b",
                    hostName = "GPU Rig",
                    hostWebUrl = "https://b.ts.net",
                    hostWsUrl = "wss://b.ts.net/ws",
                    isSelf = false,
                    sessionId = "s-b",
                    snippet = "Remote authoritative snippet",
                ),
            )
            val merged = FleetMergeHelpers.mergeFederatedSearchHits(snap, remote, hits)
            assertEquals(2, merged.size)
            assertEquals("Remote authoritative snippet", merged.first { it.sessionId == "s-b" }.snippet)
            assertTrue(merged.first { it.sessionId == "s-a" }.fromLocalIndex)
        } finally {
            idx.close()
        }
    }

    @Test
    fun mergeFederatedSearchHitsDeduplicatesServerHostIdPreservesTitlesAndMarksDefaultSelf() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val idx = SessionSearchIndex(ctx)
        try {
            val uuid = "3ab8c54b-d008-48d4-8867-111122223333"
            idx.indexSessionMessages(
                uuid,
                listOf("Agent" to "let's check bazzite statusline"),
                hostId = "local-bazzite-profile",
                title = "Statusline branch fix",
                cwd = "/home/brad/source/statusline",
            )
            idx.indexSessionMessages(
                "self-default-sess",
                listOf("You" to "let's check local default"),
                hostId = SessionSearchIndex.DEFAULT_HOST_ID,
                title = "Local default title",
            )

            val localHits = idx.searchAllHosts("check", limit = 10)
            val snap = RedstartUiState(
                activeHostId = "host-mac",
                hostName = "Mac",
                url = "wss://mac.ts.net/ws",
                savedHosts = listOf(
                    SavedHostProfile(id = "host-mac", name = "Mac", baseUrl = "wss://mac.ts.net/ws", serverHostId = "mac"),
                    SavedHostProfile(id = "local-bazzite-profile", name = "bazzite", baseUrl = "wss://bazzite.ts.net/ws", serverHostId = "bazzite"),
                ),
            )
            val remote = listOf(
                FleetSearchHitUi(
                    hostId = "bazzite",
                    hostName = "bazzite",
                    hostWebUrl = "https://bazzite.ts.net",
                    hostWsUrl = "wss://bazzite.ts.net/ws",
                    isSelf = false,
                    sessionId = uuid,
                    sessionTitle = "Statusline branch fix",
                    snippet = "Remote bazzite match",
                ),
            )
            val merged = FleetMergeHelpers.mergeFederatedSearchHits(snap, remote, localHits)
            assertEquals("serverHostId vs saved profile id must deduplicate", 2, merged.size)
            val bazziteHit = merged.first { it.sessionId == uuid }
            assertFalse("live remote hit must win over cached duplicate", bazziteHit.fromLocalIndex)
            assertEquals("Statusline branch fix", bazziteHit.sessionTitle)
            val defaultSelfHit = merged.first { it.sessionId == "self-default-sess" }
            assertTrue("DEFAULT_HOST_ID cached hit must resolve as self", defaultSelfHit.isSelf)
            assertEquals("Local default title", defaultSelfHit.sessionTitle)

            // Offline fallback without remote hits preserves persisted title & cwd from v4 index.
            val offlineMerged = FleetMergeHelpers.mergeFederatedSearchHits(snap, emptyList(), localHits)
            val cachedBazzite = offlineMerged.first { it.sessionId == uuid }
            assertTrue(cachedBazzite.fromLocalIndex)
            assertEquals("Statusline branch fix", cachedBazzite.sessionTitle)
            assertEquals("/home/brad/source/statusline", cachedBazzite.cwd)
        } finally {
            idx.close()
        }
    }

    @Test
    fun applySyncedPrefsUpdatesThemeVoiceAndPersistsToSharedPrefs() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val store = ctx.getSharedPreferences("fleet_prefs_test", Context.MODE_PRIVATE)
        store.edit().clear().commit()
        val state = MutableStateFlow(RedstartUiState())
        var ttsApplied = false
        var syncedBusyMode: BusySendMode? = null

        FleetMergeHelpers.applySyncedPrefsToState(
            prefs = mapOf(
                "theme" to "dark",
                "busy_send_mode" to "interrupt",
                "voice_replies" to "true",
                "concise_mode" to "true",
                "enter_to_send" to "false",
                "ptt_auto_send" to "false",
                "ptt_raw_audio" to "true",
                "tts_voice" to "en-us-neural",
                "tts_rate" to "1.35",
            ),
            state = state,
            store = store,
            onTtsConfigChanged = { voice, rate -> ttsApplied = voice == "en-us-neural" && rate == 1.35f },
            onBusySendModeSynced = { syncedBusyMode = it },
        )

        assertEquals(ThemePreference.DARK, state.value.themePreference)
        assertEquals(BusySendMode.INTERRUPT, state.value.busySendMode)
        assertEquals(BusySendMode.INTERRUPT, syncedBusyMode)
        assertTrue(state.value.voiceRepliesEnabled)
        assertTrue(state.value.conciseModeEnabled)
        assertFalse(state.value.enterToSendEnabled)
        assertFalse(state.value.pttAutoSendEnabled)
        assertTrue(state.value.rawAudioPromptsEnabled)
        assertEquals("en-us-neural", state.value.selectedVoiceName)
        assertEquals(1.35f, state.value.speechRate, 0.001f)
        assertTrue(ttsApplied)

        assertEquals("DARK", store.getString("theme_preference", null))
        assertEquals("interrupt", store.getString("busy_send_mode", null))
        assertTrue(store.getBoolean("voice_replies_enabled", false))
        assertTrue(store.getBoolean("concise_mode_enabled", false))
        assertFalse(store.getBoolean("enter_to_send", true))
        assertFalse(store.getBoolean("ptt_auto_send", true))
        assertTrue(store.getBoolean("raw_audio_prompts", false))
        assertEquals("en-us-neural", store.getString("tts_voice_name", null))
        assertEquals(1.35f, store.getFloat("tts_speech_rate", 1.0f), 0.001f)

        // Invalid busy_send_mode value is ignored instead of clobbering existing mode.
        syncedBusyMode = null
        FleetMergeHelpers.applySyncedPrefsToState(
            prefs = mapOf("busy_send_mode" to "bogus"),
            state = state,
            store = store,
            onTtsConfigChanged = { _, _ -> },
            onBusySendModeSynced = { syncedBusyMode = it },
        )
        assertEquals(BusySendMode.INTERRUPT, state.value.busySendMode)
        assertEquals(null, syncedBusyMode)

        // Verify all synced preferences survive an Android app restart via RedstartPrefsStore.
        val reloaded = RedstartPrefsStore.loadInitialUiState(store) {}
        assertEquals(ThemePreference.DARK, reloaded.themePreference)
        assertEquals(BusySendMode.INTERRUPT, reloaded.busySendMode)
        assertTrue(reloaded.voiceRepliesEnabled)
        assertTrue(reloaded.conciseModeEnabled)
        assertFalse(reloaded.enterToSendEnabled)
        assertFalse(reloaded.pttAutoSendEnabled)
        assertTrue(reloaded.rawAudioPromptsEnabled)
        assertEquals("en-us-neural", reloaded.selectedVoiceName)
        assertEquals(1.35f, reloaded.speechRate, 0.001f)
    }

    @Test
    fun pushSyncedPrefAsyncPushesWhenUrlPresentAndSkipsBlankUrl() = runBlocking {
        val scope = CoroutineScope(SupervisorJob())
        try {
            val pushed = CopyOnWriteArrayList<Triple<String, String?, Map<String, String>>>()
            val disconnected = MutableStateFlow(RedstartUiState(url = "   "))
            val skipped = FleetMergeHelpers.pushSyncedPrefAsync(
                scope = scope,
                state = disconnected,
                key = "theme",
                value = "dark",
                dispatcher = kotlinx.coroutines.Dispatchers.Unconfined,
            ) { url, tok, patch ->
                pushed.add(Triple(url, tok, patch))
                true
            }
            assertEquals(null, skipped)
            assertTrue(pushed.isEmpty())

            val connected = MutableStateFlow(RedstartUiState(url = "wss://host.ts.net/ws", token = "secret"))
            val job = FleetMergeHelpers.pushSyncedPrefAsync(
                scope = scope,
                state = connected,
                key = "busy_send_mode",
                value = "interrupt",
                dispatcher = kotlinx.coroutines.Dispatchers.Unconfined,
            ) { url, tok, patch ->
                pushed.add(Triple(url, tok, patch))
                true
            }
            assertNotNull(job)
            job!!.join()
            assertEquals(1, pushed.size)
            assertEquals("wss://host.ts.net/ws", pushed[0].first)
            assertEquals("secret", pushed[0].second)
            assertEquals(mapOf("busy_send_mode" to "interrupt"), pushed[0].third)
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun fleetCommandCenterTabsRenderInboxAndHealthCards() {
        val fleet = FleetUiState(
            isOpen = true,
            activeTab = FleetTab.HEALTH,
            healthHosts = listOf(
                FleetHostHealthUi(
                    peerId = "p1",
                    hostId = "gpu-1",
                    hostName = "gpu-rig",
                    webUrl = "https://gpu-rig.ts.net:8444",
                    wsUrl = "wss://gpu-rig.ts.net:8444/ws",
                    isSelf = false,
                    online = false,
                    canWake = true,
                    error = "Sleeping",
                ),
            ),
        )
        composeRule.setContent {
            MaterialTheme {
                FleetHealthTabContent(
                    fleet = fleet,
                    tailnetDiscovered = emptyList(),
                    onCheckUpdates = {},
                    onUpdateHost = {},
                    onRollingUpdateAll = {},
                    onWakeHost = {},
                    onSavePeer = { _, _, _, _, _ -> },
                    onDeletePeer = {},
                )
            }
        }
        composeRule.onNodeWithText("gpu-rig").assertIsDisplayed()
        composeRule.onNodeWithText(" Wake-on-LAN").assertIsDisplayed()
    }

    @Test
    fun canonicalHostKeyAndMergeSavedHostsDeduplicateHttpsAndSubpathUrls() = runBlocking {
        assertEquals(
            FleetMergeHelpers.canonicalHostKey("wss://homelab.ts.net:8444/acp"),
            FleetMergeHelpers.canonicalHostKey("https://homelab.ts.net:8444/"),
        )
        assertEquals(
            FleetMergeHelpers.canonicalHostKey("wss://homelab.ts.net/acp"),
            FleetMergeHelpers.canonicalHostKey("https://homelab.ts.net/acp/ui"),
        )
        assertEquals(
            FleetMergeHelpers.canonicalHostKey("wss://ui/acp"),
            FleetMergeHelpers.canonicalHostKey("https://ui/"),
        )

        val snap = RedstartUiState(
            activeHostId = "h-self",
            url = "wss://homelab.ts.net/acp",
            savedHosts = listOf(
                SavedHostProfile(id = "h-self", name = "Homelab", baseUrl = "wss://homelab.ts.net/acp"),
                SavedHostProfile(id = "h-gpu", name = "GPU Rig", baseUrl = "wss://gpu.ts.net/acp"),
            ),
        )
        val matchedByWeb = FleetMergeHelpers.findSavedHost(
            snap = snap,
            hostId = "unknown-id",
            wsUrl = "",
            webUrl = "https://gpu.ts.net/acp/ui",
        )
        assertNotNull(matchedByWeb)
        assertEquals("h-gpu", matchedByWeb?.id)

        val serverHosts = listOf(
            FleetHostHealthUi(
                peerId = "self-id",
                hostId = "self-id",
                hostName = "Homelab",
                webUrl = "https://homelab.ts.net/acp/ui",
                wsUrl = "wss://homelab.ts.net/acp",
                isSelf = true,
                online = true,
            ),
            FleetHostHealthUi(
                peerId = "peer-gpu",
                hostId = "rs-gpu",
                hostName = "GPU Rig",
                webUrl = "https://gpu.ts.net/acp/ui",
                wsUrl = "wss://gpu.ts.net/acp",
                isSelf = false,
                online = true,
            ),
        )
        val merged = FleetMergeHelpers.mergeSavedHostsIntoHealth(snap, serverHosts, checkUpdates = false)
        assertEquals(2, merged.size)
    }

    @Test
    fun handsFreeModeExitDuringInFlightInboxPollSuppressesLateAnnouncement() = runBlocking {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val idx = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob())
        try {
            val pollStarted = CompletableDeferred<Unit>()
            val allowResolve = CompletableDeferred<Unit>()
            val spoken = CopyOnWriteArrayList<String>()
            val state = MutableStateFlow(
                RedstartUiState(
                    isConnected = true,
                    url = "wss://homelab.ts.net/acp",
                    isHandsFreeMode = true,
                ),
            )
            val coordinator = FleetCoordinator(
                scope = scope,
                state = state,
                searchIndex = idx,
                onSelectHostAndSession = { _, _, _ -> },
                onSelectHostProfile = {},
                onSelectAgentAndSession = { _, _ -> },
                onApplySyncedPrefs = {},
                onSpeakHandsFreeAlert = { spoken.add(it) },
                fetchInbox = {
                    pollStarted.complete(Unit)
                    allowResolve.await()
                    FleetInboxApiResult(
                        items = listOf(
                            FleetAttentionItemUi(
                                hostId = "gpu-1",
                                hostName = "GPU Rig",
                                hostWebUrl = "https://gpu.ts.net/",
                                hostWsUrl = "wss://gpu.ts.net/acp",
                                isSelf = false,
                                item = AttentionItemUi(
                                    id = "perm:1",
                                    kind = AttentionKind.PERMISSION,
                                    priority = 1,
                                    agentId = "claude",
                                    agentLabel = "Claude",
                                    sessionId = "s1",
                                    sessionTitle = "Train",
                                    cwd = null,
                                    scheduleName = null,
                                    summary = "Approve tool",
                                    status = null,
                                    createdAtMs = 1L,
                                ),
                            ),
                        ),
                        hostCount = 2,
                        reachableHosts = 2,
                    )
                },
            )

            coordinator.setHandsFreeModeFleetAlertsActive(true)
            withTimeout(3_000L) { pollStarted.await() }

            // Exit Hands-Free Mode while the poll is still in flight.
            state.value = state.value.copy(isHandsFreeMode = false)
            coordinator.setHandsFreeModeFleetAlertsActive(false)
            allowResolve.complete(Unit)

            // Re-enter Hands-Free Mode with a fresh poll to confirm alerts work cleanly again.
            val secondSpoken = CompletableDeferred<String>()
            val secondState = MutableStateFlow(
                RedstartUiState(isConnected = true, url = "wss://homelab.ts.net/acp", isHandsFreeMode = true),
            )
            val coordinator2 = FleetCoordinator(
                scope = scope,
                state = secondState,
                searchIndex = idx,
                onSelectHostAndSession = { _, _, _ -> },
                onSelectHostProfile = {},
                onSelectAgentAndSession = { _, _ -> },
                onApplySyncedPrefs = {},
                onSpeakHandsFreeAlert = { secondSpoken.complete(it) },
                fetchInbox = {
                    FleetInboxApiResult(
                        items = listOf(
                            FleetAttentionItemUi(
                                hostId = "gpu-1",
                                hostName = "GPU Rig",
                                hostWebUrl = "https://gpu.ts.net/",
                                hostWsUrl = "wss://gpu.ts.net/acp",
                                isSelf = false,
                                item = AttentionItemUi(
                                    id = "unread:2",
                                    kind = AttentionKind.UNREAD_TURN,
                                    priority = 3,
                                    agentId = "claude",
                                    agentLabel = "Claude",
                                    sessionId = "s2",
                                    sessionTitle = "Bench",
                                    cwd = null,
                                    scheduleName = null,
                                    summary = "Done",
                                    status = null,
                                    createdAtMs = 2L,
                                ),
                            ),
                        ),
                        hostCount = 2,
                        reachableHosts = 2,
                    )
                },
            )
            coordinator2.setHandsFreeModeFleetAlertsActive(true)
            val alert = withTimeout(3_000L) { secondSpoken.await() }
            assertEquals("On GPU Rig, Claude finished a turn.", alert)
            assertTrue("Late alert after exit must be suppressed", spoken.isEmpty())
            coordinator.clear()
            coordinator2.clear()
        } finally {
            scope.cancel()
            idx.close()
        }
    }

    @Test
    fun staleSearchAndCrossTabRefreshesDoNotClobberActiveFleetState() = runBlocking {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val idx = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob())
        try {
            val searchStarted = CompletableDeferred<Unit>()
            val releaseSearch = CompletableDeferred<Unit>()
            val healthStarted = CompletableDeferred<Unit>()
            val releaseHealth = CompletableDeferred<Unit>()
            val inboxCalls = AtomicInteger(0)
            val state = MutableStateFlow(
                RedstartUiState(
                    url = "wss://homelab.ts.net/acp",
                    fleet = FleetUiState(isOpen = true, activeTab = FleetTab.SEARCH),
                ),
            )
            val coordinator = FleetCoordinator(
                scope = scope,
                state = state,
                searchIndex = idx,
                onSelectHostAndSession = { _, _, _ -> },
                onSelectHostProfile = {},
                onSelectAgentAndSession = { _, _ -> },
                onApplySyncedPrefs = {},
                onSpeakHandsFreeAlert = {},
                fetchInbox = {
                    inboxCalls.incrementAndGet()
                    FleetInboxApiResult(emptyList(), 1, 1)
                },
                fetchHealthData = { _, _ ->
                    healthStarted.complete(Unit)
                    releaseHealth.await()
                    listOf(
                        FleetHostHealthUi(
                            peerId = "self",
                            hostId = "self",
                            hostName = "Workstation",
                            webUrl = "https://homelab.ts.net/",
                            wsUrl = "wss://homelab.ts.net/acp",
                            isSelf = true,
                            online = true,
                        ),
                    ) to emptyList()
                },
                fetchRemoteSearch = { _, q ->
                    searchStarted.complete(Unit)
                    releaseSearch.await()
                    FleetSearchApiResult(
                        hits = listOf(
                            FleetSearchHitUi(
                                hostId = "gpu-1",
                                hostName = "GPU Rig",
                                hostWebUrl = "https://gpu.ts.net/",
                                hostWsUrl = "wss://gpu.ts.net/acp",
                                isSelf = false,
                                sessionId = "s1",
                                snippet = "match for $q",
                            ),
                        ),
                        searchedHosts = 2,
                    )
                },
            )

            // 1. Trigger search "ab", wait for remote query to start, then backspace to "a".
            coordinator.updateSearchQuery("ab")
            withTimeout(3_000L) { searchStarted.await() }
            coordinator.updateSearchQuery("a")
            assertFalse(state.value.fleet.loading)
            assertTrue(state.value.fleet.searchHits.isEmpty())
            releaseSearch.complete(Unit)

            // 2. Switch to Health tab, start refreshHealth, run refreshInbox concurrently, then complete Health.
            state.value = state.value.copy(fleet = state.value.fleet.copy(activeTab = FleetTab.HEALTH))
            coordinator.refreshHealth(checkUpdates = false)
            withTimeout(3_000L) { healthStarted.await() }
            coordinator.refreshInbox()
            withTimeout(3_000L) {
                while (inboxCalls.get() == 0) kotlinx.coroutines.yield()
            }
            releaseHealth.complete(Unit)
            withTimeout(3_000L) {
                while (state.value.fleet.healthHosts.isEmpty()) kotlinx.coroutines.yield()
            }
            assertEquals(1, state.value.fleet.healthHosts.size)
            assertEquals("Workstation", state.value.fleet.healthHosts[0].hostName)
            assertTrue("Stale 'ab' search results must never overwrite cleared search", state.value.fleet.searchHits.isEmpty())
            coordinator.clear()
        } finally {
            scope.cancel()
            idx.close()
        }
    }

    @Test
    fun hostSwitchTeardownCancelsWakeAndPreventsStaleRefreshClobbering() = runBlocking {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val idx = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob())
        try {
            val hostAHealthStarted = CompletableDeferred<Unit>()
            val releaseHostAHealth = CompletableDeferred<Unit>()
            val probeStarted = CompletableDeferred<Unit>()
            val releaseProbe = CompletableDeferred<Unit>()
            val autoSelectedProfiles = CopyOnWriteArrayList<SavedHostProfile>()

            val gpuProfile = SavedHostProfile(id = "h-gpu", name = "GPU Rig", baseUrl = "wss://gpu.ts.net/acp")
            val hostBProfile = SavedHostProfile(id = "h-b", name = "Host B", baseUrl = "wss://host-b.ts.net/acp")
            val state = MutableStateFlow(
                RedstartUiState(
                    activeHostId = "h-a",
                    hostName = "Host A",
                    url = "wss://host-a.ts.net/acp",
                    savedHosts = listOf(
                        SavedHostProfile(id = "h-a", name = "Host A", baseUrl = "wss://host-a.ts.net/acp"),
                        hostBProfile,
                        gpuProfile,
                    ),
                    fleet = FleetUiState(isOpen = true, activeTab = FleetTab.HEALTH),
                ),
            )
            val coordinator = FleetCoordinator(
                scope = scope,
                state = state,
                searchIndex = idx,
                onSelectHostAndSession = { _, _, _ -> },
                onSelectHostProfile = { autoSelectedProfiles.add(it) },
                onSelectAgentAndSession = { _, _ -> },
                onApplySyncedPrefs = {},
                onSpeakHandsFreeAlert = {},
                fetchHealthData = { snap, _ ->
                    if (snap.activeHostId == "h-a") {
                        hostAHealthStarted.complete(Unit)
                        releaseHostAHealth.await()
                        listOf(
                            FleetHostHealthUi(
                                peerId = "self-a",
                                hostId = "self-a",
                                hostName = "Stale Host A",
                                webUrl = "https://host-a.ts.net/",
                                wsUrl = "wss://host-a.ts.net/acp",
                                isSelf = true,
                                online = true,
                            ),
                        ) to emptyList()
                    } else {
                        listOf(
                            FleetHostHealthUi(
                                peerId = "self-b",
                                hostId = "self-b",
                                hostName = "Fresh Host B",
                                webUrl = "https://host-b.ts.net/",
                                wsUrl = "wss://host-b.ts.net/acp",
                                isSelf = true,
                                online = true,
                            ),
                        ) to emptyList()
                    }
                },
                wakePeer = { _, _ -> Result.success(FleetWakeApiResult(ok = true, detail = "WoL sent", relayedVia = null)) },
                probeWakeHealth = { _, _ ->
                    probeStarted.complete(Unit)
                    releaseProbe.await()
                    true
                },
                wakePollDelayMs = 1L,
            )

            // 1. On Host A, start both a slow refreshHealth and a WoL poll for gpu-rig.
            coordinator.refreshHealth(checkUpdates = false)
            coordinator.wakeHost(
                FleetHostHealthUi(
                    peerId = "peer-gpu",
                    hostId = "h-gpu",
                    hostName = "GPU Rig",
                    webUrl = "https://gpu.ts.net/",
                    wsUrl = "wss://gpu.ts.net/acp",
                    isSelf = false,
                    online = false,
                    canWake = true,
                ),
            )
            withTimeout(3_000L) { hostAHealthStarted.await() }
            withTimeout(3_000L) { probeStarted.await() }

            // 2. Switch to Host B -> teardown resets FleetUiState and invalidates Host A's jobs.
            coordinator.clear()
            state.value = state.value.copy(
                activeHostId = hostBProfile.id,
                hostName = hostBProfile.name,
                url = hostBProfile.baseUrl,
            )
            assertFalse(state.value.fleet.isOpen)
            assertFalse(state.value.fleet.loading)
            assertTrue(state.value.fleet.healthHosts.isEmpty())
            assertTrue(state.value.fleet.wakingHostIds.isEmpty())

            // 3. Complete Host A's in-flight health refresh and WoL probe (reporting reachable).
            releaseHostAHealth.complete(Unit)
            releaseProbe.complete(Unit)

            // 4. Refresh Host B and verify Host A's stale refresh and WoL auto-switch never took effect.
            coordinator.open(FleetTab.HEALTH)
            withTimeout(3_000L) {
                while (state.value.fleet.healthHosts.isEmpty()) kotlinx.coroutines.yield()
            }
            assertEquals(1, state.value.fleet.healthHosts.size)
            assertEquals("Fresh Host B", state.value.fleet.healthHosts[0].hostName)
            assertTrue("Host A WoL must not hijack connection after host switch", autoSelectedProfiles.isEmpty())
            coordinator.clear()
        } finally {
            scope.cancel()
            idx.close()
        }
    }

    @Test
    fun handsFreeModeFleetAlertsReArmAfterHostSwitchAndPreserveDedupeOnSameHostReconnect() = runBlocking {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val idx = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob())
        try {
            val hostAPollCount = AtomicInteger(0)
            val hostBPollCount = AtomicInteger(0)
            val spoken = CopyOnWriteArrayList<String>()
            val hostASpoke = CompletableDeferred<Unit>()
            val hostBSpoke = CompletableDeferred<Unit>()

            val state = MutableStateFlow(
                RedstartUiState(
                    activeHostId = "h-a",
                    hostName = "Host A",
                    url = "wss://host-a.ts.net/acp",
                    isConnected = true,
                    isHandsFreeMode = false,
                ),
            )
            val coordinator = FleetCoordinator(
                scope = scope,
                state = state,
                searchIndex = idx,
                onSelectHostAndSession = { _, _, _ -> },
                onSelectHostProfile = {},
                onSelectAgentAndSession = { _, _ -> },
                onApplySyncedPrefs = {},
                onSpeakHandsFreeAlert = { msg ->
                    spoken.add(msg)
                    if (msg.contains("Remote A")) hostASpoke.complete(Unit)
                    if (msg.contains("Remote B")) hostBSpoke.complete(Unit)
                },
                fetchInbox = { snap ->
                    if (snap.activeHostId == "h-a") {
                        hostAPollCount.incrementAndGet()
                        FleetInboxApiResult(
                            items = listOf(
                                FleetAttentionItemUi(
                                    hostId = "remote-a",
                                    hostName = "Remote A",
                                    hostWebUrl = "https://remote-a.ts.net/",
                                    hostWsUrl = "wss://remote-a.ts.net/acp",
                                    isSelf = false,
                                    item = AttentionItemUi(
                                        id = "u-a",
                                        kind = AttentionKind.UNREAD_TURN,
                                        priority = 3,
                                        agentId = "claude",
                                        agentLabel = "Claude",
                                        sessionId = "s-a",
                                        sessionTitle = "Build A",
                                        cwd = null,
                                        scheduleName = null,
                                        summary = "Done on A",
                                        status = null,
                                        createdAtMs = 1_700_000_000_000L,
                                    ),
                                ),
                            ),
                            hostCount = 2,
                            reachableHosts = 2,
                        )
                    } else {
                        hostBPollCount.incrementAndGet()
                        FleetInboxApiResult(
                            items = listOf(
                                FleetAttentionItemUi(
                                    hostId = "remote-b",
                                    hostName = "Remote B",
                                    hostWebUrl = "https://remote-b.ts.net/",
                                    hostWsUrl = "wss://remote-b.ts.net/acp",
                                    isSelf = false,
                                    item = AttentionItemUi(
                                        id = "u-b",
                                        kind = AttentionKind.UNREAD_TURN,
                                        priority = 3,
                                        agentId = "claude",
                                        agentLabel = "Claude",
                                        sessionId = "s-b",
                                        sessionTitle = "Build B",
                                        cwd = null,
                                        scheduleName = null,
                                        summary = "Done on B",
                                        status = null,
                                        createdAtMs = 1_700_000_000_000L,
                                    ),
                                ),
                            ),
                            hostCount = 2,
                            reachableHosts = 2,
                        )
                    }
                },
            )

            // 1. Guard: arming while not in Hands-Free Mode must be a no-op.
            coordinator.setHandsFreeModeFleetAlertsActive(true)
            assertEquals(0, hostAPollCount.get())

            // 2. Enter Hands-Free Mode on Host A -> polls and speaks Remote A once.
            state.value = state.value.copy(isHandsFreeMode = true)
            coordinator.setHandsFreeModeFleetAlertsActive(true)
            withTimeout(3_000L) { hostASpoke.await() }
            assertEquals(1, spoken.size)

            // 3. Same-host reconnect without clear() -> resumeHandsFreeModeFleetAlertsIfEligible is a no-op (no duplicate speech).
            coordinator.resumeHandsFreeModeFleetAlertsIfEligible()
            assertEquals(1, hostAPollCount.get())
            assertEquals(1, spoken.size)

            // 4. Switch to Host B -> clear() cancels Host A's poller while isHandsFreeMode remains true.
            coordinator.clear()
            state.value = state.value.copy(
                activeHostId = "h-b",
                hostName = "Host B",
                url = "wss://host-b.ts.net/acp",
                isConnected = true,
            )

            // 5. Stale epoch resume must NOT start polling.
            coordinator.resumeHandsFreeModeFleetAlertsIfEligible(isStillCurrent = { false })
            assertEquals(0, hostBPollCount.get())

            // 6. Current Host B connect commit re-arms Hands-Free Mode fleet alerts on Host B.
            coordinator.resumeHandsFreeModeFleetAlertsIfEligible(isStillCurrent = { true })
            withTimeout(3_000L) { hostBSpoke.await() }
            assertEquals(2, spoken.size)
            assertTrue(spoken.last().contains("Remote B"))

            // 7. Exit Hands-Free Mode cleans up polling.
            state.value = state.value.copy(isHandsFreeMode = false)
            coordinator.setHandsFreeModeFleetAlertsActive(false)
            coordinator.clear()
        } finally {
            scope.cancel()
            idx.close()
        }
    }

    @Test
    fun jumpToHostSessionSurfacesVisibleBannerAndReturnsFalseForUnsavedPeer() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val idx = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob())
        try {
            val jumpedTargets = mutableListOf<Pair<String, String>>()
            val state = MutableStateFlow(
                RedstartUiState(
                    activeHostId = "h-self",
                    url = "wss://self.ts.net/acp",
                    bannerSessionId = "old-session",
                    savedHosts = listOf(
                        SavedHostProfile(id = "h-self", name = "Self", baseUrl = "wss://self.ts.net/acp"),
                        SavedHostProfile(id = "h-saved", name = "Saved Rig", baseUrl = "wss://saved.ts.net/acp"),
                    ),
                ),
            )
            val coordinator = FleetCoordinator(
                scope = scope,
                state = state,
                searchIndex = idx,
                onSelectHostAndSession = { hostId, sessionId, _ -> jumpedTargets.add(hostId to sessionId) },
                onSelectHostProfile = {},
                onSelectAgentAndSession = { _, _ -> },
                onApplySyncedPrefs = {},
                onSpeakHandsFreeAlert = {},
            )

            // 1. Unsaved trusted peer returns false, updates both visible bannerMessage and fleet.feedback, and avoids stale "Manage Hosts" copy.
            val jumpedUnsaved = coordinator.jumpToHostSession(
                hostId = "peer-unsaved",
                hostWsUrl = "wss://unsaved.ts.net/acp",
                hostWebUrl = "https://unsaved.ts.net/",
                isSelf = false,
                sessionId = "s-remote",
            )
            assertFalse(jumpedUnsaved)
            assertTrue(jumpedTargets.isEmpty())
            assertEquals("Save this host in Hosts to jump directly.", state.value.bannerMessage)
            assertEquals(null, state.value.bannerSessionId)
            assertEquals("Save this host in Hosts to jump directly.", state.value.fleet.feedback)

            // 2. Saved peer returns true and dispatches host + session selection.
            val jumpedSaved = coordinator.jumpToHostSession(
                hostId = "peer-saved",
                hostWsUrl = "wss://saved.ts.net/acp",
                hostWebUrl = "https://saved.ts.net/",
                isSelf = false,
                sessionId = "s-2",
            )
            assertTrue(jumpedSaved)
            assertEquals(listOf("h-saved" to "s-2"), jumpedTargets)
            coordinator.clear()
        } finally {
            scope.cancel()
            idx.close()
        }
    }

    @Test
    fun drawerSearchTracksDedicatedLoadingAndClearsStaleHitsAcrossQueries() = runBlocking {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val idx = SessionSearchIndex(ctx)
        val scope = CoroutineScope(SupervisorJob())
        try {
            val alphaStarted = CompletableDeferred<Unit>()
            val releaseAlpha = CompletableDeferred<Unit>()
            val betaStarted = CompletableDeferred<Unit>()
            val releaseBeta = CompletableDeferred<Unit>()
            val betaReturned = CompletableDeferred<Unit>()
            val state = MutableStateFlow(
                RedstartUiState(
                    url = "wss://homelab.ts.net/acp",
                    fleet = FleetUiState(isOpen = false, activeTab = FleetTab.INBOX, loading = true),
                ),
            )
            val coordinator = FleetCoordinator(
                scope = scope,
                state = state,
                searchIndex = idx,
                onSelectHostAndSession = { _, _, _ -> },
                onSelectHostProfile = {},
                onSelectAgentAndSession = { _, _ -> },
                onApplySyncedPrefs = {},
                onSpeakHandsFreeAlert = {},
                fetchRemoteSearch = { _, q ->
                    when (q) {
                        "alpha" -> {
                            alphaStarted.complete(Unit)
                            releaseAlpha.await()
                        }
                        "beta" -> {
                            betaStarted.complete(Unit)
                            releaseBeta.await()
                            betaReturned.complete(Unit)
                        }
                    }
                    FleetSearchApiResult(
                        hits = listOf(
                            FleetSearchHitUi(
                                hostId = "gpu-1",
                                hostName = "GPU Rig",
                                hostWebUrl = "https://gpu.ts.net/",
                                hostWsUrl = "wss://gpu.ts.net/acp",
                                isSelf = false,
                                sessionId = "s-$q",
                                sessionTitle = "Session $q",
                                snippet = "match for $q",
                            ),
                        ),
                        searchedHosts = 2,
                    )
                },
            )

            // 1. Even with activeTab == INBOX, starting a query sets searchLoading immediately (before debounce).
            coordinator.updateSearchQuery("alpha")
            assertTrue(state.value.fleet.searchLoading)
            assertTrue(state.value.fleet.isSearchingFor("alpha"))
            assertTrue(state.value.fleet.searchHits.isEmpty())

            withTimeout(3_000L) { alphaStarted.await() }
            assertTrue(state.value.fleet.searchLoading)
            releaseAlpha.complete(Unit)
            withTimeout(3_000L) {
                while (state.value.fleet.searchLoading) kotlinx.coroutines.yield()
            }
            assertEquals("alpha", state.value.fleet.searchResultsQuery)
            assertEquals(1, state.value.fleet.remoteSearchHitsFor("alpha").size)
            assertTrue("Unrelated INBOX loading flag must remain untouched", state.value.fleet.loading)

            // 2. Typing a new query immediately clears stale "alpha" hits and marks searchLoading = true.
            coordinator.updateSearchQuery("beta")
            assertTrue(state.value.fleet.searchLoading)
            assertEquals("", state.value.fleet.searchResultsQuery)
            assertTrue(state.value.fleet.searchHits.isEmpty())
            assertTrue(state.value.fleet.remoteSearchHitsFor("beta").isEmpty())

            // 3. Toggling "All hosts" off (query = "") while "beta" is in flight cancels and drops late results.
            withTimeout(3_000L) { betaStarted.await() }
            coordinator.updateSearchQuery("")
            assertFalse(state.value.fleet.searchLoading)
            assertEquals("", state.value.fleet.searchResultsQuery)
            assertTrue(state.value.fleet.searchHits.isEmpty())
            releaseBeta.complete(Unit)
            withTimeout(3_000L) { betaReturned.await() }
            // Run a follow-up query "gamma" after "beta" returns so any stale "beta" write would be observed.
            coordinator.updateSearchQuery("gamma")
            withTimeout(3_000L) {
                while (state.value.fleet.searchLoading || state.value.fleet.searchResultsQuery != "gamma") {
                    kotlinx.coroutines.yield()
                }
            }
            assertEquals(listOf("s-gamma"), state.value.fleet.searchHits.map { it.sessionId })
            assertFalse(state.value.fleet.searchLoading)

            coordinator.clear()
        } finally {
            scope.cancel()
            idx.close()
        }
    }

    @Test
    fun drawerRemoteSearchSectionShowsLoadingAndNeverRendersStaleHits() {
        val alphaHit = FleetSearchHitUi(
            hostId = "gpu-1",
            hostName = "GPU Rig",
            hostWebUrl = "https://gpu.ts.net/",
            hostWsUrl = "wss://gpu.ts.net/acp",
            isSelf = false,
            sessionId = "s-alpha",
            sessionTitle = "Alpha Session",
            snippet = "alpha snippet",
        )
        val uiState = androidx.compose.runtime.mutableStateOf(
            "alpha" to FleetUiState(
                activeTab = FleetTab.INBOX,
                loading = false,
                searchQuery = "alpha",
                searchLoading = true,
            ),
        )
        composeRule.setContent {
            val (q, fleet) = uiState.value
            MaterialTheme {
                DrawerRemoteSearchSection(query = q, fleet = fleet, onJumpHit = {})
            }
        }

        // 1. Pending search with activeTab == INBOX and fleet.loading == false shows searching indicator.
        composeRule.onNodeWithText("Searching across hosts…").assertIsDisplayed()

        // 2. Completed empty search does not get stuck even if unrelated fleet.loading == true.
        uiState.value = "alpha" to FleetUiState(
            activeTab = FleetTab.INBOX,
            loading = true,
            searchQuery = "alpha",
            searchLoading = false,
            searchResultsQuery = "alpha",
            searchHits = emptyList(),
            searchHostCount = 2,
        )
        composeRule.onNodeWithText("No matches on other hosts (2 searched).").assertIsDisplayed()

        // 3. Stale "alpha" hits must not render under a different query "beta".
        uiState.value = "beta" to FleetUiState(
            activeTab = FleetTab.INBOX,
            loading = false,
            searchQuery = "beta",
            searchLoading = false,
            searchResultsQuery = "alpha",
            searchHits = listOf(alphaHit),
            searchHostCount = 2,
        )
        composeRule.onNodeWithText("Searching across hosts…").assertIsDisplayed()
        composeRule.onNodeWithText("Alpha Session").assertDoesNotExist()

        // 4. Matching query displays the remote hit.
        uiState.value = "alpha" to FleetUiState(
            activeTab = FleetTab.INBOX,
            loading = false,
            searchQuery = "alpha",
            searchLoading = false,
            searchResultsQuery = "alpha",
            searchHits = listOf(alphaHit),
            searchHostCount = 2,
        )
        composeRule.onNodeWithText("Alpha Session").assertIsDisplayed()
    }

    @Test
    fun fleetCoordinatorPollsSelfAndPeerUpdatesUntilRestartCompletes() = runBlocking {
        val scope = CoroutineScope(SupervisorJob())
        try {
            val selfHost = FleetHostHealthUi(
                peerId = "self",
                hostId = "h-self",
                hostName = "bazzite",
                webUrl = "https://bazzite.ts.net:8444",
                wsUrl = "wss://bazzite.ts.net:8444/ws",
                isSelf = true,
                online = true,
                serverVersion = "0.5.2",
                latestVersion = "0.5.3",
                updateAvailable = true,
            )
            val peerHost = FleetHostHealthUi(
                peerId = "p-mac",
                hostId = "h-mac",
                hostName = "mac",
                webUrl = "https://mac.ts.net:8444",
                wsUrl = "wss://mac.ts.net:8444/ws",
                isSelf = false,
                online = true,
                serverVersion = "0.5.2",
                latestVersion = "0.5.3",
                updateAvailable = true,
            )
            val state = MutableStateFlow(
                RedstartUiState(
                    url = "wss://bazzite.ts.net:8444/ws",
                    isConnected = true,
                    fleet = FleetUiState(healthHosts = listOf(selfHost, peerHost)),
                ),
            )
            var selfProbeCalls = 0
            var selfReconnected = 0
            var peerPollCalls = 0
            val poller = FleetUpdatePoller(
                selfInitialDelayMs = 0L,
                selfPollDelayMs = 1L,
                selfMaxAttempts = 6,
                peerPollDelayMs = 1L,
                peerMaxAttempts = 6,
            )
            val idx = SessionSearchIndex(ApplicationProvider.getApplicationContext<Context>())
            try {
            val coord = FleetCoordinator(
                scope = scope,
                state = state,
                searchIndex = idx,
                onSelectHostAndSession = { _, _, _ -> },
                onSelectHostProfile = {},
                onSelectAgentAndSession = { _, _ -> },
                onApplySyncedPrefs = {},
                onSpeakHandsFreeAlert = {},
                fetchHealthData = { _, _ ->
                    peerPollCalls += 1
                    val nextPeer = when (peerPollCalls) {
                        1 -> peerHost.copy(online = false)
                        else -> peerHost.copy(online = true, serverVersion = "0.5.3", updateAvailable = false)
                    }
                    listOf(selfHost, nextPeer) to emptyList()
                },
                triggerUpdate = { _, hid, inc ->
                    val target = if (inc) selfHost else peerHost
                    Result.success(
                        FleetUpdateApiResult(
                            summary = "${target.hostName}: updating",
                            results = listOf(
                                FleetUpdateHostOutcome(
                                    hostId = hid ?: target.hostId,
                                    hostName = target.hostName,
                                    ok = true,
                                    status = "updating",
                                    detail = "restarting",
                                ),
                            ),
                        ),
                    )
                },
                probeSelfHealth = { _, _ ->
                    selfProbeCalls += 1
                    if (selfProbeCalls == 1) ServerHealthProbe.Unreachable
                    else ServerHealthProbe.Reachable("0.5.3")
                },
                onReconnectAfterSelfUpdate = { selfReconnected += 1 },
                updatePoller = poller,
            )

            coord.triggerHostUpdate(peerHost)
            val peerDeadline = System.currentTimeMillis() + 3_000L
            while (System.currentTimeMillis() < peerDeadline &&
                (peerHost.hostId in state.value.fleet.updatingHostIds || state.value.fleet.feedback?.contains("back online") != true)
            ) {
                kotlinx.coroutines.delay(10L)
            }
            assertTrue("expected peer update poll to complete", state.value.fleet.feedback?.contains("back online") == true)
            assertTrue("expected peer updatingHostIds cleared", peerHost.hostId !in state.value.fleet.updatingHostIds)

            coord.triggerHostUpdate(selfHost)
            val selfDeadline = System.currentTimeMillis() + 3_000L
            while (System.currentTimeMillis() < selfDeadline && selfReconnected == 0) {
                kotlinx.coroutines.delay(10L)
            }
            assertEquals(1, selfReconnected)
            assertTrue("expected self updatingHostIds cleared", selfHost.hostId !in state.value.fleet.updatingHostIds)
            } finally {
                idx.close()
            }
        } finally {
            scope.cancel()
        }
    }
}
