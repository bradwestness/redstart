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
    var onPermissionDecision: ((requestId: ULong, optionId: String?) -> Unit)? = null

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
        synchronized(lock) {
            handlerOwner = owner
            this.onCancelTurn = onCancelTurn
            this.onPermissionDecision = onPermissionDecision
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
        onPermissionDecision = null
        true
    }

    internal fun resetForTest(defaultForeground: Boolean = true) {
        synchronized(lock) {
            startedActivities.clear()
            foregroundOverride = defaultForeground
            handlerOwner = null
            onCancelTurn = null
            onPermissionDecision = null
        }
    }
}
