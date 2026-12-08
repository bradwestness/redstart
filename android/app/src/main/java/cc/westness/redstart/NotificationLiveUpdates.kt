package cc.westness.redstart

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.graphics.drawable.Icon
import android.os.Build
import android.os.Bundle
import androidx.annotation.DrawableRes
import androidx.annotation.RequiresApi
import androidx.core.app.NotificationCompat
import java.util.Locale

internal enum class RedstartStatusBarState {
    ACTIVE_TURN,
    ACTIVE_DOWNLOAD,
    DOWNLOAD_DONE,
    AWAITING_INPUT,
    TURN_READY,
    BACKGROUND_PTY,
}

internal data class OngoingTurnNotificationSpec(
    val channelId: String,
    val sessionTitle: String,
    val statusText: String,
    val openPending: PendingIntent,
    val stopPending: PendingIntent?,
    val publicVersion: Notification,
    val promoteLiveUpdate: Boolean = false,
)

internal data class OngoingDownloadNotificationSpec(
    val channelId: String,
    val title: String,
    val text: String,
    val percent: Int?,
    val openPending: PendingIntent,
    val cancelLabel: String,
    val cancelPending: PendingIntent,
    val publicVersion: Notification,
)

internal object NotificationLiveUpdates {
    const val EXTRA_REQUEST_PROMOTED_ONGOING = "android.requestPromotedOngoing"
    const val MAX_CHIP_TEXT_CHARS = 7

    @DrawableRes
    fun statusBarIconRes(state: RedstartStatusBarState): Int = when (state) {
        RedstartStatusBarState.ACTIVE_TURN -> R.drawable.ic_stat_redstart_turn
        RedstartStatusBarState.ACTIVE_DOWNLOAD -> R.drawable.ic_stat_download
        RedstartStatusBarState.DOWNLOAD_DONE -> R.drawable.ic_stat_download_done
        RedstartStatusBarState.AWAITING_INPUT -> R.drawable.ic_stat_attention
        RedstartStatusBarState.TURN_READY -> R.drawable.ic_stat_redstart_turn
        RedstartStatusBarState.BACKGROUND_PTY -> R.drawable.ic_stat_terminal
    }

