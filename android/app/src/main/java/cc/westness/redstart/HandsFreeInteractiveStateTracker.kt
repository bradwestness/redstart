package cc.westness.redstart

private const val MAX_VOICE_ELICITATION_RETRIES = 2

internal sealed interface InteractiveChangeAction {
    data object NoOp : InteractiveChangeAction
    data class Cleared(val wasSpeakingPrompt: Boolean, val wasActiveElicitation: Boolean) : InteractiveChangeAction
    data class Announce(val plan: HandsFreeInteractivePlan, val planGen: Long) : InteractiveChangeAction
}

internal data class UnrecognizedAnswerResult(
    val demotedToScreenOnly: Boolean,
    val planGen: Long,
)

internal sealed interface SpokenAnswerLookup {
    data object NotApplicable : SpokenAnswerLookup
    data object UnannouncedPending : SpokenAnswerLookup
    data object DropStale : SpokenAnswerLookup
    data class Ready(val plan: HandsFreeInteractivePlan, val planGen: Long) : SpokenAnswerLookup
}

/**
 * Thread-safe state machine tracking Hands-Free Mode v2 spoken permissions & elicitations across
 * session switches, silent snapshot refreshes, pauses, barge-in interruptions, and retries.
 *
 * Keyed strictly by canonical protocol identity (`p:<requestId>` / `e:<requestIdJson>`) and
 * bound to `trackedSessionId` and monotonic `activePlanGen` so stale transcripts or silent
 * snapshot ID churn can never misroute or auto-approve an unheard interactive request.
 */
internal class HandsFreeInteractiveStateTracker {
    private val lock = Any()
    private var trackedSessionId: String? = null
    private var announcedItemKey: String? = null
    private var screenOnlyItemKey: String? = null
    private var activePlan: HandsFreeInteractivePlan? = null
    private var activePlanGen: Long = 0L
    private var listeningForPlanGen: Long = 0L
    private var retryCount: Int = 0
    private var awaitingVoiceAnswer: Boolean = false
    private var speakingElicitationPrompt: Boolean = false

    fun resetForSession(sessionId: String?) = synchronized(lock) {
        clearLocked()
        trackedSessionId = sessionId
    }

    fun clearAnnouncement() = synchronized(lock) { clearLocked() }

    fun clearPlanIfGen(planGen: Long) = synchronized(lock) {
        if (activePlanGen == planGen) clearLocked()
    }

    fun clearAnnouncementForLifecyclePause(): Boolean = synchronized(lock) {
        val shouldStopSpeech = speakingElicitationPrompt || activePlan != null
        clearLocked()
        shouldStopSpeech
    }

    fun markPaused() = synchronized(lock) {
        if (speakingElicitationPrompt) {
            clearLocked()
        } else {
            activePlanGen += 1L
            listeningForPlanGen = 0L
        }
    }

    fun isPlanCurrentForAnnouncement(
        cur: RedstartUiState,
        planGen: Long,
        isAppInForeground: Boolean,
    ): Boolean = synchronized(lock) {
        isPlanCurrentLocked(cur, planGen, isAppInForeground)
    }

    fun setSpeakingPrompt(
        planGen: Long,
        cur: RedstartUiState,
        isAppInForeground: Boolean,
        speaking: Boolean,
    ): Boolean = synchronized(lock) {
        val current = activePlan != null && isPlanCurrentLocked(cur, planGen, isAppInForeground)
        if (!current) return@synchronized false
        speakingElicitationPrompt = speaking
        true
    }

    fun hasAnnouncedActivePlanForLatest(items: List<TimelineItem>, sessionId: String?): Boolean = synchronized(lock) {
        val latest = HandsFreeVoiceElicitation.latestUnresolvedInteractiveItem(items) ?: return@synchronized false
        val latestKey = HandsFreeVoiceElicitation.interactiveItemKey(latest) ?: return@synchronized false
        val plan = activePlan
        sessionId == trackedSessionId &&
            announcedItemKey == latestKey &&
            plan != null &&
            plan.itemKey == latestKey &&
            awaitingVoiceAnswer
    }

    fun tryResumeAwaitingAnswerOnUnpause(cur: RedstartUiState): Boolean = synchronized(lock) {
        val plan = activePlan
        val canResume = cur.sessionId == trackedSessionId &&
            plan != null &&
            awaitingVoiceAnswer &&
            isItemUnresolved(cur.items, plan.itemKey)
        if (canResume) speakingElicitationPrompt = false
        canResume
    }

    fun onPrepareForListening(cur: RedstartUiState, isAppInForeground: Boolean) = synchronized(lock) {
        speakingElicitationPrompt = false
        val plan = activePlan
        listeningForPlanGen = if (
            isAppInForeground &&
            cur.isHandsFreeMode &&
            plan != null &&
            awaitingVoiceAnswer &&
            cur.sessionId == trackedSessionId &&
            isItemUnresolved(cur.items, plan.itemKey)
        ) {
            activePlanGen
        } else {
            0L
        }
    }

