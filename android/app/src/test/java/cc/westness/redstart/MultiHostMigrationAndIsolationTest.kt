package cc.westness.redstart

import android.content.Context
import android.content.Intent
import android.database.sqlite.SQLiteDatabase
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.core.app.RemoteInput
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MultiHostMigrationAndIsolationTest {

    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun migratesLegacySingleHostPrefsAndDeduplicatesAgentSubpathsAtomically() {
        val ctx = RuntimeEnvironment.getApplication()
        val prefs = ctx.getSharedPreferences("multi_host_migration_test_${System.nanoTime()}", Context.MODE_PRIVATE)
        val legacySaved = JSONArray().apply {
            // Same workstation saved twice under different agent subpaths (historical bug)
            put(
                JSONObject().apply {
                    put("name", "Workstation")
                    put("url", "wss://workstation.tail123.ts.net:8444/acp/claude")
                    put("cwd", "/home/dev/redstart")
                    put("token", "tok-workstation")
                },
            )
            put(
                JSONObject().apply {
                    put("name", "Workstation")
                    put("url", "wss://workstation.tail123.ts.net:8444/acp/codex")
                    put("cwd", "/home/dev/other")
                    put("token", "tok-workstation")
                },
            )
            put(
                JSONObject().apply {
                    put("name", "Homelab")
                    put("url", "wss://homelab.tail123.ts.net:8444/acp")
                    put("cwd", "/srv/apps")
                    put("token", "tok-homelab")
                },
            )
        }
        prefs.edit()
            .putString("url", "wss://workstation.tail123.ts.net:8444/acp/claude")
            .putString("host_name", "Workstation")
            .putString("cwd", "/home/dev/redstart")
            .putString("token", "tok-workstation")
            .putString("session_id", "sess-active")
            .putString("session_id_claude", "sess-claude-1")
            .putString("session_id_codex", "sess-codex-2")
            .putString("additional_dirs", "/home/dev/extra")
            .putString("mcp_servers", "docs=http://127.0.0.1:9999/mcp")
            .putString("recent_cwds", "/home/dev/redstart\n/home/dev/other")
            .putStringSet("pinned_session_ids", setOf("sess-pin"))
            .putStringSet("archived_session_ids", setOf("sess-arch"))
            .putString("busy_send_mode", "steer")
            .putString("saved_hosts_json", legacySaved.toString())
            .commit()

        val migrated = HostProfileStore.loadAndMigrate(prefs)
        assertEquals(2, migrated.hosts.size)
        val active = migrated.activeHost
        assertNotNull(active)
        assertEquals("Workstation", active!!.name)
        assertEquals("wss://workstation.tail123.ts.net:8444/acp", active.baseUrl)
        assertEquals("claude", active.lastAgentId)
        assertEquals("sess-active", active.lastSessionId)
        assertEquals(mapOf("claude" to "sess-claude-1", "codex" to "sess-codex-2"), active.lastSessionsByAgent)
        assertEquals("/home/dev/extra", active.additionalDirs)
        assertEquals("docs=http://127.0.0.1:9999/mcp", active.mcpServersRaw)
        assertEquals(setOf("sess-pin"), active.pinnedSessionIds)
        assertEquals(setOf("sess-arch"), active.archivedSessionIds)
        assertEquals("steer", active.busySendMode)
        assertEquals("tok-workstation", active.token)

        val homelab = migrated.hosts.first { it.name == "Homelab" }
        assertEquals("wss://homelab.tail123.ts.net:8444/acp", homelab.baseUrl)
        assertEquals("tok-homelab", homelab.token)

        // Legacy flat keys are removed atomically after migration.
        assertFalse(prefs.contains("url"))
        assertFalse(prefs.contains("token"))
        assertFalse(prefs.contains("session_id_claude"))
        assertFalse(prefs.contains("saved_hosts_json"))
        assertEquals(HostProfileStore.CURRENT_SCHEMA_VERSION, prefs.getInt(HostProfileStore.SCHEMA_VERSION_KEY, 0))

        // Reloading v2 is idempotent and preserves every field.
        val reloaded = HostProfileStore.loadAndMigrate(prefs)
        assertEquals(migrated.activeHostId, reloaded.activeHostId)
        assertEquals(migrated.hosts.size, reloaded.hosts.size)
        assertEquals(active.lastSessionsByAgent, reloaded.activeHost?.lastSessionsByAgent)
    }

    @Test
    fun canonicalHostBaseUrlSeparatesSubpathProxiesAndBlocksCrossSubpathTokenReuse() {
        assertEquals(
            "wss://box.tail123.ts.net/acp",
            ServerUrlResolver.canonicalHostBaseUrl("wss://BOX.tail123.ts.net:443/acp/claude?token=secret#frag"),
        )
        assertEquals(
            "wss://proxy.tail123.ts.net/host-a/acp",
            ServerUrlResolver.canonicalHostBaseUrl("wss://proxy.tail123.ts.net/host-a/acp/codex"),
        )
        assertEquals(
            "wss://proxy.tail123.ts.net/host-b/acp",
            ServerUrlResolver.canonicalHostBaseUrl("wss://proxy.tail123.ts.net/host-b/acp/codex"),
        )
        assertTrue(
            ServerUrlResolver.canReuseTokenFor(
                "wss://proxy.tail123.ts.net/host-a/acp",
                "wss://proxy.tail123.ts.net/host-a/acp/claude",
            ),
        )
        assertFalse(
            ServerUrlResolver.canReuseTokenFor(
                "wss://proxy.tail123.ts.net/host-a/acp",
                "wss://proxy.tail123.ts.net/host-b/acp/claude",
            ),
        )
    }

    @Test
    fun migratesSearchIndexV2ToV3AndIsolatesHosts() {
        val ctx = RuntimeEnvironment.getApplication()
        val dbFile = ctx.getDatabasePath("redstart_search.db")
        dbFile.parentFile?.mkdirs()
        dbFile.delete()

        // Create genuine legacy v2 schema on disk.
        val v2 = SQLiteDatabase.openOrCreateDatabase(dbFile, null)
        v2.version = 2
        v2.execSQL("CREATE VIRTUAL TABLE session_turns USING fts4(session_id, sender, body, tokenize=unicode61)")
        v2.execSQL("CREATE TABLE indexed_sessions (session_id TEXT PRIMARY KEY, indexed_at INTEGER NOT NULL)")
        v2.execSQL("INSERT INTO session_turns (session_id, sender, body) VALUES ('s-legacy', 'Agent', 'legacy workstation needle')")
        v2.execSQL("INSERT INTO indexed_sessions (session_id, indexed_at) VALUES ('s-legacy', 1000)")
        v2.close()

        val index = SessionSearchIndex(ctx, legacyMigrationHostId = "host-a")
        try {
            assertEquals(setOf("s-legacy"), index.getIndexedSessionIds("host-a"))
            assertEquals(emptySet<String>(), index.getIndexedSessionIds("host-b"))
            assertEquals(setOf("s-legacy"), index.search("needle", hostId = "host-a").keys)
            assertTrue(index.search("needle", hostId = "host-b").isEmpty())

            index.indexSessionMessages("s-b", listOf("Agent" to "homelab needle result"), hostId = "host-b")
            assertEquals(setOf("s-legacy"), index.search("needle", hostId = "host-a").keys)
            assertEquals(setOf("s-b"), index.search("needle", hostId = "host-b").keys)

            index.clearHost("host-b")
            assertTrue(index.search("needle", hostId = "host-b").isEmpty())
            assertEquals(setOf("s-legacy"), index.search("needle", hostId = "host-a").keys)
        } finally {
            index.close()
            dbFile.delete()
        }
    }

    @Test
    fun quickReplyAndPermissionReceiverRejectCrossHostDelivery() {
        val ctx = RuntimeEnvironment.getApplication()
        TurnActionBridge.resetForTest(defaultForeground = false)
        try {
            // 1. Quick-Reply HMAC covers hostId so tampering fails verification.
            val intent = NotificationQuickReply.buildQuickReplyIntent(ctx, 42, "sess-1", hostId = "host-a")
            val tampered = Intent(intent).apply {
                data = intent.data!!.buildUpon().clearQuery()
                    .appendQueryParameter("session", "sess-1")
                    .appendQueryParameter("notifId", "42")
                    .appendQueryParameter("host", "host-b")
                    .appendQueryParameter("sig", intent.data!!.getQueryParameter("sig"))
                    .build()
            }
            var received: QuickReplyBroadcast? = null
            TurnActionBridge.onQuickReply = { req -> received = req; true }
            RemoteInput.addResultsToIntent(
                arrayOf(RemoteInput.Builder(NotificationQuickReply.KEY_QUICK_REPLY_TEXT).build()),
                tampered,
                android.os.Bundle().apply { putCharSequence(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, "hello") },
            )
            NotificationQuickReply.handleBroadcast(ctx, tampered)
            assertNull(received)

            // 2. dispatchFromViewModel refuses delivery when activeHostId differs from notification hostId.
            val env = NotificationQuickReply.QuickReplyDispatchEnv(
                appContext = ctx,
                state = RedstartUiState(activeHostId = "host-b", isConnected = true, sessionId = "sess-1"),
                scope = CoroutineScope(Dispatchers.Unconfined),
                sendBackgroundPrompt = { _, _, _ -> },
                sendActiveSessionText = { _, _ -> true },
                onBackgroundDispatched = {},
                onBackgroundError = {},
                onBackgroundFinished = {},
            )
            assertFalse(
                NotificationQuickReply.dispatchFromViewModel(
                    env,
                    QuickReplyBroadcast(sessionId = "sess-1", replyText = "hi", notifId = 42, hostId = "host-a"),
                ),
            )

            // 3. Permission approve broadcast for host-a is ignored when host-b is active.
            var permHandled = false
            TurnActionBridge.registerNotificationHandlers(
                owner = this,
                onCancelTurn = { it() },
                onPermissionDecision = { _, _, settle -> permHandled = true; settle() },
                onQuickReply = null,
                activeHostIdProvider = { "host-b" },
            )
            val permIntent = Intent(ctx, NotificationActionReceiver::class.java).apply {
                action = RedstartNotifications.ACTION_PERMISSION_APPROVE
                putExtra(RedstartNotifications.EXTRA_REQUEST_ID, 7L)
                putExtra(RedstartNotifications.EXTRA_OPTION_ID, "allow_once")
                putExtra(RedstartNotifications.EXTRA_HOST_ID, "host-a")
            }
            NotificationActionReceiver().onReceive(ctx, permIntent)
            assertFalse(permHandled)
        } finally {
            TurnActionBridge.resetForTest(defaultForeground = true)
        }
    }

    @Test
    fun hostSwitchClearsWorkspaceComposerPhoneBridgeAndTriggerParsesHost() {
        val parsed = DeviceCaptureHelpers.parseTriggerUri("redstart://trigger?host=homelab&cwd=/srv&prompt=status")
        assertEquals("homelab", parsed?.host)
        assertEquals("/srv", parsed?.cwd)
        assertEquals("status", parsed?.prompt)

        val dirty = RedstartUiState(
            activeHostId = "host-a",
            hostName = "Workstation",
            url = "wss://workstation.tail123.ts.net:8444/acp",
            composerDraft = "unsent draft",
            workspaceFiles = listOf("a.rs"),
            sessionSearchQuery = "needle",
            searchSnippets = mapOf("s1" to "hit"),
            pendingPhoneUrl = "https://example.com",
            tailnetDiscoveredHosts = listOf(
                TailnetDiscoveredHost("homelab", "homelab.tail123.ts.net", "linux", "https://homelab.tail123.ts.net:8444/", "wss://homelab.tail123.ts.net:8444/acp", true, true, true),
            ),
        )
        val switched = SessionLifecycleReducers.applyConnectStart(
            current = dirty,
            trimmedUrl = "wss://homelab.tail123.ts.net:8444/acp",
            cwd = "/srv",
            token = "tok-b",
            hostName = "Homelab",
            isAutoReconnect = false,
            switchingTarget = true,
            switchingHost = true,
        )
        assertEquals("", switched.composerDraft)
        assertTrue(switched.workspaceFiles.isEmpty())
        assertEquals("", switched.sessionSearchQuery)
        assertTrue(switched.searchSnippets.isEmpty())
        assertNull(switched.pendingPhoneUrl)
        assertTrue(switched.tailnetDiscoveredHosts.isEmpty())
    }

    @Test
    fun hostManagerAndDrawerSwitcherRenderAndSwitchHosts() {
        val hostA = SavedHostProfile(id = "h1", name = "Workstation", baseUrl = "wss://workstation.tail123.ts.net:8444/acp")
        val hostB = SavedHostProfile(id = "h2", name = "Homelab", baseUrl = "wss://homelab.tail123.ts.net:8444/acp")
        val tailnetPeer = TailnetDiscoveredHost(
            hostName = "Laptop",
            dnsName = "laptop.tail123.ts.net",
            os = "macos",
            webUrl = "https://laptop.tail123.ts.net:8444/",
            wsUrl = "wss://laptop.tail123.ts.net:8444/acp",
            authRequired = true,
            agentRunning = true,
            online = true,
        )
        var selectedHost: SavedHostProfile? = null
        var managedOpened = false

        composeRule.setContent {
            MaterialTheme {
                HostManagerContent(
                    activeHostId = hostA.id,
                    isConnected = true,
                    savedHosts = listOf(hostA, hostB),
                    tailnetHosts = listOf(tailnetPeer),
                    tailnetLoading = false,
                    lanHosts = emptyList(),
                    editingHostId = null,
                    onSelectHost = { selectedHost = it },
                    onEditHost = {},
                    onSaveHost = { _, _ -> true },
                    onDeleteHost = {},
                    onSelectLanHost = {},
                    onRefreshTailnet = {},
                    onScanQr = {},
                    onDismiss = { managedOpened = true },
                )
            }
        }

        composeRule.onNodeWithText("Workstation").assertIsDisplayed()
        composeRule.onNodeWithText("Homelab").assertIsDisplayed()
        composeRule.onNodeWithText("Discovered on Tailnet").assertIsDisplayed()
        composeRule.onNodeWithText("Laptop · macos").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Edit Workstation").assertIsDisplayed()

        composeRule.onNodeWithText("Homelab").performClick()
        assertEquals(hostB.id, selectedHost?.id)
        assertTrue(managedOpened)
    }
}