    /**
     * Creates a silent notification channel at the requested [importance] (no sound, vibration,
     * lights, or launcher badge) and deletes any superseded [legacyChannelIds].
     */
    fun createSilentOngoingChannel(
        nm: NotificationManager,
        channelId: String,
        name: String,
        description: String,
        importance: Int = NotificationManager.IMPORTANCE_DEFAULT,
        legacyChannelIds: List<String> = emptyList(),
    ) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val channel = NotificationChannel(
            channelId,
            name,
            importance,
        ).apply {
            this.description = description
            setSound(null, null)
            enableVibration(false)
            enableLights(false)
            setShowBadge(false)
            lockscreenVisibility = Notification.VISIBILITY_PRIVATE
        }
        nm.createNotificationChannel(channel)
        for (legacyId in legacyChannelIds) {
            if (legacyId.isNotBlank() && legacyId != channelId) {
                runCatching { nm.deleteNotificationChannel(legacyId) }
            }
        }
    }

    fun ensureActiveTurnChannels(
        nm: NotificationManager,
        lowImportanceChannelId: String,
        attentionChannelId: String,
        legacyChannelIds: List<String>,
    ) {
        createSilentOngoingChannel(
            nm = nm,
            channelId = lowImportanceChannelId,
            name = "Active Agent Turns",
            description = "Keeps active agent turns running quietly in the shade without status bar clutter.",
            importance = NotificationManager.IMPORTANCE_LOW,
            legacyChannelIds = legacyChannelIds,
        )
        createSilentOngoingChannel(
            nm = nm,
            channelId = attentionChannelId,
            name = "Active Turn Input Needed",
            description = "Surfaces ongoing turns in the status bar when an agent needs input, approval, or elicitation.",
            importance = NotificationManager.IMPORTANCE_DEFAULT,
        )
    }

    fun canPostPromotedNotifications(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.BAKLAVA) return false
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return false
        return runCatching { nm.canPostPromotedNotifications() }.getOrDefault(false)
    }

    fun resolveOngoingTurnIconState(statusText: String): RedstartStatusBarState {
        val low = statusText.trim().lowercase(Locale.US)
        if (low.startsWith("running ")) return RedstartStatusBarState.ACTIVE_TURN
        return if (
            low.contains("wait") ||
            low.contains("approv") ||
            low.contains("input") ||
            low.contains("answer") ||
            low.contains("elicit")
        ) {
            RedstartStatusBarState.AWAITING_INPUT
        } else {
            RedstartStatusBarState.ACTIVE_TURN
        }
    }

    fun pendingInteractiveTurnStatus(items: List<TimelineItem>): String? {
        val lastUserIdx = items.indexOfLast { it is TimelineItem.Chat && it.sender == "You" }
        for (index in items.indices) {
            when (val item = items[index]) {
                is TimelineItem.Permission -> if (item.resolvedLabel == null) return "Waiting for approval…"
                is TimelineItem.Elicitation -> if (item.resolvedLabel == null) return "Waiting for input…"
                is TimelineItem.Tool -> if (index > lastUserIdx && isPendingQuestionTool(item)) return "Waiting for your answer…"
                else -> Unit
            }
        }
        return null
    }

    private fun isPendingQuestionTool(item: TimelineItem.Tool): Boolean {
        if (!isAskQuestionToolTitle(item.title)) return false
        val status = item.status.trim().lowercase(Locale.US)
        return status.isEmpty() || status == "in_progress" || status == "pending"
    }

    fun resolveToolTurnActivity(
        existingTitle: String?,
        existingStatus: String?,
        eventTitle: String,
        eventStatus: String,
    ): String? {
        val effectiveTitle = eventTitle.ifBlank { existingTitle?.takeIf { it.isNotBlank() } ?: "Tool call" }
        val effectiveStatus = eventStatus.ifBlank { existingStatus?.takeIf { it.isNotBlank() } ?: "in_progress" }
        if (isAskQuestionToolTitle(effectiveTitle) && (effectiveStatus == "in_progress" || effectiveStatus == "pending")) {
            return "Waiting for your answer…"
        }
        return AgentDialectHelpers.resolveToolCallActivity(existingTitle, eventTitle, eventStatus)
    }

    fun resolveTurnStatusAfterInteractiveChange(items: List<TimelineItem>, activityLabel: String?): String {
        pendingInteractiveTurnStatus(items)?.let { return it }
        val label = activityLabel?.trim().orEmpty()
        return if (label.isEmpty() || resolveOngoingTurnIconState(label) == RedstartStatusBarState.AWAITING_INPUT) {
            "Working…"
        } else {
            label
        }
    }

    fun formatTurnChipText(statusText: String): String {
        val low = statusText.trim().lowercase(Locale.US)
        return when {
            resolveOngoingTurnIconState(statusText) == RedstartStatusBarState.AWAITING_INPUT -> "Input"
            low.contains("think") -> "Think"
            low.contains("steer") -> "Steer"
            low.contains("speak") -> "Speak"
            low.contains("tool") || low.contains("run") || low.contains("exec") -> "Tool"
            low.contains("respond") || low.contains("stream") || low.contains("writ") || low.contains("reply") -> "Reply"
            else -> "Live"
        }.take(MAX_CHIP_TEXT_CHARS)
    }

    fun formatDownloadChipText(percent: Int?): String =
        if (percent != null) "${percent.coerceIn(0, 100)}%" else "DL…"

    fun buildOngoingTurnNotification(context: Context, spec: OngoingTurnNotificationSpec): Notification {
        val safeTitle = IntentSecurityHelper.sanitizeNotificationLine(spec.sessionTitle).ifBlank { "Redstart" }
        val safeStatus = IntentSecurityHelper.sanitizeNotificationLine(spec.statusText).ifBlank { "Working…" }
        val iconState = resolveOngoingTurnIconState(safeStatus)
        val iconRes = statusBarIconRes(iconState)
        val shouldPromote = spec.promoteLiveUpdate && iconState == RedstartStatusBarState.AWAITING_INPUT
        val normalized = spec.copy(sessionTitle = safeTitle, statusText = safeStatus, promoteLiveUpdate = shouldPromote)
        if (shouldPromote && Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA) {
            return buildPromotedTurnApi36(context, normalized, iconRes)
        }
        val priority = if (shouldPromote) NotificationCompat.PRIORITY_DEFAULT else NotificationCompat.PRIORITY_LOW
        val builder = NotificationCompat.Builder(context, normalized.channelId)
            .setSmallIcon(iconRes)
            .setContentTitle(normalized.sessionTitle)
            .setContentText(normalized.statusText)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setContentIntent(normalized.openPending)
            .setCategory(
                if (normalized.stopPending != null) NotificationCompat.CATEGORY_PROGRESS else NotificationCompat.CATEGORY_SERVICE,
            )
            .setPriority(priority)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(normalized.publicVersion)

        normalized.stopPending?.let { stop ->
            builder.addAction(
                NotificationCompat.Action.Builder(android.R.drawable.ic_media_pause, "Stop", stop)
                    .setAuthenticationRequired(true)
                    .build(),
            )
        }
        return builder.build()
    }

    fun buildOngoingDownloadNotification(context: Context, spec: OngoingDownloadNotificationSpec): Notification {
        val normalized = spec.copy(
            title = IntentSecurityHelper.sanitizeNotificationLine(spec.title).ifBlank { "Downloading file…" },
            text = IntentSecurityHelper.sanitizeNotificationLine(spec.text).ifBlank { "Starting download…" },
        )
        val iconRes = statusBarIconRes(RedstartStatusBarState.ACTIVE_DOWNLOAD)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.BAKLAVA) {
            return buildPromotedDownloadApi36(context, normalized, iconRes)
        }
        return NotificationCompat.Builder(context, normalized.channelId)
            .setSmallIcon(iconRes)
            .setContentTitle(normalized.title)
            .setContentText(normalized.text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setProgress(100, normalized.percent?.coerceIn(0, 100) ?: 0, normalized.percent == null)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(normalized.publicVersion)
            .setContentIntent(normalized.openPending)
            .addAction(
                NotificationCompat.Action.Builder(
                    android.R.drawable.ic_menu_close_clear_cancel,
                    normalized.cancelLabel,
                    normalized.cancelPending,
                ).setAuthenticationRequired(true).build(),
            )
            .build()
    }

    @RequiresApi(Build.VERSION_CODES.BAKLAVA)
    private fun buildPromotedTurnApi36(
        context: Context,
        spec: OngoingTurnNotificationSpec,
        @DrawableRes iconRes: Int,
    ): Notification {
        val builder = Notification.Builder(context, spec.channelId)
            .setSmallIcon(iconRes)
            .setContentTitle(spec.sessionTitle)
            .setContentText(spec.statusText)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setAutoCancel(false)
            .setContentIntent(spec.openPending)
            .setCategory(if (spec.stopPending != null) Notification.CATEGORY_PROGRESS else Notification.CATEGORY_SERVICE)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(spec.publicVersion)
            .setShortCriticalText(formatTurnChipText(spec.statusText))
            .addExtras(Bundle().apply { putBoolean(EXTRA_REQUEST_PROMOTED_ONGOING, true) })

        spec.stopPending?.let { stop ->
            builder.setStyle(Notification.ProgressStyle().setProgressIndeterminate(true))
            val stopAction = Notification.Action.Builder(
                Icon.createWithResource(context, android.R.drawable.ic_media_pause),
                "Stop",
                stop,
            ).setAuthenticationRequired(true).build()
            builder.addAction(stopAction)
        }
        return builder.build()
    }

    @RequiresApi(Build.VERSION_CODES.BAKLAVA)
    private fun buildPromotedDownloadApi36(
        context: Context,
        spec: OngoingDownloadNotificationSpec,
        @DrawableRes iconRes: Int,
    ): Notification {
        val progressStyle = Notification.ProgressStyle().apply {
            if (spec.percent != null) {
                addProgressSegment(Notification.ProgressStyle.Segment(100))
                setProgress(spec.percent.coerceIn(0, 100))
            } else {
                setProgressIndeterminate(true)
            }
        }
        val cancelAction = Notification.Action.Builder(
            Icon.createWithResource(context, android.R.drawable.ic_menu_close_clear_cancel),
            spec.cancelLabel,
            spec.cancelPending,
        ).setAuthenticationRequired(true).build()

        return Notification.Builder(context, spec.channelId)
            .setSmallIcon(iconRes)
            .setContentTitle(spec.title)
            .setContentText(spec.text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setAutoCancel(false)
            .setContentIntent(spec.openPending)
            .setCategory(Notification.CATEGORY_PROGRESS)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(spec.publicVersion)
            .setShortCriticalText(formatDownloadChipText(spec.percent))
            .setStyle(progressStyle)
            .addExtras(Bundle().apply { putBoolean(EXTRA_REQUEST_PROMOTED_ONGOING, true) })
            .addAction(cancelAction)
            .build()
    }
}