    fun onSpeechDrained(cur: RedstartUiState): Boolean = synchronized(lock) {
        speakingElicitationPrompt = false
        val plan = activePlan
        cur.isHandsFreeMode &&
            !cur.handsFreeModePaused &&
            cur.sessionId == trackedSessionId &&
            awaitingVoiceAnswer &&
            plan != null &&
            isItemUnresolved(cur.items, plan.itemKey)
    }

    fun shouldAutoRelisten(cur: RedstartUiState, items: List<TimelineItem>): Boolean = synchronized(lock) {
        val plan = activePlan
        cur.isHandsFreeMode &&
            !cur.handsFreeModePaused &&
            cur.sessionId == trackedSessionId &&
            awaitingVoiceAnswer &&
            !speakingElicitationPrompt &&
            plan != null &&
            isItemUnresolved(items, plan.itemKey)
    }

    fun isAwaitingVoiceAnswerSilently(cur: RedstartUiState): Boolean = synchronized(lock) {
        if (!hasUnresolvedInteractiveItem(cur.items)) return@synchronized false
        val plan = activePlan
        val speakingCurrent = speakingElicitationPrompt &&
            cur.sessionId == trackedSessionId &&
            plan != null &&
            isItemUnresolved(cur.items, plan.itemKey)
        !speakingCurrent
    }

    fun isScreenOnlyBlocking(items: List<TimelineItem>, sessionId: String?): Boolean {
        val cachedBlocking = synchronized(lock) {
            val blockedKey = screenOnlyItemKey
            blockedKey != null && sessionId == trackedSessionId && isItemUnresolved(items, blockedKey)
        }
        if (cachedBlocking) return true
        val latest = HandsFreeVoiceElicitation.latestUnresolvedInteractiveItem(items) ?: return false
        return HandsFreeVoiceElicitation.classify(latest) is HandsFreeInteractivePlan.ScreenOnly
    }

    fun computeInteractiveChange(
        cur: RedstartUiState,
        items: List<TimelineItem>,
        sessionId: String?,
        isAppInForeground: Boolean,
    ): InteractiveChangeAction = synchronized(lock) {
        if (sessionId != trackedSessionId) {
            clearLocked()
            trackedSessionId = sessionId
        }
        val latest = HandsFreeVoiceElicitation.latestUnresolvedInteractiveItem(items)
        if (latest == null) {
            val wasSpeakingPrompt = speakingElicitationPrompt
            val wasActive = activePlan != null || awaitingVoiceAnswer || speakingElicitationPrompt
            clearLocked()
            return@synchronized if (wasSpeakingPrompt || wasActive) {
                InteractiveChangeAction.Cleared(wasSpeakingPrompt, wasActive)
            } else {
                InteractiveChangeAction.NoOp
            }
        }
        val latestKey = HandsFreeVoiceElicitation.interactiveItemKey(latest)
            ?: return@synchronized InteractiveChangeAction.NoOp
        if (latestKey == announcedItemKey || cur.handsFreeModePaused || !isAppInForeground) {
            return@synchronized InteractiveChangeAction.NoOp
        }
        val plan = HandsFreeVoiceElicitation.classify(latest)
            ?: return@synchronized InteractiveChangeAction.NoOp
        val planGen = installPlanLocked(latestKey, plan)
        InteractiveChangeAction.Announce(plan, planGen)
    }

    fun lookupPlanForSpokenAnswer(cur: RedstartUiState, items: List<TimelineItem>): SpokenAnswerLookup =
        synchronized(lock) {
            val pending = activePlan
            if (pending == null) {
                return@synchronized if (hasUnresolvedInteractiveItem(items)) {
                    SpokenAnswerLookup.UnannouncedPending
                } else {
                    SpokenAnswerLookup.NotApplicable
                }
            }
            if (cur.sessionId != trackedSessionId || !isItemUnresolved(items, pending.itemKey)) {
                clearLocked()
                return@synchronized if (hasUnresolvedInteractiveItem(items)) {
                    SpokenAnswerLookup.UnannouncedPending
                } else {
                    SpokenAnswerLookup.NotApplicable
                }
            }
            if (speakingElicitationPrompt || listeningForPlanGen != activePlanGen) {
                return@synchronized SpokenAnswerLookup.DropStale
            }
            SpokenAnswerLookup.Ready(pending, activePlanGen)
        }

    fun markPlanResolved(expectedItemKey: String, expectedPlanGen: Long, cur: RedstartUiState): Boolean =
        synchronized(lock) {
            if (!isSpokenAnswerTargetCurrentLocked(cur, expectedItemKey, expectedPlanGen)) {
                return@synchronized false
            }
            activePlan = null
            activePlanGen += 1L
            awaitingVoiceAnswer = false
            speakingElicitationPrompt = false
            retryCount = 0
            listeningForPlanGen = 0L
            true
        }

    fun markRepeatPrompt(expectedItemKey: String, expectedPlanGen: Long, cur: RedstartUiState): Long? =
        synchronized(lock) {
            if (!isSpokenAnswerTargetCurrentLocked(cur, expectedItemKey, expectedPlanGen)) {
                return@synchronized null
            }
            retryCount = 0
            awaitingVoiceAnswer = true
            speakingElicitationPrompt = true
            activePlanGen += 1L
            listeningForPlanGen = 0L
            activePlanGen
        }

