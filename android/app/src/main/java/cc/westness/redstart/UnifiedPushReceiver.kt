package cc.westness.redstart

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantLock

/**
 * Exported UnifiedPush connector BroadcastReceiver handling `NEW_ENDPOINT`, `MESSAGE`,
 * `UNREGISTERED`, and `REGISTRATION_FAILED` broadcasts even when the Redstart UI process
 * has been swiped away.
 *
 * Security invariants:
 * - Every broadcast MUST carry a `token` previously issued by [UnifiedPushManager] for a
 *   locally configured host. Unknown or forged tokens are silently ignored.
 * - Incoming `MESSAGE` payloads MUST specify a `host_id` matching a locally saved host
 *   profile in [HostProfileStore]; spoofed or unknown hosts are dropped.
 */
class UnifiedPushReceiver : BroadcastReceiver() {

    override fun onReceive(context: Context, intent: Intent?) {
        try {
            val action = intent?.action ?: return
            val token = intent.getStringExtra(UnifiedPushManager.EXTRA_TOKEN)?.trim().orEmpty()
            if (token.isEmpty()) return

            when (action) {
                UnifiedPushManager.ACTION_CONNECTOR_NEW_ENDPOINT -> handleNewEndpoint(context, intent, token)
                UnifiedPushManager.ACTION_CONNECTOR_MESSAGE -> handleMessage(context, intent, token)
                UnifiedPushManager.ACTION_CONNECTOR_UNREGISTERED -> handleUnregistered(context, token, null)
                UnifiedPushManager.ACTION_CONNECTOR_REGISTRATION_FAILED -> {
                    val reason = intent.getStringExtra(UnifiedPushManager.EXTRA_MESSAGE)
                        ?.trim()
                        ?.ifBlank { null }
                        ?: "Distributor rejected registration"
                    handleUnregistered(context, token, reason)
                }
            }
        } catch (_: RuntimeException) {
            // Ignore malformed or unparcelable Intent extras (e.g. BadParcelableException from external apps).
        }
    }

    private fun handleNewEndpoint(context: Context, intent: Intent, token: String) {
        val endpoint = intent.getStringExtra(UnifiedPushManager.EXTRA_ENDPOINT)?.trim().orEmpty()
        if (endpoint.isEmpty() || (!endpoint.startsWith("https://") && !endpoint.startsWith("http://"))) {
            return
        }
        val hostId = UnifiedPushManager.recordEndpointForToken(context, token, endpoint) ?: return
        val appCtx = context.applicationContext
        NotificationActionReceiver.runGoAsync(
            receiver = this,
            timeoutMs = GO_ASYNC_TIMEOUT_MS,
        ) { settleOnce ->
            CoroutineScope(Dispatchers.IO).launch {
                try {
                    withTimeoutOrNull(GO_ASYNC_TIMEOUT_MS) {
                        syncEndpointToHost(appCtx, hostId, endpoint)
                    }
                } finally {
                    settleOnce()
                }
            }
        }
    }

    private fun handleUnregistered(context: Context, token: String, errorMsg: String?) {
        val hostId = UnifiedPushManager.clearRegistrationForToken(context, token, errorMsg) ?: return
        val appCtx = context.applicationContext
        NotificationActionReceiver.runGoAsync(
            receiver = this,
            timeoutMs = GO_ASYNC_TIMEOUT_MS,
        ) { settleOnce ->
            CoroutineScope(Dispatchers.IO).launch {
                try {
                    withTimeoutOrNull(GO_ASYNC_TIMEOUT_MS) {
                        cleanupUnregisteredHost(appCtx, hostId)
                    }
                } finally {
                    settleOnce()
                }
            }
        }
    }

    private fun handleMessage(context: Context, intent: Intent, token: String) {
        val registeredHostId = UnifiedPushManager.hostIdForToken(context, token) ?: return
        val rawBytes = intent.getByteArrayExtra(UnifiedPushManager.EXTRA_BYTES_MESSAGE)
        val rawText = when {
            rawBytes != null && rawBytes.isNotEmpty() -> String(rawBytes, Charsets.UTF_8)
            else -> intent.getStringExtra(UnifiedPushManager.EXTRA_MESSAGE).orEmpty()
        }.trim()
        if (rawText.isEmpty() || rawText.length > MAX_MESSAGE_CHARS) return

        val parsed = parsePushPayload(rawText) ?: return
        val prefs = context.applicationContext.getSharedPreferences(REDSTART_PREFS_NAME, Context.MODE_PRIVATE)
        val registry = HostProfileStore.loadAndMigrate(prefs)
        val matchedHost = HostProfileStore.findMatchingHost(
            hosts = registry.hosts,
            hostId = parsed.hostId,
            serverHostId = parsed.hostId,
        ) ?: return

        // Ensure the payload's host matches the host bound to this UnifiedPush token (preventing cross-host spoofing).
        if (matchedHost.id != registeredHostId && matchedHost.serverHostId != registeredHostId) {
            return
        }

        postWakeUpNotification(context.applicationContext, matchedHost, parsed)
    }

