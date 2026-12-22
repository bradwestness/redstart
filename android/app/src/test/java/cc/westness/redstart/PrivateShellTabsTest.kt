package cc.westness.redstart

import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.redstart_core.CorePtyHandoffToken
import uniffi.redstart_core.CorePtyTabSummary
import uniffi.redstart_core.CoreRawNotification
import uniffi.redstart_core.PtyScreenSnapshot
import uniffi.redstart_core.coreClassifyRawNotification

class PrivateShellTabsTest {
    private class FakePtyClientHandle(
        val initialCols: UShort,
        val initialRows: UShort,
        private val onConnect: (String?, String?) -> Unit,
    ) : PrivateShellClientHandle {
        val resizedTo: MutableList<Pair<UShort, UShort>> = Collections.synchronizedList(mutableListOf())
        val detached = AtomicBoolean(false)
        val disconnected = AtomicBoolean(false)
        val closed = AtomicBoolean(false)

        override suspend fun connectTab(
            label: String?,
            persistent: Boolean,
            resumeSessionId: String?,
            resumeToken: String?,
        ) {
            onConnect(resumeSessionId, resumeToken)
        }

        override fun sendTextNow(text: String, ctrlArmed: Boolean): Boolean {
            check(!closed.get()) { "RedstartPtyClient object has already been destroyed" }
            return true
        }

        override fun sendBytesNow(bytes: ByteArray): Boolean {
            check(!closed.get()) { "RedstartPtyClient object has already been destroyed" }
            return true
        }

        override fun updateSizeNow(cols: UShort, rows: UShort) {
            check(!closed.get()) { "RedstartPtyClient object has already been destroyed" }
            resizedTo.add(cols to rows)
        }

        override fun setScrollback(offset: UInt): PtyScreenSnapshot = error("unused")
        override fun reconnectNow() = Unit
        override fun detach() {
            detached.set(true)
        }

        override fun disconnect() {
            disconnected.set(true)
        }

        override fun close() {
            closed.set(true)
        }
    }

    private fun sampleTab(
        id: String,
        label: String,
        status: String? = null,
        detail: String? = null,
    ): CorePtyTabSummary = CorePtyTabSummary(
        sessionId = id,
        label = label,
        shell = "zsh",
        cwd = "/repo",
        attached = true,
        persistent = true,
        foregroundProcess = null,
        programStatus = status,
        statusDetail = detail,
        createdAtMs = 1000uL,
        lastActivityMs = 2000uL,
    )

    @Test
    fun `ptyProgramStatusNeedsAttention flags needs_input and error only`() {
        assertTrue(ptyProgramStatusNeedsAttention("needs_input"))
        assertTrue(ptyProgramStatusNeedsAttention("needs-input"))
        assertTrue(ptyProgramStatusNeedsAttention("error"))
        assertFalse(ptyProgramStatusNeedsAttention("working"))
        assertFalse(ptyProgramStatusNeedsAttention("idle"))
        assertFalse(ptyProgramStatusNeedsAttention("done"))
        assertFalse(ptyProgramStatusNeedsAttention(null))
    }

    @Test
    fun `formatProgramStatusLabel formats canonical statuses and details`() {
        assertEquals("Working", formatProgramStatusLabel("working", null))
        assertEquals(
            "Needs input · Approve deploy",
            formatProgramStatusLabel("needs_input", "  Approve deploy  "),
        )
        assertEquals("Done · 42 passed", formatProgramStatusLabel("done", "42 passed"))
        assertEquals("Error · exit 1", formatProgramStatusLabel("error", "exit 1"))
        assertNull(formatProgramStatusLabel("unknown", "ignored"))
        assertNull(formatProgramStatusLabel(null, "ignored"))
    }

    @Test
    fun `applyProgramStatusToTabs updates matching tab and attention aggregation`() {
        val initial = listOf(
            sampleTab("t1", "Build", "working", "cargo check"),
            sampleTab("t2", "Logs", "idle", null),
        )
        assertFalse(anyPtyTabNeedsAttention(initial))

        val updated = applyProgramStatusToTabs(initial, "t1", "needs_input", "Enter Y/n")
        assertTrue(anyPtyTabNeedsAttention(updated))
        assertEquals("needs_input", updated[0].programStatus)
        assertEquals("Enter Y/n", updated[0].statusDetail)
        assertEquals("idle", updated[1].programStatus)
    }

