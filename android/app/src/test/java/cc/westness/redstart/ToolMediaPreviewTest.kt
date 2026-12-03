package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ToolMediaPreviewTest {

    @Test
    fun resolvesParentRelativeArtifactImageFromReadTool() {
        val target = resolveToolMediaTarget(
            title = "File ../../../../../home/brad/.gemini/antigravity-cli/brain/e593614d/logo_concept_a.jpg",
            kind = "read",
            detail = "Showing binary file of type image/jpeg",
            sessionCwd = "/var/home/brad/source/repos/redstart",
        )
        assertNotNull(target)
        assertEquals(
            "/var/home/brad/.gemini/antigravity-cli/brain/e593614d",
            target!!.fetchCwd,
        )
        assertEquals("logo_concept_a.jpg", target.fetchPath)
        assertEquals("logo_concept_a.jpg", target.fileName)
        assertEquals("image/jpeg", target.mimeType)
        assertTrue(target.isRenderableImage)
        assertEquals("JPG", target.badgeLabel)
    }

    @Test
    fun resolvesWorkspaceRelativeImage() {
        val target = resolveToolMediaTarget(
            title = "File assets/icon.png",
            kind = "read",
            detail = "Showing binary file of type image/png",
            sessionCwd = "/var/home/brad/source/repos/redstart",
        )
        assertNotNull(target)
        assertEquals("/var/home/brad/source/repos/redstart", target!!.fetchCwd)
        assertEquals("assets/icon.png", target.fetchPath)
        assertEquals("icon.png", target.fileName)
        assertEquals("image/png", target.mimeType)
        assertTrue(target.isRenderableImage)
        assertEquals("PNG", target.badgeLabel)
    }

    @Test
    fun resolvesAbsolutePathFromDetailKeyValue() {
        val target = resolveToolMediaTarget(
            title = "Run read_file",
            kind = "read",
            detail = "Path: /tmp/screenshot.webp\nShowing binary file of type image/webp",
            sessionCwd = "/var/home/brad/source/repos/redstart",
        )
        assertNotNull(target)
        assertEquals("/tmp", target!!.fetchCwd)
        assertEquals("screenshot.webp", target.fetchPath)
        assertEquals("image/webp", target.mimeType)
        assertTrue(target.isRenderableImage)
        assertEquals("WEBP", target.badgeLabel)
    }

    @Test
    fun doesNotRenderSvgAsRasterImage() {
        val target = resolveToolMediaTarget(
            title = "File assets/logo.svg",
            kind = "read",
            detail = "Showing binary file of type image/svg+xml",
            sessionCwd = "/var/home/brad/source/repos/redstart",
        )
        assertNotNull(target)
        assertEquals("image/svg+xml", target!!.mimeType)
        assertFalse(target.isRenderableImage)
        assertEquals("SVG", target.badgeLabel)
    }

    @Test
    fun resolvesAudioAndPdfMediaTargetsWithoutRasterFlag() {
        val pdf = resolveToolMediaTarget(
            title = "File docs/spec.pdf",
            kind = "read",
            detail = "Showing binary file of type application/pdf",
            sessionCwd = "/repo",
        )
        assertNotNull(pdf)
        assertFalse(pdf!!.isRenderableImage)
        assertEquals("PDF", pdf.badgeLabel)

        val audio = resolveToolMediaTarget(
            title = "File clips/voice.mp3",
            kind = "read",
            detail = "Showing binary file of type audio/mpeg",
            sessionCwd = "/repo",
        )
        assertNotNull(audio)
        assertFalse(audio!!.isRenderableImage)
        assertEquals("MP3", audio.badgeLabel)
    }

    @Test
    fun addsFallbackWhenPathRepeatsRepoDirectoryName() {
        val target = resolveToolMediaTarget(
            title = "File redstart/assets/icon.png",
            kind = "read",
            detail = "Showing binary file of type image/png",
            sessionCwd = "/var/home/brad/source/repos/redstart",
        )
        assertNotNull(target)
        assertEquals("icon.png", target!!.fileName)
        assertTrue(
            target.allCandidates.contains("/var/home/brad/source/repos/redstart" to "assets/icon.png"),
        )
        assertTrue(
            target.allCandidates.contains("/var/home/brad/source/repos" to "redstart/assets/icon.png"),
        )
    }

    @Test
    fun ignoresSourceCodeFiles() {
        val target = resolveToolMediaTarget(
            title = "File crates/redstart-protocol/src/lib.rs",
            kind = "read",
            detail = "1: pub fn hello() {}",
            sessionCwd = "/var/home/brad/source/repos/redstart",
        )
        assertNull(target)
    }
}
