package cc.westness.redstart

import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.ImageBitmapConfig
import androidx.compose.ui.graphics.colorspace.ColorSpace
import androidx.compose.ui.graphics.colorspace.ColorSpaces
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.redstart_core.CoreRawNotification
import uniffi.redstart_core.CoreVirtualDisplayList
import uniffi.redstart_core.CoreVirtualDisplaySummary
import uniffi.redstart_core.VirtualDisplayEventListener
import uniffi.redstart_core.coreClassifyRawNotification
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

class VirtualDisplayTest {

    private class FakeImageBitmap(val tag: Int) : ImageBitmap {
        override val width: Int = 10
        override val height: Int = 10
        override val config: ImageBitmapConfig = ImageBitmapConfig.Argb8888
        override val colorSpace: ColorSpace = ColorSpaces.Srgb
        override val hasAlpha: Boolean = true
        override fun readPixels(
            buffer: IntArray,
            startX: Int,
            startY: Int,
            width: Int,
            height: Int,
            bufferOffset: Int,
            stride: Int,
        ) = Unit
        override fun prepareToDraw() = Unit
    }

    private class FakeClientHandle(
        val closedCount: AtomicInteger = AtomicInteger(0),
    ) : VirtualDisplayClientHandle {
        override suspend fun connect(displayId: String, maxFps: UByte, quality: UByte) = Unit
        override fun disconnect() = Unit
        override fun close() {
            closedCount.incrementAndGet()
        }
        override fun setControlMode(mode: String): Boolean = true
        override fun sendPointer(action: String, x: Double, y: Double, button: String): Boolean = true
        override fun sendWheel(x: Double, y: Double, deltaX: Double, deltaY: Double): Boolean = true
        override fun sendKey(
            key: String,
            down: Boolean,
            shift: Boolean,
            ctrl: Boolean,
            alt: Boolean,
            meta: Boolean,
        ): Boolean = true
        override fun sendText(text: String): Boolean = true
        override fun navigate(url: String): Boolean = true
        override fun history(direction: String): Boolean = true
    }

    private fun sampleSummary(id: String) = CoreVirtualDisplaySummary(
        id = id,
        backend = "mock-cdp",
        url = "https://example.com",
        title = "Example",
        width = 1280u,
        height = 800u,
        controlMode = "human_control",
        computerUseEnabled = true,
        viewerCount = 1u,
        createdAtMs = 1L,
        lastActivityMs = 2L,
        takeoverReason = null,
    )

    @Test
    fun mapsTouchCoordinatesAndClampsToViewportBounds() {
        val (x, y) = VirtualDisplayMath.mapTouchToViewport(
            touchX = 250f,
            touchY = 200f,
            boxWidth = 500f,
            boxHeight = 400f,
            viewportWidth = 1280,
            viewportHeight = 800,
        )
        assertEquals(640.0, x, 0.01)
        assertEquals(400.0, y, 0.01)

        val (cx, cy) = VirtualDisplayMath.mapTouchToViewport(
            touchX = -50f,
            touchY = 999f,
            boxWidth = 500f,
            boxHeight = 400f,
            viewportWidth = 1280,
            viewportHeight = 800,
        )
        assertEquals(0.0, cx, 0.01)
        assertEquals(800.0, cy, 0.01)
    }

    @Test
    fun controlModeLabelsAreHumanReadable() {
        assertEquals("You are in control", VirtualDisplayMath.controlModeLabel("human_control"))
        assertEquals("Agent controlling", VirtualDisplayMath.controlModeLabel("agent_autonomous"))
        assertEquals("Paused", VirtualDisplayMath.controlModeLabel("paused"))
        assertEquals("Disconnected", VirtualDisplayMath.controlModeLabel(null))
    }

