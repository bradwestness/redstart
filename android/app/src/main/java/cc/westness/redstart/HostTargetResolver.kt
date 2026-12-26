package cc.westness.redstart

import kotlinx.coroutines.flow.MutableStateFlow
import uniffi.redstart_core.SessionInfo
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

internal data class ConnectTargetSelection(
    val targetSession: SessionInfo?,
    val effectiveCwd: String,
)

/**
 * Host-scoped in-memory store for unsent composer drafts, pending images, and resource attachments.
 */
internal class SessionDraftStore {
    private val byKey = ConcurrentHashMap<String, SessionDraft>()

    fun hostPrefix(hostId: String): String =
        "${hostId.ifBlank { SessionSearchIndex.DEFAULT_HOST_ID }}\u0000"

    fun key(hostId: String, sessionId: String): String = "${hostPrefix(hostId)}$sessionId"

    fun saveFromState(state: RedstartUiState) {
        val sid = state.sessionId ?: return
        val k = key(state.activeHostId, sid)
        if (state.composerDraft.isEmpty() && state.pendingImages.isEmpty() && state.pendingResources.isEmpty()) {
            byKey.remove(k)
        } else {
            byKey[k] = SessionDraft(state.composerDraft, state.pendingImages, state.pendingResources)
        }
    }

    fun get(hostId: String, sessionId: String?): SessionDraft {
        if (sessionId.isNullOrBlank()) return SessionDraft("", emptyList(), emptyList())
        return byKey[key(hostId, sessionId)] ?: SessionDraft("", emptyList(), emptyList())
    }

    fun remove(hostId: String, sessionId: String) {
        byKey.remove(key(hostId, sessionId))
    }

    fun evictHost(hostId: String) {
        val prefix = hostPrefix(hostId)
        byKey.keys.filter { it.startsWith(prefix) }.forEach { byKey.remove(it) }
    }

    fun appendImage(hostId: String, sessionId: String, image: PendingImageAttachment) {
        val k = key(hostId, sessionId)
        val prev = byKey[k] ?: SessionDraft("", emptyList(), emptyList())
        byKey[k] = prev.copy(images = prev.images + image)
    }

    fun mergeText(hostId: String, sessionId: String, rawDraft: String) {
        val clean = NotificationQuickReply.sanitizeReplyText(rawDraft) ?: return
        val k = key(hostId, sessionId)
        val prev = byKey[k] ?: SessionDraft("", emptyList(), emptyList())
        byKey[k] = prev.copy(text = NotificationQuickReply.mergeDraftText(prev.text, clean))
    }

    fun mergeDraft(
        hostId: String,
        sessionId: String,
        text: String,
        images: List<PendingImageAttachment> = emptyList(),
        resources: List<uniffi.redstart_core.PromptResourceAttachment> = emptyList(),
    ) {
        if (text.isBlank() && images.isEmpty() && resources.isEmpty()) return
        val k = key(hostId, sessionId)
        val prev = byKey[k] ?: SessionDraft("", emptyList(), emptyList())
        byKey[k] = SessionDraft(
            text = DraftRestoreReducers.mergeRestoredDraftText(prev.text, text),
            images = DraftRestoreReducers.mergeRestoredImages(prev.images, images),
            resources = DraftRestoreReducers.mergeRestoredResources(prev.resources, resources),
        )
    }

    fun stageFallback(state: MutableStateFlow<RedstartUiState>, hostId: String, sessionId: String, rawDraft: String) {
        NotificationQuickReply.stageFallbackDraft(byKey, state, sessionId, rawDraft, key(hostId, sessionId))
    }
}

/**
 * Pure, stateless host-target resolution and token-isolation helpers for settings, LAN discovery,
 * QR/deep-link pairing, and `connect()` profile matching.
 */
internal object HostTargetResolver {

    sealed interface HostSessionRoute {
        data object ActiveHost : HostSessionRoute
        data object MissingHost : HostSessionRoute
        data class SwitchHost(val targetHost: SavedHostProfile) : HostSessionRoute
    }

    /**
     * Resolves whether a host-scoped session request targets the currently active host (including
     * when [requestedHostId] carries the active host's server UUID instead of its local profile ID),
     * a different saved host, or a deleted/unknown host.
     */
    fun resolveHostSessionRoute(
        savedHosts: List<SavedHostProfile>,
        activeHostId: String,
        requestedHostId: String?,
    ): HostSessionRoute {
        val targetHostId = requestedHostId?.trim().orEmpty()
        if (targetHostId.isEmpty() || targetHostId == activeHostId) {
            return HostSessionRoute.ActiveHost
        }
        val targetHost = HostProfileStore.findMatchingHost(
            hosts = savedHosts,
            hostId = targetHostId,
            serverHostId = targetHostId,
        ) ?: return HostSessionRoute.MissingHost
        return if (targetHost.id == activeHostId) {
            HostSessionRoute.ActiveHost
        } else {
            HostSessionRoute.SwitchHost(targetHost)
        }
    }