    internal data class ParsedPushMessage(
        val event: String,
        val title: String,
        val body: String,
        val hostId: String,
        val hostName: String?,
        val agentId: String?,
        val sessionId: String?,
    )

    companion object {
        private const val REDSTART_PREFS_NAME = "redstart_prefs"
        private const val PUSH_NOTIFICATION_BASE = 300_000
        private const val MAX_MESSAGE_CHARS = 8192
        internal const val GO_ASYNC_TIMEOUT_MS = 6_000L
        private const val RECEIVER_CONNECT_TIMEOUT_MS = 2_000
        private const val RECEIVER_READ_TIMEOUT_MS = 2_500
        private const val MAX_RECONCILE_PASSES = 6
        private val hostSyncLocks = ConcurrentHashMap<String, ReentrantLock>()

        private data class HostSyncConfig(
            val wsUrlOverride: String? = null,
            val tokenOverride: String? = null,
            val connectTimeoutMs: Int = RECEIVER_CONNECT_TIMEOUT_MS,
            val readTimeoutMs: Int = RECEIVER_READ_TIMEOUT_MS,
        )

        private data class HostSyncTarget(
            val statusHostId: String,
            val wsUrl: String,
            val token: String?,
        )

        private enum class ReconcileOutcome {
            SYNCED_ACTIVE,
            SYNCED_UNREGISTERED,
            FAILED,
        }

        internal fun parsePushPayload(rawJson: String): ParsedPushMessage? = runCatching {
            val obj = JSONObject(rawJson)
            val hostId = obj.optString("host_id", "").trim()
            if (hostId.isEmpty() || hostId.length > 128) return null
            val title = IntentSecurityHelper.sanitizeNotificationLine(
                obj.optString("title", "Redstart"),
            ).ifBlank { "Redstart" }.take(120)
            val body = IntentSecurityHelper.sanitizeNotificationLine(
                obj.optString("body", ""),
            ).take(240)
            val event = obj.optString("event", "notify").trim().lowercase()
            val hostName = obj.optString("host_name", "").trim()
                .let(IntentSecurityHelper::sanitizeNotificationLine)
                .takeIf { it.isNotEmpty() }
            val rawAgent = obj.optString("agent_id", "").trim()
            val agentId = ServerUrlResolver.sanitizeAgentId(rawAgent)
            val sessionId = obj.optString("session_id", "").trim()
                .takeIf { it.isNotEmpty() && it.length <= 256 && !IntentSecurityHelper.containsForbiddenChars(it) }
            ParsedPushMessage(
                event = event,
                title = title,
                body = body,
                hostId = hostId,
                hostName = hostName,
                agentId = agentId,
                sessionId = sessionId,
            )
        }.getOrNull()

        internal fun syncEndpointToHost(
            context: Context,
            hostId: String,
            endpoint: String,
            connectTimeoutMs: Int = RECEIVER_CONNECT_TIMEOUT_MS,
            readTimeoutMs: Int = RECEIVER_READ_TIMEOUT_MS,
        ): Boolean {
            val config = HostSyncConfig(
                connectTimeoutMs = connectTimeoutMs,
                readTimeoutMs = readTimeoutMs,
            )
            return withHostSyncLock(context, hostId, config) {
                if (UnifiedPushManager.registeredEndpointForHost(context, hostId) != endpoint) {
                    return@withHostSyncLock false
                }
                reconcileHostLocked(context, hostId, config) == ReconcileOutcome.SYNCED_ACTIVE
            }
        }

        internal fun cleanupUnregisteredHost(
            context: Context,
            hostId: String,
            wsUrlOverride: String? = null,
            tokenOverride: String? = null,
            connectTimeoutMs: Int = RECEIVER_CONNECT_TIMEOUT_MS,
            readTimeoutMs: Int = RECEIVER_READ_TIMEOUT_MS,
        ): Boolean {
            val config = HostSyncConfig(
                wsUrlOverride = wsUrlOverride,
                tokenOverride = tokenOverride,
                connectTimeoutMs = connectTimeoutMs,
                readTimeoutMs = readTimeoutMs,
            )
            return withHostSyncLock(context, hostId, config) {
                if (UnifiedPushManager.registeredEndpointForHost(context, hostId) != null) {
                    return@withHostSyncLock false
                }
                reconcileHostLocked(context, hostId, config) == ReconcileOutcome.SYNCED_UNREGISTERED
            }
        }

        private inline fun withHostSyncLock(
            context: Context,
            hostId: String,
            config: HostSyncConfig,
            block: () -> Boolean,
        ): Boolean {
            val lockKey = (resolveSavedHost(context, hostId)?.id ?: hostId).trim()
            if (lockKey.isEmpty()) return false
            val lock = hostSyncLocks.computeIfAbsent(lockKey) { ReentrantLock() }
            val waitMs = (config.connectTimeoutMs.toLong() + config.readTimeoutMs.toLong())
                .coerceAtLeast(GO_ASYNC_TIMEOUT_MS)
            val acquired = try {
                lock.tryLock(waitMs, TimeUnit.MILLISECONDS)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
                false
            }
            if (!acquired) return false
            return try {
                block()
            } finally {
                lock.unlock()
            }
        }

        private fun reconcileHostLocked(
            context: Context,
            hostId: String,
            config: HostSyncConfig,
        ): ReconcileOutcome {
            repeat(MAX_RECONCILE_PASSES) {
                val desired = UnifiedPushManager.registeredEndpointForHost(context, hostId)
                val outcome = if (desired != null) {
                    reconcileActivePass(context, hostId, desired, config)
                } else {
                    reconcileUnregisteredPass(context, hostId, config)
                }
                if (outcome != null) return outcome
            }
            return ReconcileOutcome.FAILED
        }

        private fun reconcileActivePass(
            context: Context,
            hostId: String,
            endpoint: String,
            config: HostSyncConfig,
        ): ReconcileOutcome? {
            val target = resolveHostTarget(context, hostId, config) ?: return ReconcileOutcome.FAILED
            val deviceLabel = android.os.Build.MODEL?.trim()?.takeIf { it.isNotEmpty() } ?: "Android"
            val result = PushApiClient.upsertEndpoint(
                wsUrl = target.wsUrl,
                token = target.token,
                payload = PushUpsertPayload(
                    label = "Android ($deviceLabel)",
                    kind = "unifiedpush",
                    url = endpoint,
                    events = PushApiClient.DEFAULT_EVENTS,
                    enabled = true,
                    deviceId = UnifiedPushManager.deviceId(context),
                ),
                connectTimeoutMs = config.connectTimeoutMs,
                readTimeoutMs = config.readTimeoutMs,
            )
            val created = result.value?.endpoint ?: return ReconcileOutcome.FAILED
            if (UnifiedPushManager.updateHostPushStatusIfEndpointMatches(
                    context = context,
                    registeredHostId = hostId,
                    expectedEndpoint = endpoint,
                    enabled = true,
                    statusHostId = target.statusHostId,
                )
            ) {
                return ReconcileOutcome.SYNCED_ACTIVE
            }
            // Registration changed while upsert was in flight. If unregistered mid-flight, delete
            // the stale server row immediately; if rotated to a newer endpoint, loop to upsert it.
            if (UnifiedPushManager.registeredEndpointForHost(context, hostId) != null) {
                return null
            }
            val delRes = PushApiClient.deleteEndpoint(
                wsUrl = target.wsUrl,
                token = target.token,
                id = created.id,
                connectTimeoutMs = config.connectTimeoutMs,
                readTimeoutMs = config.readTimeoutMs,
            )
            val stillUnregistered = refreshStatusIfStillUnregistered(context, hostId, target, config)
            if (!stillUnregistered) return null
            return if (delRes.error == null) ReconcileOutcome.SYNCED_UNREGISTERED else ReconcileOutcome.FAILED
        }

        private fun reconcileUnregisteredPass(
            context: Context,
            hostId: String,
            config: HostSyncConfig,
        ): ReconcileOutcome? {
            val target = resolveHostTarget(context, hostId, config) ?: return ReconcileOutcome.FAILED
            val deviceId = UnifiedPushManager.deviceId(context)
            val listRes = PushApiClient.listEndpoints(
                target.wsUrl,
                target.token,
                config.connectTimeoutMs,
                config.readTimeoutMs,
            )
            val listed = listRes.value ?: run {
                val stillUnregistered = UnifiedPushManager.updateHostPushStatusIfEndpointMatches(
                    context = context,
                    registeredHostId = hostId,
                    expectedEndpoint = null,
                    enabled = false,
                    statusHostId = target.statusHostId,
                )
                return if (stillUnregistered) ReconcileOutcome.FAILED else null
            }
            val matching = listed.endpoints.filter { ep ->
                ep.kind.equals("unifiedpush", ignoreCase = true) && ep.deviceId == deviceId
            }
            var allDeleted = true
            for (ep in matching) {
                if (UnifiedPushManager.registeredEndpointForHost(context, hostId) != null) {
                    return null
                }
                val delRes = PushApiClient.deleteEndpoint(
                    target.wsUrl,
                    target.token,
                    ep.id,
                    config.connectTimeoutMs,
                    config.readTimeoutMs,
                )
                if (delRes.error != null) allDeleted = false
            }
            val stillUnregistered = refreshStatusIfStillUnregistered(context, hostId, target, config)
            if (!stillUnregistered) return null
            return if (allDeleted) ReconcileOutcome.SYNCED_UNREGISTERED else ReconcileOutcome.FAILED
        }

        private fun resolveHostTarget(
            context: Context,
            hostId: String,
            config: HostSyncConfig,
        ): HostSyncTarget? {
            val savedHost = resolveSavedHost(context, hostId)
            val wsUrl = config.wsUrlOverride?.takeIf { it.isNotBlank() } ?: savedHost?.url ?: return null
            val token = config.tokenOverride ?: savedHost?.token
            val statusHostId = savedHost?.id ?: hostId
            return HostSyncTarget(statusHostId = statusHostId, wsUrl = wsUrl, token = token)
        }

        private fun resolveSavedHost(context: Context, hostId: String): SavedHostProfile? {
            val prefs = context.getSharedPreferences(REDSTART_PREFS_NAME, Context.MODE_PRIVATE)
            val registry = HostProfileStore.loadAndMigrate(prefs)
            return HostProfileStore.findMatchingHost(
                hosts = registry.hosts,
                hostId = hostId,
                serverHostId = hostId,
            )
        }

        private fun refreshStatusIfStillUnregistered(
            context: Context,
            registeredHostId: String,
            target: HostSyncTarget,
            config: HostSyncConfig,
        ): Boolean {
            val res = PushApiClient.listEndpoints(
                target.wsUrl,
                target.token,
                config.connectTimeoutMs,
                config.readTimeoutMs,
            )
            return UnifiedPushManager.updateHostPushStatusIfEndpointMatches(
                context = context,
                registeredHostId = registeredHostId,
                expectedEndpoint = null,
                enabled = res.value?.hasEnabledEndpoints ?: false,
                statusHostId = target.statusHostId,
            )
        }

        internal fun postWakeUpNotification(
            context: Context,
            host: SavedHostProfile,
            msg: ParsedPushMessage,
        ) {
            if (!RedstartNotifications.areAlertNotificationsEnabled(context)) return
            RedstartNotifications.ensureChannels(context)

            val launchIntent = IntentSecurityHelper.stampInternalIntent(
                context,
                Intent(context, MainActivity::class.java).apply {
                    flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
                    putExtra(RedstartNotifications.EXTRA_HOST_ID, host.id)
                    if (!msg.sessionId.isNullOrBlank()) {
                        putExtra(RedstartNotifications.EXTRA_SESSION_ID, msg.sessionId)
                    }
                    if (!msg.agentId.isNullOrBlank()) {
                        putExtra(RedstartNotifications.EXTRA_AGENT_ID, msg.agentId)
                    }
                },
            )
            val notifKey = "${host.id}\u0000${msg.event}\u0000${msg.sessionId.orEmpty()}\u0000${msg.title}"
            val notifId = PUSH_NOTIFICATION_BASE + (notifKey.hashCode() and 0x7FFF)
            val contentPending = PendingIntent.getActivity(
                context,
                notifId,
                launchIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            val displayHost = host.name.ifBlank { msg.hostName ?: "Redstart" }
            val contentText = msg.body.ifBlank { "Tap to open on $displayHost" }
            val smallIcon = if (msg.event in setOf("permission", "elicitation", "watch")) {
                R.drawable.ic_stat_attention
            } else {
                R.drawable.ic_stat_redstart_turn
            }
            val notif = NotificationCompat.Builder(context, RedstartNotifications.CHANNEL_ALERTS)
                .setSmallIcon(smallIcon)
                .setContentTitle(msg.title)
                .setContentText(contentText)
                .setStyle(NotificationCompat.BigTextStyle().bigText(contentText))
                .setSubText(displayHost)
                .setPriority(NotificationCompat.PRIORITY_HIGH)
                .setCategory(NotificationCompat.CATEGORY_MESSAGE)
                .setAutoCancel(true)
                .setContentIntent(contentPending)
                .addExtras(RedstartNotifications.sessionExtras(msg.sessionId, host.id, msg.agentId))
                .build()

            runCatching {
                @Suppress("MissingPermission")
                NotificationManagerCompat.from(context).notify(notifId, notif)
            }
        }
    }
}
