package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WorkspaceDownloaderTest {

    @Test
    fun resolvesWorkspaceFileHrefWithHomeVarHomeNormalizationAndLineFragments() {
        val resolved = resolveWorkspaceFileHref(
            fileHref = "file:///home/brad/source/repos/redstart/android/app/build/outputs/bundle/release/app-release.aab",
            cwd = "/var/home/brad/source/repos/redstart",
        )
        assertNotNull(resolved)
        assertEquals("android/app/build/outputs/bundle/release/app-release.aab", resolved?.path)
        assertTrue(resolved?.isArtifact == true)
        assertTrue(resolved?.isRelative == true)

        val source = resolveWorkspaceFileHref(
            fileHref = "file:///var/home/brad/source/repos/redstart/crates/redstart-server/src/server.rs#L10-L20",
            cwd = "/var/home/brad/source/repos/redstart",
        )
        assertNotNull(source)
        assertEquals("crates/redstart-server/src/server.rs", source?.path)
        assertFalse(source?.isArtifact == true)
        assertTrue(source?.isRelative == true)

        assertNull(resolveWorkspaceFileHref("https://example.com/app.aab", "/var/home/brad/repo"))
    }

    @Test
    fun resolvesMixedCaseFileSchemeAndPreservesPlusSigns() {
        val mixed = resolveWorkspaceFileHref(
            fileHref = "File:///var/home/brad/repo/c++/app-1.0+2.aab#L1",
            cwd = "/home/brad/repo",
        )
        assertNotNull(mixed)
        assertEquals("c++/app-1.0+2.aab", mixed?.path)
        assertTrue(mixed?.isArtifact == true)
        assertTrue(mixed?.isRelative == true)

        val bracketed = resolveWorkspaceFileHref(
            fileHref = "<file:///home/brad/repo/my report (v2).pdf>",
            cwd = "/var/home/brad/repo",
        )
        assertNotNull(bracketed)
        assertEquals("my report (v2).pdf", bracketed?.path)
        assertTrue(bracketed?.isArtifact == true)
        assertTrue(bracketed?.isRelative == true)

        assertNull(resolveWorkspaceFileHref("<file:///home/brad/repo/bad<name>.pdf>", "/home/brad/repo"))
    }

    @Test
    fun extractsAndSanitizesContentDispositionFilenames() {
        assertEquals(
            "app-release.aab",
            extractDispositionFilename("attachment; filename=\"app-release.aab\"", "build/app.aab"),
        )
        assertEquals(
            "fallback.zip",
            extractDispositionFilename(null, "dist/fallback.zip"),
        )
        assertEquals(
            "download.bin",
            sanitizeAndroidFileName("..."),
        )
        assertEquals(
            "badname.apk",
            sanitizeAndroidFileName("bad*?<>|name.apk"),
        )
        val longName = "${"a".repeat(200)}.aab"
        val sanitizedLong = sanitizeAndroidFileName(longName)
        assertTrue(sanitizedLong.length <= 160)
        assertTrue(sanitizedLong.endsWith(".aab"))
    }

    @Test
    fun rejectsPercentEncodedControlAndBidiCharsAndStripsBidiFromFilenames() {
        // SEC-02: percent-encoded Unicode RLO (U+202E) or C0 control chars must be rejected after decode.
        assertNull(
            resolveWorkspaceFileHref(
                fileHref = "file:///home/brad/repo/report_%E2%80%AEfdp.apk",
                cwd = "/home/brad/repo",
            ),
        )
        assertNull(
            resolveWorkspaceFileHref(
                fileHref = "file:///home/brad/repo/report_%0A.apk",
                cwd = "/home/brad/repo",
            ),
        )
        assertNull(
            resolveWorkspaceFileHref(
                fileHref = "file:///home/brad/repo/report_%3Cbad%3E.apk",
                cwd = "/home/brad/repo",
            ),
        )
        assertEquals(
            "report_fdp.apk",
            sanitizeAndroidFileName("report_\u202Efdp.apk"),
        )
        assertEquals(
            "report_fdp.apk",
            extractDispositionFilename("attachment; filename=\"report_\u202Efdp.apk\"", "fallback.bin"),
        )
        assertEquals(
            "report_fdp.apk",
            abbreviateDownloadFileName("report_\u202Efdp.apk"),
        )
    }

    @Test
    fun formatsDownloadSizesCleanly() {
        assertEquals("512 B", formatDownloadSize(512))
        assertEquals("1.5 KB", formatDownloadSize(1536))
        assertEquals("28.0 MB", formatDownloadSize(28L * 1024L * 1024L))
    }

    @Test
    fun resolveReadTimeoutKeepsFullTimeoutOnAndroidOkHttpAndSlicesOnlyOpenJdk() {
        assertFalse(
            WorkspaceDownloader.isOpenJdkConnectionClass("com.android.okhttp.internal.huc.HttpURLConnectionImpl"),
        )
        assertFalse(
            WorkspaceDownloader.isOpenJdkConnectionClass("com.android.okhttp.internal.huc.DelegatingHttpsURLConnection"),
        )
        assertEquals(
            120_000,
            WorkspaceDownloader.resolveReadTimeoutMs("com.android.okhttp.internal.huc.HttpURLConnectionImpl"),
        )
        assertEquals(
            120_000,
            WorkspaceDownloader.resolveReadTimeoutMs("com.android.okhttp.internal.huc.DelegatingHttpsURLConnection"),
        )
        assertTrue(
            WorkspaceDownloader.isOpenJdkConnectionClass("sun.net.www.protocol.http.HttpURLConnection"),
        )
        assertEquals(
            1_500,
            WorkspaceDownloader.resolveReadTimeoutMs("sun.net.www.protocol.http.HttpURLConnection"),
        )
    }
}
