package cc.westness.redstart

import org.json.JSONObject
import uniffi.redstart_core.SessionInfo

internal data class CatalogPushDecision(
    val stale: Boolean,
    val shouldRefreshCatalog: Boolean,
    val shouldRefreshFleet: Boolean,
    val shouldSyncActiveTurns: Boolean,
    val shouldRefreshAttention: Boolean,
)

internal data class CatalogSessionDeltaUi(
    val sessionId: String,
    val title: String?,
    val hasTitle: Boolean,
    val cwd: String?,
    val hasCwd: Boolean,
    val updatedAt: Long?,
    val pinned: Boolean?,
    val archived: Boolean?,
    val liveState: String?,
)

/**
 * Tracks strictly monotonic host `catalog_rev` watermarks across `/api/sessions`,
 * `/api/fleet/sessions`, `/open`, `/snapshot`, and `redstart/phone_action`
 * `session_catalog_changed` pushes so stale responses and duplicate/reordered pushes can never
 * overwrite fresher UI state.
 */
internal class CatalogRevTracker(
    private val currentEpoch: (() -> Long)? = null,
) {
    private val lock = Any()
    private var activeEpoch: Long = 0L
    private var appliedCatalogRev: Long = 0L
    private var appliedFleetCatalogRev: Long = 0L
    private var appliedSnapshotRev: Long = 0L
    private var appliedSnapshotSessionId: String? = null
    private var highestPushRev: Long = 0L

    fun currentEpoch(): Long = synchronized(lock) { currentEpoch?.invoke() ?: activeEpoch }

    private fun isEpochCurrentLocked(expectedEpoch: Long?): Boolean {
        if (expectedEpoch == null) return true
        if (expectedEpoch < activeEpoch) return false
        val liveEpoch = currentEpoch?.invoke()
        return liveEpoch == null || expectedEpoch == liveEpoch
    }

    fun reset(newEpoch: Long = 0L) = synchronized(lock) {
        activeEpoch = newEpoch
        appliedCatalogRev = 0L
        appliedFleetCatalogRev = 0L
        appliedSnapshotRev = 0L
        appliedSnapshotSessionId = null
        highestPushRev = 0L
    }

    fun resetFleetRev() = synchronized(lock) {
        appliedFleetCatalogRev = 0L
    }

    fun beginSnapshotSession(sessionId: String?, expectedEpoch: Long? = null): Unit = synchronized(lock) {
        if (!isEpochCurrentLocked(expectedEpoch)) return
        appliedSnapshotSessionId = sessionId
        appliedSnapshotRev = 0L
    }

    fun acceptCatalogRev(incomingRev: Long, expectedEpoch: Long? = null): Boolean = synchronized(lock) {
        if (!isEpochCurrentLocked(expectedEpoch)) return false
        if (!shouldAcceptRev(incomingRev, appliedCatalogRev)) return false
        if (incomingRev > appliedCatalogRev) appliedCatalogRev = incomingRev
        true
    }

    fun acceptFleetRev(incomingRev: Long, expectedEpoch: Long? = null): Boolean = synchronized(lock) {
        if (!isEpochCurrentLocked(expectedEpoch)) return false
        if (!shouldAcceptRev(incomingRev, appliedFleetCatalogRev)) return false
        if (incomingRev > appliedFleetCatalogRev) appliedFleetCatalogRev = incomingRev
        true
    }

    fun acceptSnapshotRev(
        sessionId: String,
        incomingRev: Long,
        expectedEpoch: Long? = null,
    ): Boolean = synchronized(lock) {
        if (!isEpochCurrentLocked(expectedEpoch)) return false
        if (appliedSnapshotSessionId != sessionId) {
            appliedSnapshotSessionId = sessionId
            appliedSnapshotRev = 0L
        }
        if (!shouldAcceptRev(incomingRev, appliedSnapshotRev)) return false
        if (incomingRev > appliedSnapshotRev) appliedSnapshotRev = incomingRev
        true
    }

    fun evaluatePush(
        rev: Long,
        reason: String,
        expectedEpoch: Long? = null,
    ): CatalogPushDecision = synchronized(lock) {
        if (!isEpochCurrentLocked(expectedEpoch) || (rev > 0L && rev <= highestPushRev)) {
            return CatalogPushDecision(
                stale = true,
                shouldRefreshCatalog = false,
                shouldRefreshFleet = false,
                shouldSyncActiveTurns = false,
                shouldRefreshAttention = false,
            )
        }
        if (rev > highestPushRev) highestPushRev = rev
        val isTurnLifecycle = reason in TURN_LIFECYCLE_REASONS
        CatalogPushDecision(
            stale = false,
            shouldRefreshCatalog = rev == 0L || rev > appliedCatalogRev,
            shouldRefreshFleet = rev == 0L || rev > appliedFleetCatalogRev,
            shouldSyncActiveTurns = isTurnLifecycle,
            shouldRefreshAttention = isTurnLifecycle,
        )
    }

    companion object {
        private val TURN_LIFECYCLE_REASONS = setOf("turn_started", "turn_finished", "child_reset")

        fun shouldAcceptRev(incomingRev: Long, appliedRev: Long): Boolean =
            incomingRev <= 0L || incomingRev >= appliedRev

        private fun JSONObject.optCleanString(key: String): String? =
            if (has(key) && !isNull(key)) optString(key).trim().ifEmpty { null } else null

        private fun JSONObject.optNullableLong(key: String): Long? =
            if (has(key) && !isNull(key)) optLong(key, 0L) else null

        private fun JSONObject.optNullableBool(key: String): Boolean? =
            if (has(key) && !isNull(key)) opt(key) as? Boolean else null

        fun parseSessionDelta(rawJson: String?): CatalogSessionDeltaUi? {
            val trimmed = rawJson?.trim().orEmpty()
            val obj = trimmed.takeIf { it.isNotEmpty() }?.let { runCatching { JSONObject(it) }.getOrNull() }
            val sid = obj?.optString("session_id", "")?.trim().orEmpty()
            if (obj == null || sid.isEmpty()) return null
            return CatalogSessionDeltaUi(
                sessionId = sid,
                title = obj.optCleanString("title"),
                hasTitle = obj.has("title"),
                cwd = obj.optCleanString("cwd"),
                hasCwd = obj.has("cwd"),
                updatedAt = obj.optNullableLong("updated_at"),
                pinned = obj.optNullableBool("pinned"),
                archived = obj.optNullableBool("archived"),
                liveState = obj.optCleanString("live_state"),
            )
        }

        fun applyOptimisticDelta(
            cur: RedstartUiState,
            reason: String,
            agentId: String?,
            hostId: String?,
            delta: CatalogSessionDeltaUi,
        ): RedstartUiState {
            if (!hostId.isNullOrBlank()) return cur
            return when (reason) {
                "session_created" -> applySessionCreatedDelta(cur, agentId, delta)
                "meta_updated" -> applyMetaUpdatedDelta(cur, delta)
                else -> cur
            }
        }

        private fun applySessionCreatedDelta(
            cur: RedstartUiState,
            agentId: String?,
            delta: CatalogSessionDeltaUi,
        ): RedstartUiState {
            val matchesAgent = agentId.isNullOrBlank() || agentId.equals(cur.activeAgentId, ignoreCase = true)
            if (!matchesAgent) return cur
            val sid = delta.sessionId
            val nextSessions = if (cur.sessions.any { it.id == sid }) {
                cur.sessions
            } else {
                listOf(SessionInfo(id = sid, title = delta.title, cwd = delta.cwd ?: cur.cwd)) + cur.sessions
            }
            val prevMeta = cur.sessionCatalogMeta[sid] ?: SessionCatalogMetaUi()
            val nextMeta = cur.sessionCatalogMeta + (
                sid to prevMeta.copy(
                    updatedAt = delta.updatedAt ?: prevMeta.updatedAt,
                    liveState = delta.liveState ?: "live_local",
                )
                )
            return cur.copy(sessions = nextSessions, sessionCatalogMeta = nextMeta)
        }

        private fun applyMetaUpdatedDelta(cur: RedstartUiState, delta: CatalogSessionDeltaUi): RedstartUiState {
            val sid = delta.sessionId
            val nextSessions = if (delta.hasTitle || delta.hasCwd) {
                cur.sessions.map { s -> patchSessionRow(s, sid, delta) }
            } else {
                cur.sessions
            }
            return cur.copy(
                sessions = nextSessions,
                pinnedSessionIds = toggleSetMember(cur.pinnedSessionIds, sid, delta.pinned),
                archivedSessionIds = toggleSetMember(cur.archivedSessionIds, sid, delta.archived),
            )
        }

        private fun patchSessionRow(s: SessionInfo, sid: String, delta: CatalogSessionDeltaUi): SessionInfo =
            if (s.id != sid) s else s.copy(
                title = if (delta.hasTitle) delta.title else s.title,
                cwd = if (delta.hasCwd) delta.cwd else s.cwd,
            )

        private fun toggleSetMember(set: Set<String>, id: String, enabled: Boolean?): Set<String> = when (enabled) {
            true -> set + id
            false -> set - id
            null -> set
        }
    }
}