    @Test
    fun normalizeUserUrlAllowsSafeSchemesAndBlocksFileOrJavascript() {
        assertEquals("https://example.com/app", VirtualDisplayMath.normalizeUserUrl("example.com/app"))
        assertEquals("http://127.0.0.1:3000", VirtualDisplayMath.normalizeUserUrl("http://127.0.0.1:3000"))
        assertEquals("about:blank", VirtualDisplayMath.normalizeUserUrl("about:blank"))
        assertEquals(null, VirtualDisplayMath.normalizeUserUrl("file:///etc/passwd"))
        assertEquals(null, VirtualDisplayMath.normalizeUserUrl("javascript:alert(1)"))
        assertEquals(null, VirtualDisplayMath.normalizeUserUrl("chrome://settings"))
    }

    @Test
    fun modalStateOpensAndResetsVirtualBrowserCleanly() {
        val modals = RedstartModalState(initialTab = UnifiedFilterTab.ALL)
        modals.showWorkspaceSheet = true

        modals.openVirtualBrowser("vd-42")
        assertTrue(modals.showVirtualBrowser)
        assertFalse(modals.showWorkspaceSheet)
        assertEquals("vd-42", modals.virtualBrowserDisplayId)
        assertTrue(modals.hasAnyOverlay(drawerOpen = false))

        modals.dismissAllForHandsFreeMode()
        assertFalse(modals.showVirtualBrowser)
        assertEquals(null, modals.virtualBrowserDisplayId)
        assertFalse(modals.hasAnyOverlay(drawerOpen = false))
    }

