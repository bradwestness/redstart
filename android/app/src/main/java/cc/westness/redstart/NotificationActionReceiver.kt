package cc.westness.redstart

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import java.util.concurrent.atomic.AtomicBoolean

class NotificationActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        try {
            when (intent.action) {
                RedstartNotifications.ACTION_STOP_TURN -> handleStopTurn(context)
                NotificationQuickReply.ACTION_QUICK_REPLY -> {
                    NotificationQuickReply.handleReceiverBroadcast(this, context, intent)
                }
                RedstartNotifications.ACTION_PERMISSION_APPROVE -> handlePermissionAction(context, intent, approve = true)
                RedstartNotifications.ACTION_PERMISSION_DENY -> handlePermissionAction(context, intent, approve = false)
            }
        } catch (_: RuntimeException) {
            // Ignore malformed or unparcelable Intent extras/ClipData (e.g. BadParcelableException).
        }
    }

    private fun handleStopTurn(context: Context) {
        if (IntentSecurityHelper.isActionBlockedByLockscreen(context)) return
        val stopFgsIfIdle = {
            RedstartTurnService.stopIf(context) {
                !NotificationQuickReply.hasActiveBackgroundReplies() &&
                    TurnActionBridge.isTurnGenerating?.invoke() != true
            }
            Unit
        }
        val asyncHandler = TurnActionBridge.onCancelTurnAsync
        if (asyncHandler == null) {
            TurnActionBridge.onCancelTurn?.invoke()
            stopFgsIfIdle()
            return
        }
        runGoAsync(
            receiver = this,
            onTimeout = stopFgsIfIdle,
        ) { settleOnce ->
            asyncHandler {
                stopFgsIfIdle()
                settleOnce()
            }
        }
    }

    private fun handlePermissionAction(context: Context, intent: Intent, approve: Boolean) {
        if (IntentSecurityHelper.isActionBlockedByLockscreen(context)) return
        if (!intent.hasExtra(RedstartNotifications.EXTRA_REQUEST_ID)) return
        val uId = intent.getLongExtra(RedstartNotifications.EXTRA_REQUEST_ID, 0L).toULong()
        val optionId = if (approve) intent.getStringExtra(RedstartNotifications.EXTRA_OPTION_ID) else null
        val asyncHandler = TurnActionBridge.onPermissionDecisionAsync
        if (asyncHandler != null) {
            RedstartNotifications.dismissPermissionNotification(context, uId)
            runGoAsync(this) { settleOnce ->
                asyncHandler(uId, optionId, settleOnce)
            }
            return
        }
        val legacyHandler = TurnActionBridge.onPermissionDecision ?: return
        RedstartNotifications.dismissPermissionNotification(context, uId)
        legacyHandler.invoke(uId, optionId)
    }

    companion object {
        internal fun runGoAsync(
            receiver: BroadcastReceiver,
            timeoutMs: Long = NotificationQuickReply.GO_ASYNC_TIMEOUT_MS,
            onTimeout: () -> Unit = {},
            block: (settleOnce: () -> Unit) -> Unit,
        ) {
            val pendingResult = runCatching { receiver.goAsync() }.getOrNull()
            val finished = AtomicBoolean(false)
            val mainHandler = Handler(Looper.getMainLooper())
            val finishOnTimeout = Runnable {
                if (finished.compareAndSet(false, true)) {
                    runCatching { onTimeout() }
                    runCatching { pendingResult?.finish() }
                }
            }
            if (pendingResult != null) {
                mainHandler.postDelayed(finishOnTimeout, timeoutMs)
            }
            val settleOnce: () -> Unit = {
                mainHandler.removeCallbacks(finishOnTimeout)
                if (finished.compareAndSet(false, true)) {
                    runCatching { pendingResult?.finish() }
                }
            }
            try {
                block(settleOnce)
            } catch (_: RuntimeException) {
                settleOnce()
            }
        }
    }
}
