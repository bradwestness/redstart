package cc.westness.redstart

import java.util.Collections
import java.util.IdentityHashMap

/**
 * Process-scoped bridge connecting [MainActivity] foreground visibility and notification action
 * broadcasts to the currently active [RedstartViewModel].
 *
 * Uses opaque per-activity tokens and ViewModel owner tokens so a finishing old [MainActivity] or
 * [RedstartViewModel] (e.g. Back-and-relaunch) cannot clobber a newer instance's foreground flag,
 * notification action handlers, or active foreground turn service.
 */
internal data class QuickReplyBroadcast(
    val sessionId: String,
    val replyText: String,
    val notifId: Int,
    val hostId: String = "",
    val agentId: String = "",
    val onDispatchSettled: () -> Unit = {},
    val onClearNotification: () -> Unit = {},
)

internal data class ActiveQuickReplyContext(
    val sessionId: String,
    val notifId: Int,
    val replyText: String,
    val hostId: String = "",
    val agentId: String = "",
    val onClearNotification: () -> Unit,
    val onDispatchSettled: () -> Unit,
)

object TurnActionBridge {
    private val lock = Any()
    private val startedActivities = Collections.newSetFromMap(IdentityHashMap<Any, Boolean>())
    private var foregroundOverride: Boolean? = true
    private var handlerOwner: Any? = null

    var isAppInForeground: Boolean
        get() = synchronized(lock) {
            foregroundOverride ?: startedActivities.isNotEmpty()
        }
        set(value) {
            synchronized(lock) {
                foregroundOverride = value
            }
        }

    @Volatile
    var onCancelTurn: (() -> Unit)? = null

    @Volatile
    internal var onCancelTurnAsync: ((onSettled: () -> Unit) -> Unit)? = null

    @Volatile
    internal var onCancelTurnForHost: ((hostId: String?, onSettled: () -> Unit) -> Unit)? = null

    @Volatile
    var onPermissionDecision: ((requestId: ULong, optionId: String?) -> Unit)? = null

    @Volatile
    internal var onPermissionDecisionAsync: ((requestId: ULong, optionId: String?, onSettled: () -> Unit) -> Unit)? = null

    @Volatile
    internal var onPermissionDecisionForHost: ((hostId: String?, requestId: ULong, optionId: String?, onSettled: () -> Unit) -> Unit)? = null

    @Volatile
    internal var onPermissionDecisionForTarget: ((hostId: String?, agentId: String?, requestId: ULong, optionId: String?, onSettled: () -> Unit) -> Unit)? = null

    @Volatile
    internal var onQuickReply: ((QuickReplyBroadcast) -> Boolean)? = null

    @Volatile
    internal var isTurnGenerating: (() -> Boolean)? = null

    @Volatile
    internal var activeHostIdProvider: (() -> String)? = null

    @Volatile
    internal var activeAgentIdProvider: (() -> String?)? = null

    fun onActivityStarted(token: Any) {
        synchronized(lock) {
            foregroundOverride = null
            startedActivities.add(token)
        }
    }

    /**
     * Marks [token] stopped. Returns `true` if the app transitioned to background (not a config
     * change and no other started activity remains).
     */
    fun onActivityStopped(token: Any, changingConfigurations: Boolean = false): Boolean = synchronized(lock) {
        startedActivities.remove(token)
        if (changingConfigurations) {
            if (startedActivities.isEmpty()) {
                foregroundOverride = true
            }
            false
        } else {
            foregroundOverride = null
            startedActivities.isEmpty()
        }
    }

    fun registerHandlers(
        owner: Any,
        onCancelTurn: () -> Unit,
        onPermissionDecision: (requestId: ULong, optionId: String?) -> Unit,
    ) {
        registerQuickReplyHandler(owner, onCancelTurn, onPermissionDecision, onQuickReply = null)
    }

    fun registerHandlers(
        owner: Any,
        onCancelTurn: () -> Unit,
        onPermissionDecision: (requestId: ULong, optionId: String?) -> Unit,
        onQuickReply: ((sessionId: String, replyText: String) -> Boolean)?,
    ) {
        registerQuickReplyHandler(
            owner = owner,
            onCancelTurn = onCancelTurn,
            onPermissionDecision = onPermissionDecision,
            onQuickReply = onQuickReply?.let { fn ->
                { req -> fn(req.sessionId, req.replyText).also { req.onDispatchSettled() } }
            },
        )
    }