    fun resolveOrCreateTargetHost(
        hosts: List<SavedHostProfile>,
        url: String,
        preferredHostId: String? = null,
        serverHostId: String? = null,
        fallbackName: String? = null,
        fallbackCwd: String? = null,
        fallbackToken: String? = null,
    ): SavedHostProfile {
        val existing = HostProfileStore.findMatchingHost(
            hosts = hosts,
            hostId = preferredHostId,
            serverHostId = serverHostId,
            url = url,
        )
        val canonicalBase = ServerUrlResolver.canonicalHostBaseUrl(url)
        val inferredAgent = ServerUrlResolver.inferAgentIdFromUrl(url)
        val safeTransport = ServerUrlResolver.isSafeTokenTransport(canonicalBase)
        if (existing != null) {
            val canReuseToken = ServerUrlResolver.canReuseTokenFor(existing.baseUrl, canonicalBase)
            val resolvedToken = fallbackToken?.takeIf { it.isNotBlank() }
                ?: if (canReuseToken && safeTransport) existing.token else ""
            val acceptedServerId = HostProfileStore.acceptNonCollidingServerHostId(
                hosts = hosts,
                selfId = existing.id,
                canonicalBaseUrl = canonicalBase,
                candidate = serverHostId,
            ) ?: if (canReuseToken) {
                HostProfileStore.acceptNonCollidingServerHostId(
                    hosts = hosts,
                    selfId = existing.id,
                    canonicalBaseUrl = canonicalBase,
                    candidate = existing.serverHostId,
                )
            } else {
                null
            }
            return existing.copy(
                serverHostId = acceptedServerId,
                name = fallbackName?.trim()?.takeIf { it.isNotBlank() } ?: existing.name,
                baseUrl = canonicalBase,
                defaultCwd = fallbackCwd?.trim()?.takeIf { it.isNotBlank() } ?: existing.defaultCwd,
                token = resolvedToken,
                lastAgentId = existing.lastAgentId,
            )
        }
        val newId = preferredHostId?.trim()?.takeIf { it.isNotBlank() } ?: UUID.randomUUID().toString()
        val acceptedServerId = HostProfileStore.acceptNonCollidingServerHostId(
            hosts = hosts,
            selfId = newId,
            canonicalBaseUrl = canonicalBase,
            candidate = serverHostId,
        )
        val cleanName = fallbackName?.trim()?.takeIf { it.isNotBlank() }
            ?: ServerUrlResolver.defaultHostNameForUrl(canonicalBase)
        return SavedHostProfile(
            id = newId,
            serverHostId = acceptedServerId,
            name = cleanName,
            baseUrl = canonicalBase,
            defaultCwd = fallbackCwd?.trim()?.takeIf { it.isNotBlank() } ?: ".",
            token = fallbackToken.orEmpty(),
            lastAgentId = inferredAgent,
            recentCwds = HostProfileStore.mergeRecentCwds(fallbackCwd.orEmpty(), emptyList()),
        )
    }

    fun resolveTokenForUrl(snap: RedstartUiState, targetUrl: String): String? {
        if (ServerUrlResolver.canReuseTokenFor(snap.url, targetUrl)) return snap.token
        return snap.savedHosts.firstOrNull { ServerUrlResolver.canReuseTokenFor(it.baseUrl, targetUrl) }
            ?.token?.takeIf { it.isNotBlank() }
    }

    fun resolveSettingsConnect(
        snap: RedstartUiState,
        url: String,
        cwd: String,
        name: String?,
        tokenOverride: String?,
    ): HostConnectParams? {
        val trimmedUrl = url.trim()
        if (trimmedUrl.isEmpty() || ServerUrlResolver.parseValidatedWsUri(trimmedUrl) == null) return null
        val sameHost = ServerUrlResolver.isSameHostTarget(snap.url, trimmedUrl)
        val matched = HostProfileStore.findMatchingHost(snap.savedHosts, url = trimmedUrl)
        val nextName = name?.trim()?.takeIf { it.isNotBlank() }
            ?: if (sameHost) snap.hostName else (matched?.name ?: ServerUrlResolver.defaultHostNameForUrl(trimmedUrl))
        val nextToken = tokenOverride?.trim()?.takeIf { it.isNotBlank() } ?: resolveTokenForUrl(snap, trimmedUrl)
        return HostConnectParams(
            url = trimmedUrl,
            cwd = cwd.trim().ifBlank { if (sameHost) snap.cwd else (matched?.defaultCwd ?: ".") },
            token = nextToken,
            hostName = nextName,
            preferredSessionId = if (sameHost) snap.sessionId else matched?.lastSessionId,
            targetHostId = matched?.id,
            openEditorOnFailure = true,
        )
    }

