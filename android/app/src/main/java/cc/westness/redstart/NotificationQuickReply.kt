package cc.westness.redstart

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.RemoteInput
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Inline notification Quick-Reply (`RemoteInput`) support so users can reply to a finished agent
 * turn or prompt straight from the Android notification shade without opening the app.
 */
internal object NotificationQuickReply {
    const val ACTION_QUICK_REPLY = "cc.westness.redstart.ACTION_QUICK_REPLY"
    const val KEY_QUICK_REPLY_TEXT = "redstart_quick_reply_text"
    const val EXTRA_NOTIFICATION_ID = "extra_notification_id"
    const val EXTRA_QUICK_REPLY_DRAFT = "extra_quick_reply_draft"
    const val MAX_QUICK_REPLY_CHARS = 4000
    internal const val GO_ASYNC_TIMEOUT_MS = 4_000L

    private const val INTERNAL_URI_SCHEME = "redstart-internal"
    private const val INTERNAL_URI_AUTHORITY = "quick-reply"
    private const val QUERY_HOST_ID = "host"
    private const val QUERY_SESSION_ID = "session"
    private const val QUERY_NOTIFICATION_ID = "notifId"
    private const val QUERY_SIGNATURE = "sig"

    private val activeBackgroundReplies = AtomicInteger(0)

    internal fun hasActiveBackgroundReplies(): Boolean = activeBackgroundReplies.get() > 0

    internal data class QuickReplyDispatchEnv(
        val appContext: Context,
        val state: RedstartUiState,
        val scope: CoroutineScope,
        val sendBackgroundPrompt: (suspend (sessionId: String, text: String, cwd: String?) -> Unit)?,
        val sendActiveSessionText: (String, ActiveQuickReplyContext) -> Boolean,
        val onBackgroundDispatched: (String) -> Unit,
        val onBackgroundError: (String) -> Unit,
        val onBackgroundFinished: () -> Unit,
    )

    internal fun buildQuickReplyIntent(
        context: Context,
        notifId: Int,
        sessionId: String,
        hostId: String = "",
    ): Intent {
        val cleanHost = hostId.trim()
        val hmacPayload = if (cleanHost.isEmpty()) "$sessionId\u0000$notifId" else "$cleanHost\u0000$sessionId\u0000$notifId"
        val sig = IntentSecurityHelper.hmacTag(context, hmacPayload)
        val uriBuilder = Uri.Builder()
            .scheme(INTERNAL_URI_SCHEME)
            .authority(INTERNAL_URI_AUTHORITY)
            .appendQueryParameter(QUERY_SESSION_ID, sessionId)
            .appendQueryParameter(QUERY_NOTIFICATION_ID, notifId.toString())
        if (cleanHost.isNotEmpty()) uriBuilder.appendQueryParameter(QUERY_HOST_ID, cleanHost)
        val uri = uriBuilder.appendQueryParameter(QUERY_SIGNATURE, sig).build()
        return Intent(context, NotificationActionReceiver::class.java).apply {
            action = ACTION_QUICK_REPLY
            data = uri
        }
    }

