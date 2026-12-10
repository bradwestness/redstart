package cc.westness.redstart

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.pm.ProviderInfo
import android.database.Cursor
import android.net.Uri
import android.os.Build
import android.os.ParcelFileDescriptor
import android.provider.MediaStore
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.core.app.ApplicationProvider
import cc.westness.redstart.ui.theme.RedstartTheme
import java.io.BufferedInputStream
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.shadows.ShadowContentResolver

@RunWith(RobolectricTestRunner::class)
class SvgExportHelperTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun buildExportPayloadSetsExpectedFormatBackdropAndDimensions() {
        val webpJson = JSONObject(
            String(
                HostSvgExportClient.buildExportPayload(
                    DiagramExportRequest(
                        kind = "mermaid",
                        source = "flowchart LR\nA-->B",
                        isDark = true,
                        maxWidthDp = 400,
                        format = DiagramExportFormat.WEBP,
                        backdrop = DiagramExportBackdrop.TRANSPARENT,
                    ),
                ),
                Charsets.UTF_8,
            ),
        )
        assertEquals("mermaid", webpJson.getString("kind"))
        assertEquals("dark", webpJson.getString("theme"))
        assertEquals("webp", webpJson.getString("format"))
        assertEquals("transparent", webpJson.getString("background"))
        assertEquals(400, webpJson.getInt("max_width"))
        assertEquals(2, webpJson.getInt("scale"))
        assertEquals(16, webpJson.getInt("padding"))