    fun resolveDiscoveredLanConnect(snap: RedstartUiState, host: DiscoveredLanHost): HostConnectParams? {
        val uri = ServerUrlResolver.parseValidatedWsUri(host.url) ?: return null
        val matched = HostProfileStore.findMatchingHost(snap.savedHosts, url = host.url)
        val resolvedToken = if (uri.scheme.equals("wss", ignoreCase = true)) {
            matched?.takeIf { ServerUrlResolver.canReuseTokenFor(it.baseUrl, host.url) }
                ?.token?.takeIf { it.isNotBlank() }
                ?: resolveTokenForUrl(snap, host.url)
        } else {
            null
        }
        return HostConnectParams(
            url = host.url,
            cwd = host.cwd?.takeIf { it.isNotBlank() } ?: matched?.defaultCwd ?: ".",
            token = resolvedToken,
            hostName = host.name,
            preferredSessionId = matched?.lastSessionId,
            targetHostId = matched?.id,
            serverHostId = host.serverHostId,
            openEditorOnFailure = true,
        )
    }

    fun buildExternalPairingRequest(
        snap: RedstartUiState,
        raw: String,
        parsePairing: (String) -> uniffi.redstart_core.PairingConfig? = { uniffi.redstart_core.parsePairingUri(it) },
    ): PairingConfirmationRequest? {
        val parsed = parsePairing(raw) ?: return null
        if (ServerUrlResolver.parseValidatedWsUri(parsed.url) == null) return null
        val matched = HostProfileStore.findMatchingHost(snap.savedHosts, url = parsed.url)
        return PairingConfirmationRequest(
            url = parsed.url,
            name = parsed.name?.takeIf { it.isNotBlank() } ?: matched?.name ?: ServerUrlResolver.defaultHostNameForUrl(parsed.url),
            cwd = parsed.cwd?.takeIf { it.isNotBlank() } ?: matched?.defaultCwd ?: ".",
            token = parsed.token,
            serverHostId = parsed.hostId,
        )
    }

    private fun resolveSafeFallbackToken(
        snap: RedstartUiState,
        matched: SavedHostProfile?,
        targetUrl: String,
    ): String? {
        if (!ServerUrlResolver.isSafeTokenTransport(targetUrl)) return null
        return matched?.takeIf { ServerUrlResolver.canReuseTokenFor(it.baseUrl, targetUrl) }
            ?.token?.takeIf { it.isNotBlank() }
            ?: resolveTokenForUrl(snap, targetUrl)
    }

    fun resolvePairingPayloadConnect(
        snap: RedstartUiState,
        raw: String,
        parsePairing: (String) -> uniffi.redstart_core.PairingConfig? = { uniffi.redstart_core.parsePairingUri(it) },
    ): HostConnectParams? {
        val parsed = parsePairing(raw)
        if (parsed == null) {
            val trimmed = raw.trim()
            val uri = ServerUrlResolver.parseValidatedWsUri(trimmed) ?: return null
            if (uri.scheme.equals("ws", ignoreCase = true) &&
                ServerUrlResolver.hasEmbeddedTokenQuery(uri.rawQuery) &&
                !ServerUrlResolver.isLoopbackHost(uri.host)
            ) {
                return null
            }
            val matched = HostProfileStore.findMatchingHost(snap.savedHosts, url = trimmed)
            val resolvedToken = resolveSafeFallbackToken(snap, matched, trimmed)
            return HostConnectParams(
                url = trimmed,
                cwd = matched?.defaultCwd ?: ".",
                token = resolvedToken,
                hostName = matched?.name ?: ServerUrlResolver.defaultHostNameForUrl(trimmed),
                preferredSessionId = matched?.lastSessionId,
                targetHostId = matched?.id,
            )
        }
        if (ServerUrlResolver.parseValidatedWsUri(parsed.url) == null) return null
        val matched = HostProfileStore.findMatchingHost(snap.savedHosts, url = parsed.url)
        val effectiveToken = parsed.token?.takeIf { it.isNotBlank() }
            ?: resolveSafeFallbackToken(snap, matched, parsed.url)
        return HostConnectParams(
            url = parsed.url,
            cwd = parsed.cwd?.takeIf { it.isNotBlank() } ?: matched?.defaultCwd ?: ".",
            token = effectiveToken,
            hostName = parsed.name?.takeIf { it.isNotBlank() } ?: matched?.name ?: ServerUrlResolver.defaultHostNameForUrl(parsed.url),
            preferredSessionId = matched?.lastSessionId,
            targetHostId = matched?.id,
            serverHostId = parsed.hostId,
        )
    }