    fun buildQuickReplyAction(
        context: Context,
        notifId: Int,
        sessionId: String,
        replyLabel: String = "Reply",
        replyHint: String = "Reply to agent…",
        hostId: String = "",
    ): NotificationCompat.Action {
        val remoteInput = RemoteInput.Builder(KEY_QUICK_REPLY_TEXT).setLabel(replyHint).build()
        val replyIntent = buildQuickReplyIntent(context, notifId, sessionId, hostId)
        val mutabilityFlag = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            PendingIntent.FLAG_MUTABLE
        } else {
            0
        }
        val replyPending = PendingIntent.getBroadcast(
            context,
            notifId * 10 + 3,
            replyIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or mutabilityFlag,
        )
        return NotificationCompat.Action.Builder(R.drawable.ic_stat_reply, replyLabel, replyPending)
            .addRemoteInput(remoteInput)
            .setAllowGeneratedReplies(true)
            .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_REPLY)
            .setShowsUserInterface(false)
            .setAuthenticationRequired(true)
            .build()
    }

    private fun isAllowedReplyChar(ch: Char): Boolean {
        val code = ch.code
        if (code in 0x202A..0x202E || code in 0x2066..0x2069) return false
        if (code == 0x200E || code == 0x200F || code == 0x061C) return false
        if (code == 0x7F || code in 0x80..0x9F) return false
        return code >= 0x20 || ch == '\n' || ch == '\r' || ch == '\t'
    }

    fun sanitizeReplyText(raw: CharSequence?): String? {
        val rawStr = raw?.toString() ?: return null
        val filtered = buildString(rawStr.length.coerceAtMost(MAX_QUICK_REPLY_CHARS)) {
            for (ch in rawStr) {
                if (length >= MAX_QUICK_REPLY_CHARS) break
                if (isAllowedReplyChar(ch)) append(ch)
            }
        }.trim()
        return filtered.ifBlank { null }
    }

    fun extractReplyText(intent: Intent): String? = runCatching {
        val results = RemoteInput.getResultsFromIntent(intent) ?: return null
        sanitizeReplyText(results.getCharSequence(KEY_QUICK_REPLY_TEXT))
    }.getOrNull()

    private fun parseVerifiedTarget(context: Context, intent: Intent): Triple<String, String, Int>? {
        val uri = runCatching { intent.data }.getOrNull() ?: return null
        if (uri.scheme != INTERNAL_URI_SCHEME || uri.authority != INTERNAL_URI_AUTHORITY) return null
        val sessionId = uri.getQueryParameter(QUERY_SESSION_ID)?.trim().orEmpty()
        if (sessionId.isEmpty()) return null
        val notifId = uri.getQueryParameter(QUERY_NOTIFICATION_ID)?.toIntOrNull() ?: return null
        val hostId = uri.getQueryParameter(QUERY_HOST_ID)?.trim().orEmpty()
        val sig = uri.getQueryParameter(QUERY_SIGNATURE) ?: return null
        val payload = if (hostId.isEmpty()) "$sessionId\u0000$notifId" else "$hostId\u0000$sessionId\u0000$notifId"
        if (!IntentSecurityHelper.hasValidHmacTag(context, payload, sig)) return null
        return Triple(hostId, sessionId, notifId)
    }

    internal fun handleReceiverBroadcast(receiver: BroadcastReceiver, context: Context, intent: Intent) {
        NotificationActionReceiver.runGoAsync(receiver) { onSettled ->
            handleBroadcast(context, intent, onDispatchSettled = onSettled)
        }
    }

    fun handleBroadcast(
        context: Context,
        intent: Intent,
        onDispatchSettled: () -> Unit = {},
    ) {
        val settled = AtomicBoolean(false)
        val settleOnce: () -> Unit = { if (settled.compareAndSet(false, true)) onDispatchSettled() }
        val (hostId, sessionId, notifId) = parseVerifiedTarget(context, intent) ?: run {
            settleOnce()
            return
        }
        if (IntentSecurityHelper.isActionBlockedByLockscreen(context)) {
            postReconnectFallback(
                context = context, notifId = notifId, sessionId = sessionId, hostId = hostId,
                replyText = null, title = "Redstart · Unlock required",
                message = "Unlock your device to reply to this session.",
            )
            settleOnce()
            return
        }
        val replyText = extractReplyText(intent)
        if (replyText == null) {
            postEmptyReplyRetry(context, notifId, sessionId, hostId)
            settleOnce()
            return
        }
        val handler = TurnActionBridge.onQuickReply
        if (handler == null) {
            postReconnectFallback(context, notifId, sessionId, hostId, replyText = replyText)
            settleOnce()
            return
        }
        val cleared = AtomicBoolean(false)
        val clearOnce: () -> Unit = {
            if (cleared.compareAndSet(false, true)) {
                RedstartNotifications.clearSessionNotification(context, sessionId, hostId.ifBlank { null })
                if (notifId != 0) runCatching { NotificationManagerCompat.from(context).cancel(notifId) }
            }
        }
        val dispatched = handler.invoke(
            QuickReplyBroadcast(
                sessionId = sessionId, replyText = replyText, notifId = notifId, hostId = hostId,
                onDispatchSettled = settleOnce, onClearNotification = clearOnce,
            ),
        )
        if (dispatched) {
            clearOnce()
        } else {
            postReconnectFallback(context, notifId, sessionId, hostId, replyText = replyText)
            settleOnce()
        }
    }

    private fun buildOpenSessionPendingIntent(
        context: Context,
        resolvedId: Int,
        sessionId: String,
        hostId: String,
        replyText: String?,
    ): PendingIntent {
        val openIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra(RedstartNotifications.EXTRA_SESSION_ID, sessionId)
            if (hostId.isNotBlank()) putExtra(RedstartNotifications.EXTRA_HOST_ID, hostId)
            if (!replyText.isNullOrBlank()) putExtra(EXTRA_QUICK_REPLY_DRAFT, replyText)
            IntentSecurityHelper.stampInternalIntent(context, this)
        }
        return PendingIntent.getActivity(
            context, resolvedId, openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun postEmptyReplyRetry(context: Context, notifId: Int, sessionId: String, hostId: String = "") {
        val resolvedId = if (notifId != 0) notifId else RedstartNotifications.waitingNotificationId(sessionId, hostId.ifBlank { null })
        if (!RedstartNotifications.hasNotificationPermission(context)) {
            runCatching { NotificationManagerCompat.from(context).cancel(resolvedId) }
            return
        }
        RedstartNotifications.ensureChannels(context)
        val openPending = buildOpenSessionPendingIntent(context, resolvedId, sessionId, hostId, replyText = null)
        val extras = Bundle().apply {
            putString(RedstartNotifications.EXTRA_SESSION_ID, sessionId)
            if (hostId.isNotBlank()) putString(RedstartNotifications.EXTRA_HOST_ID, hostId)
        }
        val retry = NotificationCompat.Builder(context, RedstartNotifications.CHANNEL_ALERTS)
            .setSmallIcon(NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.AWAITING_INPUT))
            .setContentTitle("Redstart · Empty reply")
            .setContentText("Enter a message to reply, or tap to open the session.")
            .setAutoCancel(true).setSilent(true).setOnlyAlertOnce(true)
            .setContentIntent(openPending).setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(RedstartNotifications.buildPublicAlert(context, RedstartNotifications.CHANNEL_ALERTS, "Redstart", "Agent is waiting for input", RedstartStatusBarState.AWAITING_INPUT))
            .addAction(buildQuickReplyAction(context, resolvedId, sessionId, hostId = hostId))
            .addExtras(extras)
            .build()
        runCatching { NotificationManagerCompat.from(context).notify(resolvedId, retry) }
    }

    private fun postReconnectFallback(
        context: Context,
        notifId: Int,
        sessionId: String,
        hostId: String = "",
        replyText: String? = null,
        title: String = "Redstart · Not connected",
        message: String = "Tap to open Redstart and send your reply.",
    ) {
        val resolvedId = if (notifId != 0) notifId else RedstartNotifications.waitingNotificationId(sessionId, hostId.ifBlank { null })
        if (!RedstartNotifications.hasNotificationPermission(context)) {
            runCatching { NotificationManagerCompat.from(context).cancel(resolvedId) }
            return
        }
        RedstartNotifications.ensureChannels(context)
        val openPending = buildOpenSessionPendingIntent(context, resolvedId, sessionId, hostId, replyText)
        val extras = Bundle().apply {
            putString(RedstartNotifications.EXTRA_SESSION_ID, sessionId)
            if (hostId.isNotBlank()) putString(RedstartNotifications.EXTRA_HOST_ID, hostId)
        }
        val fallback = NotificationCompat.Builder(context, RedstartNotifications.CHANNEL_ALERTS)
            .setSmallIcon(NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.AWAITING_INPUT))
            .setContentTitle(title).setContentText(message)
            .setAutoCancel(true).setSilent(true).setOnlyAlertOnce(true)
            .setContentIntent(openPending).setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(RedstartNotifications.buildPublicAlert(context, RedstartNotifications.CHANNEL_ALERTS, "Redstart", "Open Redstart to continue", RedstartStatusBarState.AWAITING_INPUT))
            .addExtras(extras)
            .build()
        runCatching { NotificationManagerCompat.from(context).notify(resolvedId, fallback) }
    }

    internal fun mergeDraftText(existing: String, incoming: String): String =
        if (existing.isBlank()) incoming else "$existing\n\n$incoming"

    internal fun stageFallbackDraft(
        draftsBySession: MutableMap<String, SessionDraft>,
        state: MutableStateFlow<RedstartUiState>,
        sessionId: String,
        rawDraft: String,
        draftKey: String = sessionId,
    ) {
        val draft = sanitizeReplyText(rawDraft) ?: return
        var appliedToActive: String? = null
        state.update { cur ->
            if (cur.sessionId == sessionId || cur.sessionId == null) {
                val merged = mergeDraftText(cur.composerDraft, draft)
                appliedToActive = merged
                cur.copy(composerDraft = merged)
            } else {
                appliedToActive = null
                cur
            }
        }
        val activeMerged = appliedToActive
        val existing = draftsBySession[draftKey] ?: SessionDraft("", emptyList(), emptyList())
        draftsBySession[draftKey] = if (activeMerged != null) {
            existing.copy(text = activeMerged)
        } else {
            existing.copy(text = mergeDraftText(existing.text, draft))
        }
    }

    /**
     * Dispatches an inline notification Quick-Reply for [req].
     * - If [req.sessionId] matches the active session, sends via [env.sendActiveSessionText]
     *   without clearing unsent composer drafts or pending attachments.
     * - Otherwise promotes [RedstartTurnService] under Android's notification-action FGS exemption
     *   and sends directly to [env.activeClient] on [Dispatchers.IO], posting a retry fallback
     *   notification preserving the user's reply if the RPC fails while backgrounded.
     */
    fun dispatchFromViewModel(
        env: QuickReplyDispatchEnv,
        req: QuickReplyBroadcast,
    ): Boolean {
        if (!env.state.isConnected || env.state.isHardIncompatibleHost() || env.sendBackgroundPrompt == null) {
            return false
        }
        if (req.hostId.isNotBlank() && req.hostId != env.state.activeHostId) {
            return false
        }
        val clean = sanitizeReplyText(req.replyText) ?: return false
        if (env.state.sessionId == req.sessionId) {
            if (env.state.isLoadingSession) return false
            val ctx = ActiveQuickReplyContext(
                sessionId = req.sessionId,
                notifId = req.notifId,
                replyText = clean,
                hostId = req.hostId,
                onClearNotification = req.onClearNotification,
                onDispatchSettled = req.onDispatchSettled,
            )
            return env.sendActiveSessionText(clean, ctx)
        }
        launchBackgroundReply(env, req, clean)
        return true
    }

    private fun launchBackgroundReply(
        env: QuickReplyDispatchEnv,
        req: QuickReplyBroadcast,
        clean: String,
    ) {
        val sendPrompt = env.sendBackgroundPrompt ?: return
        val targetSession = env.state.sessions.firstOrNull { it.id == req.sessionId }
        val targetCwd = targetSession?.cwd?.takeIf { it.isNotBlank() }
            ?: env.state.cwd.takeIf { it.isNotBlank() }
        val targetTitle = targetSession?.title?.takeIf { it.isNotBlank() }
            ?: env.state.hostName.ifBlank { "Redstart" }
        val released = AtomicBoolean(false)
        val releaseCountOnce: () -> Unit = {
            if (released.compareAndSet(false, true)) {
                if (activeBackgroundReplies.updateAndGet { (it - 1).coerceAtLeast(0) } == 0) {
                    env.onBackgroundFinished()
                }
            }
        }
        // Increment BEFORE promoting RedstartTurnService so a concurrent stopTurnServiceIfIdle()
        // checking hasActiveBackgroundReplies() under stateLock cannot stop the FGS out from under us.
        activeBackgroundReplies.incrementAndGet()
        var jobOwnsCount = false
        try {
            if (!TurnActionBridge.isAppInForeground) {
                RedstartTurnService.ensureStartedIfNotWanted(
                    context = env.appContext,
                    title = targetTitle,
                    status = "Thinking…",
                    showStopAction = false,
                    allowFromNotificationAction = true,
                )
            }
            env.onBackgroundDispatched(req.sessionId)
            // Clear the source notification strictly before starting IO so a fast RPC failure
            // posting a retry fallback notification with the same notifId can never be raced away.
            req.onClearNotification()
            val succeeded = AtomicBoolean(false)
            val reported = AtomicBoolean(false)
            val reportFailureOnce: (Throwable) -> Unit = { err ->
                if (!succeeded.get() && reported.compareAndSet(false, true)) {
                    reportBackgroundReplyFailure(env, req, clean, err)
                }
            }
            val job = env.scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
                val err = runCatching { sendPrompt(req.sessionId, clean, targetCwd) }.exceptionOrNull()
                if (err == null) succeeded.set(true) else if (err is CancellationException) throw err else reportFailureOnce(err)
            }
            job.invokeOnCompletion { cause ->
                if (cause is CancellationException && !succeeded.get()) reportFailureOnce(cause)
                releaseCountOnce()
                req.onDispatchSettled()
            }
            jobOwnsCount = true
            job.start()
        } finally {
            if (!jobOwnsCount) releaseCountOnce()
        }
    }

    internal fun postQuickReplyFailureFallback(
        context: Context,
        notifId: Int,
        sessionId: String,
        replyText: String,
        err: Throwable?,
        hostId: String = "",
    ) {
        val safeErr = IntentSecurityHelper.sanitizeNotificationLine(err?.message.orEmpty())
            .ifBlank { "could not send" }
        postReconnectFallback(
            context = context, notifId = notifId, sessionId = sessionId, hostId = hostId,
            replyText = replyText, title = "Redstart · Quick reply failed",
            message = "Tap to open Redstart and retry ($safeErr).",
        )
    }

    internal fun reportActiveReplyFailureIfBackground(
        context: Context,
        qr: ActiveQuickReplyContext,
        err: Throwable?,
    ) {
        if (!TurnActionBridge.isAppInForeground) {
            postQuickReplyFailureFallback(context, qr.notifId, qr.sessionId, qr.replyText, err, qr.hostId)
        }
    }

    private fun reportBackgroundReplyFailure(
        env: QuickReplyDispatchEnv,
        req: QuickReplyBroadcast,
        clean: String,
        err: Throwable,
    ) {
        val safeErr = IntentSecurityHelper.sanitizeNotificationLine(err.message.orEmpty())
            .ifBlank { "could not send" }
        env.onBackgroundError("Quick reply failed: $safeErr")
        if (!TurnActionBridge.isAppInForeground) {
            postQuickReplyFailureFallback(env.appContext, req.notifId, req.sessionId, clean, err, req.hostId)
        }
    }
}

internal class SupersededPromptCancellationException : CancellationException("Prompt superseded")

/**
 * Tracks an in-flight active-session Quick-Reply RPC so network failures or disconnect/reconnect
 * cancellations always post at most one background retry notification preserving the user's draft,
 * while a completed RPC or user-superseded steer prompt never posts a spurious failure alert.
 */
internal class ActiveQuickReplyTracker(
    private val appContext: Context,
    private val quickReply: ActiveQuickReplyContext,
) {
    private val settled = AtomicBoolean(false)
    private val reportedFailure = AtomicBoolean(false)

    fun markSucceeded() {
        settled.set(true)
    }

    fun reportFailure(err: Throwable?) {
        if (settled.get()) return
        if (reportedFailure.compareAndSet(false, true)) {
            NotificationQuickReply.reportActiveReplyFailureIfBackground(appContext, quickReply, err)
        }
    }

    fun onJobCompleted(cause: Throwable?) {
        if (cause is CancellationException && cause !is SupersededPromptCancellationException && !settled.get()) {
            reportFailure(cause)
        }
        quickReply.onDispatchSettled()
    }
}
