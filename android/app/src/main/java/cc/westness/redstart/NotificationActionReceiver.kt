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
                RedstartNotifications.ACTION_STOP_TURN -> handleStopTurn(context, intent)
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

    private fun isHostMismatch(intent: Intent): Boolean {
        val targetHost = intent.getStringExtra(RedstartNotifications.EXTRA_HOST_ID)?.trim().orEmpty()
        if (targetHost.isEmpty()) return false
        val activeHost = TurnActionBridge.activeHostIdProvider?.invoke()?.trim().orEmpty()
        return activeHost.isEmpty() || targetHost != activeHost
    }

    private fun isAgentMismatch(intent: Intent): Boolean {
        val targetAgent = intent.getStringExtra(RedstartNotifications.EXTRA_AGENT_ID)?.trim().orEmpty()
        if (targetAgent.isEmpty()) return false
        if (!ServerUrlResolver.isValidAgentSegment(targetAgent)) return true
        val activeAgent = TurnActionBridge.activeAgentIdProvider?.invoke()?.trim().orEmpty()
        return activeAgent.isEmpty() || !targetAgent.equals(activeAgent, ignoreCase = true)
    }

    private fun handleStopTurn(context: Context, intent: Intent) {
        if (IntentSecurityHelper.isActionBlockedByLockscreen(context)) return
        if (isHostMismatch(intent) || isAgentMismatch(intent)) return
        val targetHost = intent.getStringExtra(RedstartNotifications.EXTRA_HOST_ID)?.trim()?.takeIf { it.isNotEmpty() }
        val stopFgsIfIdle = {
            RedstartTurnService.stopIf(context) {
                !NotificationQuickReply.hasActiveBackgroundReplies() &&
                    TurnActionBridge.isTurnGenerating?.invoke() != true
            }
            Unit
        }
        val hostAsyncHandler = TurnActionBridge.onCancelTurnForHost
        val asyncHandler = TurnActionBridge.onCancelTurnAsync
        if (hostAsyncHandler == null && asyncHandler == null) {
            TurnActionBridge.onCancelTurn?.invoke()
            stopFgsIfIdle()
            return
        }
        runGoAsync(
            receiver = this,
            onTimeout = stopFgsIfIdle,
        ) { settleOnce ->
            val onDone = {
                stopFgsIfIdle()
                settleOnce()
            }
            if (hostAsyncHandler != null) hostAsyncHandler(targetHost, onDone) else asyncHandler?.invoke(onDone)
        }
    }

    private fun handlePermissionAction(context: Context, intent: Intent, approve: Boolean) {
        if (IntentSecurityHelper.isActionBlockedByLockscreen(context)) return
        if (!intent.hasExtra(RedstartNotifications.EXTRA_REQUEST_ID)) return
        if (isHostMismatch(intent) || isAgentMismatch(intent)) return
        val targetHost = intent.getStringExtra(RedstartNotifications.EXTRA_HOST_ID)?.trim()?.takeIf { it.isNotEmpty() }
        val targetAgent = ServerUrlResolver.sanitizeAgentId(intent.getStringExtra(RedstartNotifications.EXTRA_AGENT_ID))
        val uId = intent.getLongExtra(RedstartNotifications.EXTRA_REQUEST_ID, 0L).toULong()
        val optionId = if (approve) intent.getStringExtra(RedstartNotifications.EXTRA_OPTION_ID) else null
        val targetAsyncHandler = TurnActionBridge.onPermissionDecisionForTarget
        if (targetAsyncHandler != null) {
            RedstartNotifications.dismissPermissionNotification(context, uId, targetHost, targetAgent)
            runGoAsync(this) { settleOnce ->
                targetAsyncHandler(targetHost, targetAgent, uId, optionId, settleOnce)
            }
            return
        }
        val hostAsyncHandler = TurnActionBridge.onPermissionDecisionForHost
        if (hostAsyncHandler != null) {
            RedstartNotifications.dismissPermissionNotification(context, uId, targetHost, targetAgent)
            runGoAsync(this) { settleOnce ->
                hostAsyncHandler(targetHost, uId, optionId, settleOnce)
            }
            return
        }
        val asyncHandler = TurnActionBridge.onPermissionDecisionAsync
        if (asyncHandler != null) {
            RedstartNotifications.dismissPermissionNotification(context, uId, targetHost, targetAgent)
            runGoAsync(this) { settleOnce ->
                asyncHandler(uId, optionId, settleOnce)
            }
            return
        }
        val legacyHandler = TurnActionBridge.onPermissionDecision ?: return
        RedstartNotifications.dismissPermissionNotification(context, uId, targetHost, targetAgent)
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
