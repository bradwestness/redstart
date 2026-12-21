package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.redstart_core.CoreLspDiagnosticsSnapshot
import uniffi.redstart_core.CoreLspFileDiagnostics
import uniffi.redstart_core.SessionInfo

class LspDiagnosticsTest {
    @Test
    fun byRelativePathNormalizesPathsAndFiltersZeroCountEntries() {
        val snapshot = CoreLspDiagnosticsSnapshot(
            language = "rust",
            serverName = "rust-analyzer",
            available = true,
            totalErrors = 2u,
            totalWarnings = 1u,
            truncated = false,
            files = listOf(
                CoreLspFileDiagnostics(
                    path = "./src\\lib.rs",
                    errors = 2u,
                    warnings = 1u,
                    infos = 0u,
                    hints = 0u,
                ),
                CoreLspFileDiagnostics(
                    path = "src/clean.rs",
                    errors = 0u,
                    warnings = 0u,
                    infos = 1u,
                    hints = 0u,
                ),
            ),
            items = emptyList(),
        )

        val map = WorkspaceDiagnosticsApi.byRelativePath(snapshot)
        assertEquals(1, map.size)
        val libEntry = map["src/lib.rs"]
        assertTrue(libEntry != null)
        assertEquals(2u, libEntry?.errors)
        assertEquals(1u, libEntry?.warnings)
    }

    @Test
    fun byRelativePathReturnsEmptyWhenUnavailableOrNull() {
        assertTrue(WorkspaceDiagnosticsApi.byRelativePath(null).isEmpty())
        val unavailable = CoreLspDiagnosticsSnapshot(
            language = "rust",
            serverName = null,
            available = false,
            totalErrors = 1u,
            totalWarnings = 0u,
            truncated = false,
            files = listOf(
                CoreLspFileDiagnostics("src/lib.rs", 1u, 0u, 0u, 0u),
            ),
            items = emptyList(),
        )
        assertTrue(WorkspaceDiagnosticsApi.byRelativePath(unavailable).isEmpty())
    }

    @Test
    fun sameHostCwdSwitchClearsStaleWorkspaceDiagnosticsAndRollbackRestoresIt() {
        val rustDiag = CoreLspDiagnosticsSnapshot(
            language = "rust",
            serverName = "rust-analyzer",
            available = true,
            totalErrors = 3u,
            totalWarnings = 0u,
            truncated = false,
            files = listOf(CoreLspFileDiagnostics("src/lib.rs", 3u, 0u, 0u, 0u)),
            items = emptyList(),
        )
        val initial = RedstartUiState(
            sessionId = "sess-a",
            cwd = "/repo-rust",
            workspaceDiagnostics = rustDiag,
        )

        // Switching to a different cwd on the same host clears stale diagnostics immediately.
        val switched = SessionHistoryReconciler.withWorkspaceCwd(initial, "/repo-other")
        assertEquals("/repo-other", switched.cwd)
        assertNull(switched.workspaceDiagnostics)

        // Staying in the same cwd preserves existing diagnostics.
        val sameCwd = SessionHistoryReconciler.withWorkspaceCwd(initial, "/repo-rust")
        assertSame(rustDiag, sameCwd.workspaceDiagnostics)

        // Rollback after a failed session switch restores the previous workspace diagnostics.
        val rolledBack = SessionHistoryReconciler.rollbackSessionSelection(switched, initial, "load failed")
        assertEquals("/repo-rust", rolledBack.cwd)
        assertSame(rustDiag, rolledBack.workspaceDiagnostics)

        // Fresh session in a new cwd clears stale diagnostics; same cwd preserves them.
        val freshOther = SessionHistoryReconciler.resetForFreshSession(
            initial,
            sessionId = "sess-b",
            cwd = "/repo-other",
            sessions = listOf(SessionInfo("sess-b", null, "/repo-other")),
        )
        assertNull(freshOther.workspaceDiagnostics)

        val freshSame = SessionHistoryReconciler.resetForFreshSession(
            initial,
            sessionId = "sess-c",
            cwd = "/repo-rust",
            sessions = listOf(SessionInfo("sess-c", null, "/repo-rust")),
        )
        assertSame(rustDiag, freshSame.workspaceDiagnostics)

        // Snapshot whose cwd differs from current clears stale diagnostics too.
        val snap = SessionSnapshotUi(
            sessionId = "sess-a",
            cwd = "/repo-other",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 0L,
            items = emptyList(),
            plan = emptyList(),
            configOptions = emptyList(),
            availableCommands = emptyList(),
            activeTurn = null,
            usage = null,
            catalogRev = 1L,
        )
        val fromSnap = SessionHostApi.applySnapshotToState(initial, snap, emptyList(), emptyList())
        assertEquals("/repo-other", fromSnap.cwd)
        assertNull(fromSnap.workspaceDiagnostics)
    }
}
