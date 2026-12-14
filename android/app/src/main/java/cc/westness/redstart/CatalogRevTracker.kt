package cc.westness.redstart

import uniffi.redstart_core.ClientCoreActor
import uniffi.redstart_core.SessionInfo
import uniffi.redstart_core.coreParseCatalogSessionDelta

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
 * Thin UniFFI facade over [ClientCoreActor]'s single-writer monotonic `catalog_rev` watermark
 * state machine and `serde_json` delta parser.
 */
internal class CatalogRevTracker(
    private val currentEpoch: (() -> Long)? = null,
    private val actor: ClientCoreActor = ClientCoreActor(),
) {
    private fun liveEpoch(): Long? = currentEpoch?.invoke()

    fun currentEpoch(): Long = liveEpoch() ?: actor.catalogActiveEpoch()

    fun reset(newEpoch: Long = 0L) = actor.catalogReset(newEpoch)

    fun resetFleetRev() = actor.catalogResetFleetRev()

    fun beginSnapshotSession(sessionId: String?, expectedEpoch: Long? = null) =
        actor.catalogBeginSnapshotSession(sessionId, expectedEpoch, liveEpoch())

    fun acceptCatalogRev(incomingRev: Long, expectedEpoch: Long? = null): Boolean =
        actor.catalogAcceptRev(incomingRev, expectedEpoch, liveEpoch())

    fun acceptFleetRev(incomingRev: Long, expectedEpoch: Long? = null): Boolean =
        actor.catalogAcceptFleetRev(incomingRev, expectedEpoch, liveEpoch())

    fun acceptSnapshotRev(
        sessionId: String,
        incomingRev: Long,
        expectedEpoch: Long? = null,
    ): Boolean = actor.catalogAcceptSnapshotRev(sessionId, incomingRev, expectedEpoch, liveEpoch())

    fun evaluatePush(
        rev: Long,
        reason: String,
        expectedEpoch: Long? = null,
    ): CatalogPushDecision {
        val d = actor.catalogEvaluatePush(rev, reason, expectedEpoch, liveEpoch())
        return CatalogPushDecision(
            stale = d.stale,
            shouldRefreshCatalog = d.shouldRefreshCatalog,
            shouldRefreshFleet = d.shouldRefreshFleet,
            shouldSyncActiveTurns = d.shouldSyncActiveTurns,
            shouldRefreshAttention = d.shouldRefreshAttention,
        )
    }

    companion object {
        fun shouldAcceptRev(incomingRev: Long, appliedRev: Long): Boolean =
            incomingRev <= 0L || incomingRev >= appliedRev

        fun parseSessionDelta(rawJson: String?): CatalogSessionDeltaUi? {
            val d = coreParseCatalogSessionDelta(rawJson) ?: return null
            return CatalogSessionDeltaUi(
                sessionId = d.sessionId,
                title = d.title,
                hasTitle = d.hasTitle,
                cwd = d.cwd,
                hasCwd = d.hasCwd,
                updatedAt = d.updatedAt,
                pinned = d.pinned,
                archived = d.archived,
                liveState = d.liveState,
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