    @Test
    fun disposeCancelsInflightRefreshAndPreventsPostDisposeClientLeak() {
        val fetchEntered = CountDownLatch(1)
        val fetchRelease = CountDownLatch(1)
        val clientsCreated = AtomicInteger(0)
        val parentScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val bridge = object : VirtualDisplayBridge {
                override fun fetchDisplays(baseWsUrl: String, token: String?): CoreVirtualDisplayList {
                    fetchEntered.countDown()
                    fetchRelease.await(2, TimeUnit.SECONDS)
                    return CoreVirtualDisplayList(
                        computerUseEnabled = true,
                        browserAvailable = true,
                        sessions = listOf(sampleSummary("vd-1")),
                    )
                }

                override fun createDisplay(
                    baseWsUrl: String,
                    token: String?,
                    initialUrl: String,
                ): CoreVirtualDisplaySummary = sampleSummary("vd-1")

                override fun closeDisplay(baseWsUrl: String, token: String?, displayId: String): Boolean = true
                override fun deriveWsUrl(baseWsUrl: String): String = "wss://box.ts.net/ws/vdisplay"
                override fun createClient(
                    wsUrl: String,
                    token: String?,
                    listener: VirtualDisplayEventListener,
                ): VirtualDisplayClientHandle {
                    clientsCreated.incrementAndGet()
                    return FakeClientHandle()
                }
                override fun decodeBitmap(imageBytes: ByteArray): ImageBitmap = FakeImageBitmap(1)
            }

            val controller = VirtualDisplayController(
                baseWsUrl = "wss://box.ts.net/ws",
                token = null,
                parentScope = parentScope,
                bridge = bridge,
            )
            controller.refreshAndAttach()
            assertTrue("fetchDisplays must start", fetchEntered.await(2, TimeUnit.SECONDS))

            // Dispose controller while parentScope stays alive and fetchDisplays is still blocked.
            controller.dispose()
            fetchRelease.countDown()

            // Give any stray work a brief chance to run and verify zero clients were leaked.
            runBlocking {
                kotlinx.coroutines.delay(80)
            }
            assertEquals(0, clientsCreated.get())
        } finally {
            parentScope.cancel()
        }
    }

    @Test
    fun onFrameDecodesSequentiallyWithoutParallelSpikesAndRejectsStaleSeq() {
        val listenerRef = AtomicReference<VirtualDisplayEventListener?>()
        val firstDecodeEntered = CountDownLatch(1)
        val firstDecodeRelease = CountDownLatch(1)
        val inFlight = AtomicInteger(0)
        val peakInFlight = AtomicInteger(0)
        val bitmaps = mapOf(
            10 to FakeImageBitmap(10),
            12 to FakeImageBitmap(12),
            9 to FakeImageBitmap(9),
        )
        val parentScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val bridge = object : VirtualDisplayBridge {
                override fun fetchDisplays(baseWsUrl: String, token: String?): CoreVirtualDisplayList? = null
                override fun createDisplay(
                    baseWsUrl: String,
                    token: String?,
                    initialUrl: String,
                ): CoreVirtualDisplaySummary? = null
                override fun closeDisplay(baseWsUrl: String, token: String?, displayId: String): Boolean = true
                override fun deriveWsUrl(baseWsUrl: String): String = "wss://box.ts.net/ws/vdisplay"
                override fun createClient(
                    wsUrl: String,
                    token: String?,
                    listener: VirtualDisplayEventListener,
                ): VirtualDisplayClientHandle {
                    listenerRef.set(listener)
                    return FakeClientHandle()
                }
                override fun decodeBitmap(imageBytes: ByteArray): ImageBitmap? {
                    val cur = inFlight.incrementAndGet()
                    peakInFlight.accumulateAndGet(cur, Math::max)
                    try {
                        val tag = imageBytes[0].toInt()
                        if (tag == 10) {
                            firstDecodeEntered.countDown()
                            firstDecodeRelease.await(2, TimeUnit.SECONDS)
                        }
                        return bitmaps[tag]
                    } finally {
                        inFlight.decrementAndGet()
                    }
                }
            }

            val controller = VirtualDisplayController(
                baseWsUrl = "wss://box.ts.net/ws",
                token = null,
                parentScope = parentScope,
                bridge = bridge,
            )
            controller.attach("vd-1")
            val listener = listenerRef.get()!!

            // Send seq=10 (blocks in decoder), then burst seq=11 and seq=12 while seq=10 is decoding.
            listener.onFrame(1280u, 800u, 10u, "image/jpeg", byteArrayOf(10))
            assertTrue("seq=10 decode started", firstDecodeEntered.await(2, TimeUnit.SECONDS))
            listener.onFrame(1280u, 800u, 11u, "image/jpeg", byteArrayOf(11))
            listener.onFrame(1280u, 800u, 12u, "image/jpeg", byteArrayOf(12))
            firstDecodeRelease.countDown()

            val deadline = System.currentTimeMillis() + 3000L
            while (controller.uiState.value.frameBitmap !== bitmaps[12] && System.currentTimeMillis() < deadline) {
                Thread.sleep(10)
            }
            assertSame("latest conflated frame seq=12 must render", bitmaps[12], controller.uiState.value.frameBitmap)
            assertEquals("decoder must run strictly sequentially (peak=1)", 1, peakInFlight.get())

            // Delivering a stale out-of-order seq=9 must NOT overwrite seq=12.
            listener.onFrame(1280u, 800u, 9u, "image/jpeg", byteArrayOf(9))
            runBlocking {
                kotlinx.coroutines.delay(80)
            }
            assertSame("stale seq=9 must not overwrite seq=12", bitmaps[12], controller.uiState.value.frameBitmap)
            controller.dispose()
        } finally {
            parentScope.cancel()
        }
    }

    @Test
    fun classifiesTakeoverAndVdisplayChangedEventsAndUpdatesUiState() {
        val takeoverJson = """{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"notify","title":"Virtual Browser Needs You","body":"Solve 2FA (https://example.com)","display_id":"vd-9"}}"""
        val takeover = coreClassifyRawNotification(takeoverJson)
        assertTrue(takeover is CoreRawNotification.VirtualDisplayTakeover)
        val takeoverEv = takeover as CoreRawNotification.VirtualDisplayTakeover
        assertEquals("vd-9", takeoverEv.displayId)

        val stateAfterTakeover = applyVirtualDisplayTakeoverToState(RedstartUiState(), takeoverEv)
        assertEquals("vd-9", stateAfterTakeover.pendingVirtualDisplayTakeover?.displayId)
        assertEquals("Virtual Browser Needs You", stateAfterTakeover.pendingVirtualDisplayTakeover?.title)
        assertEquals("Solve 2FA (https://example.com)", stateAfterTakeover.pendingVirtualDisplayTakeover?.body)
        assertEquals(1L, stateAfterTakeover.vdisplayChangedSeq)
        assertEquals(1, stateAfterTakeover.hapticEventSeq)

        val changedJson = """{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"vdisplay_changed","display":{"id":"vd-9"}}}"""
        val changed = coreClassifyRawNotification(changedJson)
        assertTrue(changed is CoreRawNotification.VirtualDisplayChanged)
        assertEquals("vd-9", (changed as CoreRawNotification.VirtualDisplayChanged).displayId)

        val stateAfterChanged = applyVirtualDisplayChangedToState(stateAfterTakeover)
        assertEquals(2L, stateAfterChanged.vdisplayChangedSeq)
    }

    @Test
    fun refreshSessionsOnChangeAttachesWhenIdleAndPreservesLiveStreamWhenActive() {
        val sessionsRef = AtomicReference<List<CoreVirtualDisplaySummary>>(emptyList())
        val clientsCreated = AtomicInteger(0)
        val listenerRef = AtomicReference<VirtualDisplayEventListener?>()
        val parentScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val bridge = object : VirtualDisplayBridge {
                override fun fetchDisplays(baseWsUrl: String, token: String?): CoreVirtualDisplayList =
                    CoreVirtualDisplayList(
                        computerUseEnabled = true,
                        browserAvailable = true,
                        sessions = sessionsRef.get(),
                    )

                override fun createDisplay(
                    baseWsUrl: String,
                    token: String?,
                    initialUrl: String,
                ): CoreVirtualDisplaySummary = sampleSummary("vd-1")

                override fun closeDisplay(baseWsUrl: String, token: String?, displayId: String): Boolean = true
                override fun deriveWsUrl(baseWsUrl: String): String = "wss://box.ts.net/ws/vdisplay"
                override fun createClient(
                    wsUrl: String,
                    token: String?,
                    listener: VirtualDisplayEventListener,
                ): VirtualDisplayClientHandle {
                    clientsCreated.incrementAndGet()
                    listenerRef.set(listener)
                    return FakeClientHandle()
                }
                override fun decodeBitmap(imageBytes: ByteArray): ImageBitmap = FakeImageBitmap(1)
            }

            val controller = VirtualDisplayController(
                baseWsUrl = "wss://box.ts.net/ws",
                token = null,
                parentScope = parentScope,
                bridge = bridge,
            )

            // Agent launches vd-1 while dialog is open in empty state -> refreshSessionsOnChange attaches.
            sessionsRef.set(listOf(sampleSummary("vd-1")))
            controller.refreshSessionsOnChange()
            val deadline = System.currentTimeMillis() + 3000L
            while (clientsCreated.get() < 1 && System.currentTimeMillis() < deadline) {
                Thread.sleep(10)
            }
            assertEquals(1, clientsCreated.get())
            listenerRef.get()!!.onConnected("ab:cd", sampleSummary("vd-1"))

            // Second display appears while vd-1 is actively streaming -> sessions update without reconnecting.
            sessionsRef.set(listOf(sampleSummary("vd-1"), sampleSummary("vd-2")))
            controller.refreshSessionsOnChange()
            val deadline2 = System.currentTimeMillis() + 3000L
            while (controller.uiState.value.sessions.size != 2 && System.currentTimeMillis() < deadline2) {
                Thread.sleep(10)
            }
            assertEquals(2, controller.uiState.value.sessions.size)
            assertEquals("live stream must not be torn down when active display still exists", 1, clientsCreated.get())

            controller.dispose()
        } finally {
            parentScope.cancel()
        }
    }
}