    @Test
    fun `selectPreferredPtyTab preserves active session or falls back to first`() {
        val tabs = listOf(sampleTab("t1", "One"), sampleTab("t2", "Two"))
        assertEquals("t2", selectPreferredPtyTab(tabs, "t2")?.sessionId)
        assertEquals("t1", selectPreferredPtyTab(tabs, "missing")?.sessionId)
        assertNull(selectPreferredPtyTab(emptyList(), "t1"))
    }

    @Test
    fun `connectOrAttachInitialTab preserves measured resize recorded during tab fetch`() {
        val fetchStarted = CountDownLatch(1)
        val releaseFetch = CountDownLatch(1)
        val connected = CountDownLatch(1)
        val created = Collections.synchronizedList(mutableListOf<FakePtyClientHandle>())
        val connectedSessions = Collections.synchronizedList(mutableListOf<String?>())
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val gateway = object : PrivateShellTabsGateway {
                override fun fetchTabs(wsUrl: String, token: String?): List<CorePtyTabSummary> {
                    fetchStarted.countDown()
                    assertTrue(releaseFetch.await(3, TimeUnit.SECONDS))
                    return listOf(sampleTab("tab-1", "Build"))
                }

                override fun requestHandoff(wsUrl: String, token: String?, sessionId: String): CorePtyHandoffToken =
                    CorePtyHandoffToken(sessionId, "tok-1", "Build", "zsh", "/repo", true)

                override fun renameTab(wsUrl: String, token: String?, sessionId: String, rawLabel: String) = null
                override fun closeTab(wsUrl: String, token: String?, sessionId: String) = true
            }
            val controller = PrivateShellController(
                baseWsUrl = "wss://host.ts.net/ws",
                token = "tok",
                initialCwd = "/repo",
                scope = scope,
                tabsGateway = gateway,
                ioDispatcher = Dispatchers.IO,
                mainDispatcher = Dispatchers.Unconfined,
                resolvePtyWsUrl = { "wss://host.ts.net/ws/pty" },
                isSecurePtyUrl = { true },
                clientFactory = { _, _, cols, rows, _, _ ->
                    FakePtyClientHandle(cols, rows) { sid, _ ->
                        connectedSessions.add(sid)
                        connected.countDown()
                    }.also { created.add(it) }
                },
            )
            controller.connectOrAttachInitialTab()
            assertTrue(fetchStarted.await(3, TimeUnit.SECONDS))
            // Simulate PrivateShellGrid measuring a narrow phone viewport before HTTP returns.
            controller.resize(44u, 28u)
            releaseFetch.countDown()

            assertTrue(connected.await(3, TimeUnit.SECONDS))
            assertEquals(1, created.size)
            assertEquals(44u.toUShort(), created[0].initialCols)
            assertEquals(28u.toUShort(), created[0].initialRows)
            assertEquals(listOf("tab-1"), connectedSessions)
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun `switchToTab superseded by detachAndKeepRunning never opens zombie connection`() {
        val handoffStarted = CountDownLatch(1)
        val releaseHandoff = CountDownLatch(1)
        val handoffReturned = CountDownLatch(1)
        val clientConstructed = AtomicInteger(0)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val gateway = object : PrivateShellTabsGateway {
                override fun fetchTabs(wsUrl: String, token: String?) = listOf(sampleTab("tabB", "B"))
                override fun requestHandoff(wsUrl: String, token: String?, sessionId: String): CorePtyHandoffToken {
                    handoffStarted.countDown()
                    assertTrue(releaseHandoff.await(3, TimeUnit.SECONDS))
                    handoffReturned.countDown()
                    return CorePtyHandoffToken(sessionId, "tokB", "B", "zsh", "/repo", true)
                }

                override fun renameTab(wsUrl: String, token: String?, sessionId: String, rawLabel: String) = null
                override fun closeTab(wsUrl: String, token: String?, sessionId: String) = true
            }
            val controller = PrivateShellController(
                baseWsUrl = "wss://host.ts.net/ws",
                token = "tok",
                initialCwd = "/repo",
                scope = scope,
                tabsGateway = gateway,
                ioDispatcher = Dispatchers.IO,
                mainDispatcher = Dispatchers.Unconfined,
                resolvePtyWsUrl = { "wss://host.ts.net/ws/pty" },
                isSecurePtyUrl = { true },
                clientFactory = { _, _, cols, rows, _, _ ->
                    clientConstructed.incrementAndGet()
                    FakePtyClientHandle(cols, rows) { _, _ -> }
                },
            )
            controller.switchToTab("tabB")
            assertTrue(handoffStarted.await(3, TimeUnit.SECONDS))
            // User dismisses/hides Private Shell before handoff HTTP completes.
            controller.detachAndKeepRunning()
            releaseHandoff.countDown()
            assertTrue(handoffReturned.await(3, TimeUnit.SECONDS))
            // Trigger a synchronous barrier via a fresh detach and confirm no zombie client was built.
            controller.detachAndKeepRunning()
            assertEquals(0, clientConstructed.get())
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun `closeActiveTabOrDismiss superseded by createNewTab never dismisses or kills new tab`() {
        val closeStarted = CountDownLatch(1)
        val releaseClose = CountDownLatch(1)
        val newTabConnected = CountDownLatch(1)
        val dismissed = AtomicInteger(0)
        val connectedSids = Collections.synchronizedList(mutableListOf<String?>())
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val gateway = object : PrivateShellTabsGateway {
                override fun fetchTabs(wsUrl: String, token: String?) = emptyList<CorePtyTabSummary>()
                override fun requestHandoff(wsUrl: String, token: String?, sessionId: String) = null
                override fun renameTab(wsUrl: String, token: String?, sessionId: String, rawLabel: String) = null
                override fun closeTab(wsUrl: String, token: String?, sessionId: String): Boolean {
                    closeStarted.countDown()
                    assertTrue(releaseClose.await(3, TimeUnit.SECONDS))
                    return true
                }
            }
            val controller = PrivateShellController(
                baseWsUrl = "wss://host.ts.net/ws",
                token = "tok",
                initialCwd = "/repo",
                scope = scope,
                tabsGateway = gateway,
                ioDispatcher = Dispatchers.IO,
                mainDispatcher = Dispatchers.Unconfined,
                resolvePtyWsUrl = { "wss://host.ts.net/ws/pty" },
                isSecurePtyUrl = { true },
                clientFactory = { _, _, cols, rows, _, listener ->
                    FakePtyClientHandle(cols, rows) { sid, _ ->
                        connectedSids.add(sid)
                        if (sid == null) {
                            listener.onTabAttached("new-tab", "zsh", true)
                            newTabConnected.countDown()
                        }
                    }
                },
            )
            // Seed an active tab id via initial listener attachment, then start closing it.
            controller.createNewTab()
            assertTrue(newTabConnected.await(3, TimeUnit.SECONDS))
            assertEquals("new-tab", controller.uiState.value.activeSessionId)

            controller.closeActiveTabOrDismiss { dismissed.incrementAndGet() }
            assertTrue(closeStarted.await(3, TimeUnit.SECONDS))
            // User clicks + New while closeTab is still awaiting HTTP.
            controller.createNewTab()
            releaseClose.countDown()

            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3)
            while (System.nanoTime() < deadline && connectedSids.size < 2) {
                Thread.yield()
            }
            assertEquals(2, connectedSids.size)
            assertEquals(0, dismissed.get())
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun `closed handle races in sendTypedText sendBytes resize and connectForEpoch never throw`() {
        val connected = CountDownLatch(1)
        val created = Collections.synchronizedList(mutableListOf<FakePtyClientHandle>())
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val gateway = object : PrivateShellTabsGateway {
                override fun fetchTabs(wsUrl: String, token: String?) = emptyList<CorePtyTabSummary>()
                override fun requestHandoff(wsUrl: String, token: String?, sessionId: String) = null
                override fun renameTab(wsUrl: String, token: String?, sessionId: String, rawLabel: String) = null
                override fun closeTab(wsUrl: String, token: String?, sessionId: String) = true
            }
            val controller = PrivateShellController(
                baseWsUrl = "wss://host.ts.net/ws",
                token = "tok",
                initialCwd = "/repo",
                scope = scope,
                tabsGateway = gateway,
                ioDispatcher = Dispatchers.IO,
                mainDispatcher = Dispatchers.Unconfined,
                resolvePtyWsUrl = { "wss://host.ts.net/ws/pty" },
                isSecurePtyUrl = { true },
                clientFactory = { _, _, cols, rows, _, listener ->
                    FakePtyClientHandle(cols, rows) { _, _ ->
                        listener.onConnected("zsh", "/repo", "FP")
                        connected.countDown()
                    }.also { created.add(it) }
                },
            )
            controller.createNewTab()
            assertTrue(connected.await(3, TimeUnit.SECONDS))
            assertEquals(1, created.size)
            controller.toggleCtrl()
            assertTrue(controller.uiState.value.ctrlArmed)

            // Simulate UniFFI handle destroyed concurrently before controller field clears.
            created[0].close()
            controller.sendTypedText("c")
            assertTrue(controller.uiState.value.ctrlArmed)
            assertFalse(controller.sendBytes(byteArrayOf(0x03)))
            controller.resize(90u, 30u)
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun `connectOrAttachInitialTab honors preferredSessionId deep link`() {
        val connected = CountDownLatch(1)
        val connectedSessions = Collections.synchronizedList(mutableListOf<String?>())
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val gateway = object : PrivateShellTabsGateway {
                override fun fetchTabs(wsUrl: String, token: String?) = listOf(
                    sampleTab("tab-1", "One"),
                    sampleTab("tab-2", "Needs Input", "needs_input", "sudo password"),
                )

                override fun requestHandoff(wsUrl: String, token: String?, sessionId: String) =
                    CorePtyHandoffToken(sessionId, "tok-$sessionId", "Tab", "zsh", "/repo", true)

                override fun renameTab(wsUrl: String, token: String?, sessionId: String, rawLabel: String) = null
                override fun closeTab(wsUrl: String, token: String?, sessionId: String) = true
            }
            val controller = PrivateShellController(
                baseWsUrl = "wss://host.ts.net/ws",
                token = "tok",
                initialCwd = "/repo",
                scope = scope,
                tabsGateway = gateway,
                ioDispatcher = Dispatchers.IO,
                mainDispatcher = Dispatchers.Unconfined,
                resolvePtyWsUrl = { "wss://host.ts.net/ws/pty" },
                isSecurePtyUrl = { true },
                clientFactory = { _, _, cols, rows, _, _ ->
                    FakePtyClientHandle(cols, rows) { sid, _ ->
                        connectedSessions.add(sid)
                        connected.countDown()
                    }
                },
            )
            controller.connectOrAttachInitialTab(preferredSessionId = "tab-2")
            assertTrue(connected.await(3, TimeUnit.SECONDS))
            assertEquals(listOf("tab-2"), connectedSessions)
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun `pty_tabs_changed notification updates Android attention banner and live sync seq`() {
        val raw = """
            {"jsonrpc":"2.0","method":"redstart/phone_action","params":{
                "action":"pty_tabs_changed",
                "session_id":"tab-2",
                "reason":"status",
                "status":"needs_input",
                "detail":"Approve deploy",
                "label":"Deploy",
                "needs_attention":true
            }}
        """.trimIndent()
        val classified = coreClassifyRawNotification(raw)
        assertTrue(classified is CoreRawNotification.PtyTabsChanged)
        val ev = classified as CoreRawNotification.PtyTabsChanged
        assertEquals("tab-2", ev.sessionId)
        assertTrue(ev.needsAttention)

        val state1 = applyPtyTabsChangedToState(RedstartUiState(), ev)
        assertEquals(1L, state1.ptyTabsChangedSeq)
        assertEquals(setOf("tab-2"), state1.ptyTabsAttentionIds)
        val pending = checkNotNull(state1.pendingPtyAttention)
        assertEquals("Private Shell needs input: Deploy", formatPtyAttentionTitle(pending))
        assertEquals("Approve deploy", formatPtyAttentionSubtitle(pending))

        // Clearing via attached/status-working removes attention and bumps seq for live tab refresh.
        val cleared = applyPtyTabsChangedToState(
            state1,
            CoreRawNotification.PtyTabsChanged(
                sessionId = "tab-2",
                reason = "attached",
                status = null,
                detail = null,
                label = null,
                needsAttention = false,
            ),
        )
        assertEquals(2L, cleared.ptyTabsChangedSeq)
        assertTrue(cleared.ptyTabsAttentionIds.isEmpty())
        assertNull(cleared.pendingPtyAttention)

        // Syncing from fetched tabs reconciles attention IDs.
        val synced = syncPtyAttentionIdsFromTabs(
            cleared,
            listOf(sampleTab("tab-1", "Build", "working"), sampleTab("tab-3", "Deploy", "error", "exit 1")),
        )
        assertEquals(setOf("tab-3"), synced.ptyTabsAttentionIds)

        // Modal state stores and clears deep-link sessionId.
        val modals = RedstartModalState(UnifiedFilterTab.RECENT)
        modals.openPrivateShell(cwd = "/repo", sessionId = "tab-3")
        assertTrue(modals.showPrivateShell)
        assertEquals("tab-3", modals.privateShellSessionId)
        modals.resetForHostSwitch(UnifiedFilterTab.RECENT)
        assertFalse(modals.showPrivateShell)
        assertNull(modals.privateShellSessionId)
    }
}