    internal fun registerQuickReplyHandler(
        owner: Any,
        onCancelTurn: () -> Unit,
        onPermissionDecision: (requestId: ULong, optionId: String?) -> Unit,
        onQuickReply: ((QuickReplyBroadcast) -> Boolean)?,
    ) {
        synchronized(lock) {
            handlerOwner = owner
            this.onCancelTurn = onCancelTurn
            this.onCancelTurnAsync = { settle ->
                onCancelTurn()
                settle()
            }
            this.onCancelTurnForHost = { _, settle ->
                onCancelTurn()
                settle()
            }
            this.onPermissionDecision = onPermissionDecision
            this.onPermissionDecisionAsync = { id, opt, settle ->
                onPermissionDecision(id, opt)
                settle()
            }
            this.onPermissionDecisionForHost = { _, id, opt, settle ->
                onPermissionDecision(id, opt)
                settle()
            }
            this.onPermissionDecisionForTarget = null
            this.onQuickReply = onQuickReply
            this.isTurnGenerating = null
            this.activeAgentIdProvider = null
        }
    }

    @Suppress("LongParameterList")
    internal fun registerNotificationHandlers(
        owner: Any,
        onCancelTurn: (onSettled: () -> Unit) -> Unit,
        onPermissionDecision: (requestId: ULong, optionId: String?, onSettled: () -> Unit) -> Unit,
        onQuickReply: ((QuickReplyBroadcast) -> Boolean)?,
        isTurnGenerating: (() -> Boolean)? = null,
        activeHostIdProvider: (() -> String)? = null,
        activeAgentIdProvider: (() -> String?)? = null,
        onCancelTurnForHost: ((hostId: String?, onSettled: () -> Unit) -> Unit)? = null,
        onPermissionDecisionForHost: ((hostId: String?, requestId: ULong, optionId: String?, onSettled: () -> Unit) -> Unit)? = null,
        onPermissionDecisionForTarget: ((hostId: String?, agentId: String?, requestId: ULong, optionId: String?, onSettled: () -> Unit) -> Unit)? = null,
    ) {
        synchronized(lock) {
            handlerOwner = owner
            this.onCancelTurn = { onCancelTurn {} }
            this.onCancelTurnAsync = onCancelTurn
            this.onCancelTurnForHost = onCancelTurnForHost ?: { _, settle -> onCancelTurn(settle) }
            this.onPermissionDecision = { id, opt -> onPermissionDecision(id, opt) {} }
            this.onPermissionDecisionAsync = onPermissionDecision
            this.onPermissionDecisionForHost = onPermissionDecisionForHost
                ?: { _, id, opt, settle -> onPermissionDecision(id, opt, settle) }
            this.onPermissionDecisionForTarget = onPermissionDecisionForTarget
            this.onQuickReply = onQuickReply
            this.isTurnGenerating = isTurnGenerating
            this.activeHostIdProvider = activeHostIdProvider
            this.activeAgentIdProvider = activeAgentIdProvider
        }
    }

    /**
     * Unregisters handlers only if [owner] is still the active owner.
     * Returns `true` if [owner] was still active (safe to tear down the turn foreground service).
     */
    fun unregisterHandlers(owner: Any): Boolean = synchronized(lock) {
        if (handlerOwner !== owner) return false
        handlerOwner = null
        onCancelTurn = null
        onCancelTurnAsync = null
        onCancelTurnForHost = null
        onPermissionDecision = null
        onPermissionDecisionAsync = null
        onPermissionDecisionForHost = null
        onPermissionDecisionForTarget = null
        onQuickReply = null
        isTurnGenerating = null
        activeHostIdProvider = null
        activeAgentIdProvider = null
        true
    }

    internal fun resetForTest(defaultForeground: Boolean = true) {
        synchronized(lock) {
            startedActivities.clear()
            foregroundOverride = defaultForeground
            handlerOwner = null
            onCancelTurn = null
            onCancelTurnAsync = null
            onCancelTurnForHost = null
            onPermissionDecision = null
            onPermissionDecisionAsync = null
            onPermissionDecisionForHost = null
            onPermissionDecisionForTarget = null
            onQuickReply = null
            isTurnGenerating = null
            activeHostIdProvider = null
            activeAgentIdProvider = null
        }
    }
}