    /** Records an unrecognized voice answer; indicates if retries are exhausted and item demotes to ScreenOnly. */
    fun recordUnrecognizedAnswer(
        expectedItemKey: String,
        expectedPlanGen: Long,
        cur: RedstartUiState,
    ): UnrecognizedAnswerResult? = synchronized(lock) {
        if (!isSpokenAnswerTargetCurrentLocked(cur, expectedItemKey, expectedPlanGen)) {
            return@synchronized null
        }
        retryCount += 1
        activePlanGen += 1L
        listeningForPlanGen = 0L
        if (retryCount > MAX_VOICE_ELICITATION_RETRIES) {
            activePlan = null
            awaitingVoiceAnswer = false
            speakingElicitationPrompt = false
            screenOnlyItemKey = expectedItemKey
            UnrecognizedAnswerResult(demotedToScreenOnly = true, planGen = activePlanGen)
        } else {
            awaitingVoiceAnswer = true
            speakingElicitationPrompt = true
            UnrecognizedAnswerResult(demotedToScreenOnly = false, planGen = activePlanGen)
        }
    }

    fun markBargeInIfInterruptingElicitation(cur: RedstartUiState): Boolean = synchronized(lock) {
        val plan = activePlan
        val pending = plan != null && cur.sessionId == trackedSessionId && isItemUnresolved(cur.items, plan.itemKey)
        if (pending) {
            speakingElicitationPrompt = false
            awaitingVoiceAnswer = true
        }
        pending
    }

    fun recoverDroppedSpeechIfNeeded(
        cur: RedstartUiState,
        hasActiveSpeech: Boolean,
        handoffInProgress: Boolean,
        announcingPrompt: Boolean = false,
    ): Boolean = synchronized(lock) {
        if (announcingPrompt ||
            !speakingElicitationPrompt ||
            cur.isSpeaking ||
            hasActiveSpeech ||
            cur.handsFreeModePaused ||
            cur.isListening ||
            handoffInProgress
        ) {
            return@synchronized false
        }
        speakingElicitationPrompt = false
        val plan = activePlan
        cur.isHandsFreeMode &&
            cur.sessionId == trackedSessionId &&
            awaitingVoiceAnswer &&
            plan != null &&
            isItemUnresolved(cur.items, plan.itemKey)
    }

    private fun isSpokenAnswerTargetCurrentLocked(
        cur: RedstartUiState,
        expectedItemKey: String,
        expectedPlanGen: Long,
    ): Boolean = cur.isHandsFreeMode &&
        !cur.handsFreeModePaused &&
        cur.sessionId == trackedSessionId &&
        activePlan?.itemKey == expectedItemKey &&
        activePlanGen == expectedPlanGen &&
        listeningForPlanGen == expectedPlanGen &&
        !speakingElicitationPrompt &&
        isItemUnresolved(cur.items, expectedItemKey)

    private fun isPlanCurrentLocked(
        cur: RedstartUiState,
        planGen: Long,
        isAppInForeground: Boolean,
    ): Boolean {
        if (!cur.isHandsFreeMode || cur.handsFreeModePaused || !isAppInForeground) return false
        if (cur.sessionId != trackedSessionId || planGen != activePlanGen) return false
        val plan = activePlan
        return if (plan != null) {
            awaitingVoiceAnswer && isItemUnresolved(cur.items, plan.itemKey)
        } else {
            val blockedKey = screenOnlyItemKey
            blockedKey != null && isItemUnresolved(cur.items, blockedKey)
        }
    }

    private fun installPlanLocked(latestKey: String, plan: HandsFreeInteractivePlan): Long {
        announcedItemKey = latestKey
        retryCount = 0
        listeningForPlanGen = 0L
        activePlanGen += 1L
        if (plan is HandsFreeInteractivePlan.ScreenOnly) {
            activePlan = null
            screenOnlyItemKey = latestKey
            awaitingVoiceAnswer = false
            speakingElicitationPrompt = false
        } else {
            activePlan = plan
            screenOnlyItemKey = null
            awaitingVoiceAnswer = true
            speakingElicitationPrompt = true
        }
        return activePlanGen
    }

    private fun clearLocked() {
        announcedItemKey = null
        screenOnlyItemKey = null
        activePlan = null
        activePlanGen += 1L
        retryCount = 0
        awaitingVoiceAnswer = false
        speakingElicitationPrompt = false
        listeningForPlanGen = 0L
    }

    private fun isItemUnresolved(items: List<TimelineItem>, itemKey: String): Boolean =
        items.any { item ->
            HandsFreeVoiceElicitation.interactiveItemKey(item) == itemKey &&
                when (item) {
                    is TimelineItem.Permission -> item.resolvedLabel == null
                    is TimelineItem.Elicitation -> item.resolvedLabel == null
                    else -> false
                }
        }
}
