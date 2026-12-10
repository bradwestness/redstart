package cc.westness.redstart

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import cc.westness.redstart.ui.theme.RedstartTheme
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class WorkspaceMediaTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun resolvesFileRelativeAndAbsoluteWorkspaceMediaAndRejectsUnsafeUrls() {
        val cwd = "/var/home/dev/repo"

        val relImg = resolveMarkdownWorkspaceMedia("./screenshots/demo.png", cwd)
        assertNotNull(relImg)
        assertEquals(WorkspaceMediaKind.IMAGE, relImg!!.kind)
        assertEquals(cwd, relImg.fetchCwd)
        assertEquals("screenshots/demo.png", relImg.fetchPath)
        assertEquals("PNG", relImg.badgeLabel)

        val fileAudio = resolveMarkdownWorkspaceMedia("file:///home/dev/repo/audio/clip%201.mp3", cwd)
        assertNotNull(fileAudio)
        assertEquals(WorkspaceMediaKind.AUDIO, fileAudio!!.kind)
        assertEquals(cwd, fileAudio.fetchCwd)
        assertEquals("audio/clip 1.mp3", fileAudio.fetchPath)

        val absVideo = resolveMarkdownWorkspaceMedia("/var/home/dev/repo/out/demo.mp4", cwd)
        assertNotNull(absVideo)
        assertEquals(WorkspaceMediaKind.VIDEO, absVideo!!.kind)
        assertEquals("out/demo.mp4", absVideo.fetchPath)

        val svg = resolveMarkdownWorkspaceMedia("<assets/arch.svg>", cwd)
        assertNotNull(svg)
        assertEquals(WorkspaceMediaKind.SVG, svg!!.kind)
        assertEquals("assets/arch.svg", svg.fetchPath)

        val spaced = resolveMarkdownWorkspaceMedia("<screenshots/my demo (1).png>", cwd)
        assertNotNull(spaced)
        assertEquals("screenshots/my demo (1).png", spaced!!.fetchPath)
        assertNull(resolveMarkdownWorkspaceMedia("screenshots/my demo.png", cwd))

        assertNull(resolveMarkdownWorkspaceMedia("https://example.com/a.png", cwd))
        assertNull(resolveMarkdownWorkspaceMedia("data:image/png;base64,AAAA", cwd))
        assertNull(resolveMarkdownWorkspaceMedia("javascript:alert(1).png", cwd))
        assertNull(resolveMarkdownWorkspaceMedia("../outside.png", cwd))
        assertNull(resolveMarkdownWorkspaceMedia("./README.md", cwd))
    }

    @Test
    fun hostCacheKeyIsolatesBitmapsAcrossHostsWithIdenticalCwd() {
        val target = resolveMarkdownWorkspaceMedia("./screenshots/demo.png", "/home/dev/app")!!
        val keyA = target.hostCacheKey("wss://host-a.ts.net/acp")
        val keyB = target.hostCacheKey("wss://host-b.ts.net/acp")
        assertTrue(keyA != keyB)
    }

    @Test
    fun streamingMediaPlayerSuppressesCallbacksWhenDisposed() {
        var active = false
        var preparedCalled = false
        var errorCalled = false
        val mp = createStreamingMediaPlayer(
            isActive = { active },
            onPrepared = { preparedCalled = true },
            onCompleted = {},
            onError = { errorCalled = true },
        )
        assertNotNull(mp)
        assertTrue(!preparedCalled && !errorCalled)
        runCatching { mp.release() }
    }

    @Test
    fun buildsAuthenticatedWorkspaceRawUrlsAndFormatsDurationMillis() {
        val urls = buildWorkspaceRawMediaUrls("ws://127.0.0.1:9123/acp", "/repo", "a/icon.svg", sanitizeSvg = true)
        assertTrue(urls.any { it.contains("/workspace/raw?cwd=%2Frepo&path=a%2Ficon.svg&sanitize=1") })
        assertEquals("0:00", formatMediaMillis(-5))
        assertEquals("1:05", formatMediaMillis(65_000))
    }

    @Test
    fun fetchesSanitizedSvgFromWorkspaceRawWithAuthHeader() {
        val seenLine = AtomicReference("")
        val seenAuth = AtomicReference("")
        val server = ServerSocket(0, 5, InetAddress.getByName("127.0.0.1"))
        val worker = thread(isDaemon = true) {
            val sock = runCatching { server.accept() }.getOrNull() ?: return@thread
            sock.use { s ->
                val reader = BufferedReader(InputStreamReader(s.getInputStream()))
                seenLine.set(reader.readLine().orEmpty())
                while (true) {
                    val line = reader.readLine() ?: break
                    if (line.isEmpty()) break
                    if (line.startsWith("Authorization:", ignoreCase = true)) {
                        seenAuth.set(line.substringAfter(':').trim())
                    }
                }
                val svg = """<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 80 40"><rect width="80" height="40" fill="#f05a28"/></svg>"""
                val bytes = svg.toByteArray(Charsets.UTF_8)
                val resp = "HTTP/1.1 200 OK\r\nContent-Type: image/svg+xml; charset=utf-8\r\nContent-Length: ${bytes.size}\r\nConnection: close\r\n\r\n"
                s.getOutputStream().write(resp.toByteArray(Charsets.UTF_8))
                s.getOutputStream().write(bytes)
                s.getOutputStream().flush()
            }
        }
        try {
            val bmp = fetchWorkspaceSanitizedSvgBitmap(
                wsUrl = "ws://127.0.0.1:${server.localPort}/ws",
                token = "svg-secret",
                cwd = "/repo",
                path = "assets/icon.svg",
            )
            assertNotNull(bmp)
            assertTrue(seenLine.get().contains("sanitize=1"))
            assertEquals("Bearer svg-secret", seenAuth.get())
        } finally {
            server.close()
            worker.join(2_000)
        }
    }

    @Test
    fun markdownWorkspaceMediaRendersAudioAndVideoCardsAndRoutesDownloads() {
        val downloads = mutableListOf<Pair<String, String?>>()
        val mediaCtx = WorkspaceMediaContext(
            wsUrl = "ws://127.0.0.1:9123/acp",
            token = "tok",
            cwd = "/repo",
            onDownload = { p, c -> downloads.add(p to c) },
        )

        composeRule.setContent {
            RedstartTheme {
                CompositionLocalProvider(LocalWorkspaceMediaContext provides mediaCtx) {
                    MarkdownText(
                        markdown = """
                            ![Build Walkthrough](./clips/demo.mp4)

                            ![Voice Summary](file:///repo/audio/summary.mp3)
                        """.trimIndent(),
                    )
                }
            }
        }

        composeRule.onNodeWithText("Build Walkthrough").assertIsDisplayed()
        composeRule.onNodeWithText("Voice Summary").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Download demo.mp4").performClick()
        composeRule.onNodeWithContentDescription("Download summary.mp3").performClick()

        assertEquals(
            listOf("clips/demo.mp4" to "/repo", "audio/summary.mp3" to "/repo"),
            downloads,
        )
    }

    @Test
    fun markdownInlineAngleBracketLinksWithSpacesAndParensParseCleanly() {
        val clickedFiles = mutableListOf<String>()
        val rendered = renderInlineMarkdown(
            text = "See [Report](<file:///home/user/repo/my report (v2).pdf>) and " +
                "[Rust](<https://en.wikipedia.org/wiki/Rust_(programming_language)>).",
            codeBg = Color.DarkGray,
            primaryColor = Color.Blue,
            onWorkspaceFile = { clickedFiles.add(it) },
        )
        assertEquals("See Report and Rust.", rendered.text)
        val links = rendered.getLinkAnnotations(0, rendered.length)
        assertEquals(2, links.size)
        val fileLink = links[0].item as LinkAnnotation.Clickable
        fileLink.linkInteractionListener?.onClick(fileLink)
        assertEquals(listOf("file:///home/user/repo/my report (v2).pdf"), clickedFiles)
        val webLink = links[1].item as LinkAnnotation.Url
        assertEquals("https://en.wikipedia.org/wiki/Rust_(programming_language)", webLink.url)
    }

    @Test
    fun markdownRendersWorkspaceMediaCardsInsideTablesTaskListsAndCallouts() {
        val downloads = mutableListOf<Pair<String, String?>>()
        val mediaCtx = WorkspaceMediaContext(
            wsUrl = "ws://127.0.0.1:9123/acp",
            token = "tok",
            cwd = "/repo",
            onDownload = { p, c -> downloads.add(p to c) },
        )

        composeRule.setContent {
            RedstartTheme {
                CompositionLocalProvider(LocalWorkspaceMediaContext provides mediaCtx) {
                    Column(modifier = Modifier.verticalScroll(rememberScrollState())) {
                        MarkdownText(
                            markdown = """
                                | Screen | Preview |
                                | --- | --- |
                                | Home | ![Home Shot](shots/home.png) |

                                - [x] Verified ![Demo Clip](clips/demo.mp4)

                                > [!NOTE]
                                > Latest chart: ![Chart SVG](plots/chart.svg)
                            """.trimIndent(),
                        )
                    }
                }
            }
        }

        composeRule.onNodeWithText("Home Shot").performScrollTo().assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Download home.png").performScrollTo().performClick()
        composeRule.onNodeWithText("Demo Clip").performScrollTo().assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Download demo.mp4").performScrollTo().performClick()
        composeRule.onNodeWithText("Chart SVG").performScrollTo().assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Download chart.svg").performScrollTo().performClick()

        assertEquals(
            listOf(
                "shots/home.png" to "/repo",
                "clips/demo.mp4" to "/repo",
                "plots/chart.svg" to "/repo",
            ),
            downloads,
        )
    }
}