        // JPG always forces solid theme backdrop even when TRANSPARENT is requested.
        val jpgJson = JSONObject(
            String(
                HostSvgExportClient.buildExportPayload(
                    DiagramExportRequest(
                        kind = "math",
                        source = "x^2",
                        isDark = false,
                        maxWidthDp = null,
                        format = DiagramExportFormat.JPG,
                        backdrop = DiagramExportBackdrop.TRANSPARENT,
                    ),
                ),
                Charsets.UTF_8,
            ),
        )
        assertEquals("light", jpgJson.getString("theme"))
        assertEquals("jpg", jpgJson.getString("format"))
        assertEquals("theme", jpgJson.getString("background"))
        assertTrue(!jpgJson.has("max_width"))
    }

    @Test
    fun storageRoutesRasterToPicturesAndSvgToDownloads() {
        assertEquals("Pictures/Redstart", DiagramExportStorage.destinationLabel(DiagramExportFormat.WEBP))
        assertEquals("Pictures/Redstart", DiagramExportStorage.destinationLabel(DiagramExportFormat.PNG))
        assertEquals("Pictures/Redstart", DiagramExportStorage.destinationLabel(DiagramExportFormat.JPG))
        assertEquals("Downloads/Redstart", DiagramExportStorage.destinationLabel(DiagramExportFormat.SVG))

        assertEquals(
            "redstart-mermaid-1234.webp",
            DiagramExportStorage.buildFileName("mermaid!", DiagramExportFormat.WEBP, 1234L),
        )
        assertEquals(
            "redstart-math-5678.svg",
            DiagramExportStorage.buildFileName("MATH", DiagramExportFormat.SVG, 5678L),
        )
    }

    @Test
    fun exportClientValidatesMimeAuthAndSafeSvgOverHttp() {
        val expectedBytes = byteArrayOf(0x52, 0x49, 0x46, 0x46, 0x10, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50)
        val lastAuth = java.util.concurrent.atomic.AtomicReference<String?>(null)
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val worker = thread(isDaemon = true) {
            while (!server.isClosed) {
                val sock = runCatching { server.accept() }.getOrNull() ?: break
                sock.use { s ->
                    val input = BufferedInputStream(s.getInputStream())
                    val headerBuf = StringBuilder()
                    var prev = 0
                    while (true) {
                        val b = input.read()
                        if (b == -1) break
                        headerBuf.append(b.toChar())
                        val len = headerBuf.length
                        if (len >= 4 && headerBuf.substring(len - 4) == "\r\n\r\n") break
                        prev = b
                    }
                    val headers = headerBuf.toString().lines()
                    var contentLength = 0
                    for (line in headers) {
                        val lower = line.lowercase()
                        if (lower.startsWith("authorization:")) lastAuth.set(line.substringAfter(':').trim())
                        if (lower.startsWith("content-length:")) {
                            contentLength = line.substringAfter(':').trim().toIntOrNull() ?: 0
                        }
                    }
                    val bodyBytes = ByteArray(contentLength)
                    var off = 0
                    while (off < contentLength) {
                        val r = input.read(bodyBytes, off, contentLength - off)
                        if (r <= 0) break
                        off += r
                    }
                    val req = JSONObject(String(bodyBytes, Charsets.UTF_8))
                    val (ct, respBody) = when (req.optString("format")) {
                        "webp" -> "image/webp" to expectedBytes
                        "svg" -> "image/svg+xml; charset=utf-8" to
                            "<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>".toByteArray()
                        else -> "text/plain" to "nope".toByteArray()
                    }
                    val respHeader = "HTTP/1.1 200 OK\r\nContent-Type: $ct\r\nContent-Length: ${respBody.size}\r\nConnection: close\r\n\r\n"
                    val out = s.getOutputStream()
                    out.write(respHeader.toByteArray(Charsets.US_ASCII))
                    out.write(respBody)
                    out.flush()
                    if (prev < 0) return@use
                }
            }
        }
        try {
            val wsUrl = "ws://127.0.0.1:${server.localPort}/acp"
            val got = HostSvgExportClient.exportDiagram(
                wsUrl = wsUrl,
                token = "tok-123",
                request = DiagramExportRequest(
                    kind = "mermaid",
                    source = "flowchart LR\nA-->B",
                    isDark = true,
                    maxWidthDp = 320,
                    format = DiagramExportFormat.WEBP,
                    backdrop = DiagramExportBackdrop.TRANSPARENT,
                ),
            )
            assertArrayEquals(expectedBytes, got)
            assertEquals("Bearer tok-123", lastAuth.get())

            // Wrong Content-Type must be rejected.
            val wrongMime = HostSvgExportClient.exportDiagram(
                wsUrl = wsUrl,
                token = "tok-123",
                request = DiagramExportRequest(
                    kind = "mermaid",
                    source = "flowchart LR\nA-->B",
                    isDark = true,
                    maxWidthDp = 320,
                    format = DiagramExportFormat.PNG,
                    backdrop = DiagramExportBackdrop.TRANSPARENT,
                ),
            )
            assertNull(wrongMime)

            // Unsafe SVG payload must be rejected by isSafeHostSvg.
            val unsafeSvg = HostSvgExportClient.exportDiagram(
                wsUrl = wsUrl,
                token = "tok-123",
                request = DiagramExportRequest(
                    kind = "svg",
                    source = "<svg/>",
                    isDark = true,
                    maxWidthDp = null,
                    format = DiagramExportFormat.SVG,
                    backdrop = DiagramExportBackdrop.TRANSPARENT,
                ),
            )
            assertNull(unsafeSvg)
        } finally {
            runCatching { server.close() }
            worker.join(1000L)
        }
    }

    @Test
    fun exportMenuButtonTogglesBackdropAndDispatchesSelectedFormat() {
        val requests = mutableListOf<Pair<DiagramExportFormat, DiagramExportBackdrop>>()
        composeRule.setContent {
            RedstartTheme {
                DiagramExportMenuButton(
                    kind = "mermaid",
                    mutedColor = Color.Gray,
                    accent = Color(0xFFF05A28),
                    onExport = { fmt, bg ->
                        requests += fmt to bg
                        null
                    },
                )
            }
        }

        // Open compact Material 3 DropdownMenu.
        composeRule.onNodeWithContentDescription("Export diagram").assertIsDisplayed().performClick()
        composeRule.waitForIdle()

        composeRule.onNodeWithText("WebP").assertIsDisplayed()
        composeRule.onNodeWithText("PNG").assertIsDisplayed()
        composeRule.onNodeWithText("JPG").assertIsDisplayed()
        composeRule.onNodeWithText("SVG").assertIsDisplayed()
        composeRule.onNodeWithText("Lossless · Transparent").assertIsDisplayed()

        // Toggle Solid theme backdrop in-place without closing the menu.
        composeRule.onNodeWithText("Solid theme backdrop").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Lossless · Solid backdrop").assertIsDisplayed()

        // Select WebP and verify THEME backdrop was dispatched.
        composeRule.onNodeWithText("WebP").performClick()
        composeRule.waitForIdle()

        assertEquals(listOf(DiagramExportFormat.WEBP to DiagramExportBackdrop.THEME), requests)
    }

    @Test
    fun hostSvgCacheLeaderCancellationRecoversFollowerAndNeverPoisonsInFlight() = runBlocking {
        HostSvgCache.clearForTests()
        val firstFetchStarted = CompletableDeferred<Unit>()
        val firstFetchGate = CompletableDeferred<Unit>()
        val fetchCount = AtomicInteger(0)
        val validSvg = """<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="#f05a28"/></svg>"""
        val provider = HostSvgProvider(hostKey = "test-host") { _, _, _, _ ->
            val attempt = fetchCount.incrementAndGet()
            if (attempt == 1) {
                firstFetchStarted.complete(Unit)
                firstFetchGate.await()
            }
            HostSvgFetchResult(HostSvgFetchStatus.OK, validSvg)
        }

        val leader = launch {
            HostSvgCache.getOrRender(
                key = "cancel-race-key",
                kind = "svg",
                source = validSvg,
                isDark = true,
                density = 1f,
                maxWidthDp = null,
                provider = provider,
            )
        }
        firstFetchStarted.await()

        val follower = async {
            HostSvgCache.getOrRender(
                key = "cancel-race-key",
                kind = "svg",
                source = validSvg,
                isDark = true,
                density = 1f,
                maxWidthDp = null,
                provider = provider,
            )
        }
        // Cancel leader while follower is awaiting the shared deferred.
        leader.cancel()
        leader.join()

        val followerBitmap = follower.await()
        assertNotNull("Active follower must recover and render when leader cancels", followerBitmap)
        assertEquals(0, HostSvgCache.inFlightCount())
        assertTrue("Second fetch must have executed after leader cancellation", fetchCount.get() >= 2)
        HostSvgCache.clearForTests()
    }

    @Test
    fun legacyApi28SaveUsesAppScopedStorageAndUpdatesLabel() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val payload = byteArrayOf(1, 2, 3, 4, 5)
        val msgPng = DiagramExportStorage.saveExportedDiagram(
            context = ctx,
            bytes = payload,
            kind = "mermaid",
            format = DiagramExportFormat.PNG,
            sdkInt = Build.VERSION_CODES.P,
        )
        assertEquals("Saved to App storage/Pictures/Redstart", msgPng)
        val picDir = File(ctx.getExternalFilesDir(android.os.Environment.DIRECTORY_PICTURES) ?: ctx.filesDir, "Redstart")
        val pngFiles = picDir.listFiles { _, name -> name.endsWith(".png") }.orEmpty()
        assertTrue("Expected PNG file saved in app-scoped Pictures/Redstart", pngFiles.isNotEmpty())
        assertArrayEquals(payload, pngFiles.last().readBytes())

        val msgSvg = DiagramExportStorage.saveExportedDiagram(
            context = ctx,
            bytes = "<svg/>".toByteArray(),
            kind = "svg",
            format = DiagramExportFormat.SVG,
            sdkInt = Build.VERSION_CODES.P,
        )
        assertEquals("Saved to App storage/Downloads/Redstart", msgSvg)
    }

    @Test
    fun mediaStorePendingDeletesOrphanedRowWhenUpdateReturnsZeroOrThrows() {
        val appCtx = ApplicationProvider.getApplicationContext<Context>()
        val authority = "cc.westness.redstart.test.mediastore"
        val provider = FakeMediaStoreProvider(appCtx.cacheDir).apply {
            attachInfo(appCtx, ProviderInfo().apply { this.authority = authority })
        }
        ShadowContentResolver.registerProviderInternal(authority, provider)
        val collectionUri = Uri.parse("content://$authority/images")
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, "test.png")
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }

        // Case 1: update() returns 0 -> must delete pending row and return false.
        provider.updateResult = 0
        provider.throwOnUpdate = false
        provider.updateCount.set(0)
        provider.deletedCount.set(0)
        assertFalse(DiagramExportStorage.writeMediaStorePending(appCtx, collectionUri, values, byteArrayOf(9, 8, 7)))
        assertEquals(1, provider.updateCount.get())
        assertEquals(1, provider.deletedCount.get())

        // Case 2: update() throws -> must delete pending row and return false.
        provider.throwOnUpdate = true
        provider.updateCount.set(0)
        provider.deletedCount.set(0)
        assertFalse(DiagramExportStorage.writeMediaStorePending(appCtx, collectionUri, values, byteArrayOf(9, 8, 7)))
        assertEquals(1, provider.updateCount.get())
        assertEquals(1, provider.deletedCount.get())

        // Case 3: update() returns 1 -> succeeds without deleting row.
        provider.throwOnUpdate = false
        provider.updateResult = 1
        provider.updateCount.set(0)
        provider.deletedCount.set(0)
        assertTrue(DiagramExportStorage.writeMediaStorePending(appCtx, collectionUri, values, byteArrayOf(9, 8, 7)))
        assertEquals(1, provider.updateCount.get())
        assertEquals(0, provider.deletedCount.get())
    }

    class FakeMediaStoreProvider(private val dir: File? = null) : ContentProvider() {
        var updateResult: Int = 1
        var throwOnUpdate: Boolean = false
        val updateCount = AtomicInteger(0)
        val deletedCount = AtomicInteger(0)
        private val seq = AtomicInteger(0)

        override fun onCreate(): Boolean = true

        override fun insert(uri: Uri, values: ContentValues?): Uri {
            val id = seq.incrementAndGet()
            return Uri.withAppendedPath(uri, id.toString())
        }

        override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
            val f = File(dir ?: context!!.cacheDir, "fake-ms-${uri.lastPathSegment}.bin")
            return ParcelFileDescriptor.open(
                f,
                ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_READ_WRITE or ParcelFileDescriptor.MODE_TRUNCATE,
            )
        }

        override fun update(
            uri: Uri,
            values: ContentValues?,
            selection: String?,
            selectionArgs: Array<out String>?,
        ): Int {
            updateCount.incrementAndGet()
            if (throwOnUpdate) throw IllegalStateException("simulated MediaProvider error")
            return updateResult
        }

        override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int {
            deletedCount.incrementAndGet()
            return 1
        }

        override fun query(
            uri: Uri,
            projection: Array<out String>?,
            selection: String?,
            selectionArgs: Array<out String>?,
            sortOrder: String?,
        ): Cursor? = null

        override fun getType(uri: Uri): String = "image/png"
    }
}