    fun resolveConfirmPairingConnect(snap: RedstartUiState, req: PairingConfirmationRequest): HostConnectParams? {
        if (ServerUrlResolver.parseValidatedWsUri(req.url) == null) return null
        val matched = HostProfileStore.findMatchingHost(snap.savedHosts, url = req.url)
        val effectiveToken = req.token?.takeIf { it.isNotBlank() }
            ?: resolveSafeFallbackToken(snap, matched, req.url)
        return HostConnectParams(
            url = req.url,
            cwd = req.cwd,
            token = effectiveToken,
            hostName = req.name,
            preferredSessionId = matched?.lastSessionId,
            targetHostId = matched?.id,
            serverHostId = req.serverHostId,
        )
    }

    private fun resolveRemotePreferredSessionId(
        sessions: List<SessionInfo>,
        remoteState: ClientStateUi?,
        currentAgentId: String?,
        archivedSessionIds: Set<String>,
    ): String? {
        val rs = remoteState ?: return null
        val candidate = currentAgentId?.let { rs.lastSessionsByAgent[it] }
            ?: rs.activeSessionId.takeIf { rs.activeAgentId == null || rs.activeAgentId == currentAgentId }
        return candidate?.takeIf { sid -> sid !in archivedSessionIds && sessions.any { it.id == sid } }
    }

    @Suppress("LongParameterList")
    fun resolveConnectTargetSession(
        sessions: List<SessionInfo>,
        remoteState: ClientStateUi?,
        currentAgentId: String?,
        preferredSessionId: String?,
        explicitSessionTarget: Boolean,
        pendingAction: PendingPostConnectAction?,
        fallbackCwd: String,
        archivedSessionIds: Set<String> = emptySet(),
        preservePreferredSession: Boolean = false,
    ): ConnectTargetSelection {
        val pendingNew = pendingAction as? PendingPostConnectAction.StartNewSession
        val pendingTargetSid = (pendingAction as? PendingPostConnectAction.SelectSession)?.sessionId
        val explicitTargetSid = preferredSessionId?.takeIf { explicitSessionTarget && it.isNotBlank() }
        val preservedTargetSid = preferredSessionId
            ?.takeIf { preservePreferredSession && it.isNotBlank() && it !in archivedSessionIds }
        val emptyCatalogFallbackSid = preferredSessionId
            ?.takeIf { it.isNotBlank() && it !in archivedSessionIds && sessions.isEmpty() }
        val targetSessionId = selectConnectTargetSessionId(
            sessions, remoteState, currentAgentId, preferredSessionId, archivedSessionIds,
            pendingNew != null, pendingTargetSid, explicitTargetSid, preservedTargetSid, emptyCatalogFallbackSid,
        )
        val fallbackTargetSid = pendingTargetSid ?: explicitTargetSid ?: preservedTargetSid ?: emptyCatalogFallbackSid
        val targetSession = targetSessionId?.let { tid ->
            sessions.firstOrNull { it.id == tid }
                ?: fallbackTargetSid?.let { SessionInfo(id = it, title = null, cwd = fallbackCwd) }
        }
        val effectiveCwd = resolveEffectiveCwd(pendingNew?.cwd, targetSession?.cwd, remoteState?.activeCwd, fallbackCwd)
        return ConnectTargetSelection(targetSession = targetSession, effectiveCwd = effectiveCwd)
    }

    @Suppress("LongParameterList")
    private fun selectConnectTargetSessionId(
        sessions: List<SessionInfo>,
        remoteState: ClientStateUi?,
        currentAgentId: String?,
        preferredSessionId: String?,
        archivedSessionIds: Set<String>,
        isPendingNew: Boolean,
        pendingTargetSid: String?,
        explicitTargetSid: String?,
        preservedTargetSid: String?,
        emptyCatalogFallbackSid: String?,
    ): String? {
        if (isPendingNew) return null
        if (!pendingTargetSid.isNullOrBlank()) return pendingTargetSid
        if (explicitTargetSid != null) return explicitTargetSid
        if (preservedTargetSid != null) return preservedTargetSid
        val unarchivedPreferred = preferredSessionId
            ?.takeIf { it.isNotBlank() && it !in archivedSessionIds && sessions.any { s -> s.id == it } }
        return unarchivedPreferred
            ?: resolveRemotePreferredSessionId(sessions, remoteState, currentAgentId, archivedSessionIds)
            ?: emptyCatalogFallbackSid
            ?: sessions.firstOrNull { it.id !in archivedSessionIds }?.id
    }

    private fun resolveEffectiveCwd(
        pendingCwd: String?,
        sessionCwd: String?,
        remoteCwd: String?,
        fallbackCwd: String,
    ): String = listOf(pendingCwd, sessionCwd, remoteCwd).firstOrNull { !it.isNullOrBlank() } ?: fallbackCwd
}
