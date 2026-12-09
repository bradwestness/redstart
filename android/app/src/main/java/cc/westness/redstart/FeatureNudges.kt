package cc.westness.redstart

import android.content.SharedPreferences
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Rect
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

enum class NudgeId(val prefKey: String) {
    DRIVING_MODE("tip_driving_mode"),
    HOST_SWITCHER("tip_host_switcher"),
    FILE_MENTIONS("tip_file_mentions"),
    SLASH_COMMANDS("tip_slash_commands"),
    PROMPT_QUEUE("tip_prompt_queue"),
    DIAGRAM_EXPORT("tip_diagram_export"),
    GIT_ACTIONS("tip_git_actions"),
}

enum class NudgeTipState(val wireValue: String) {
    ACTIVE("active"),
    DISMISSED("dismissed"),
    USED("used"),
    ;

    companion object {
        fun fromWire(raw: String?): NudgeTipState? = when (raw?.trim()) {
            "active" -> ACTIVE
            "dismissed" -> DISMISSED
            "used" -> USED
            else -> null
        }
    }
}

data class FeatureNudgeSpec(
    val id: NudgeId,
    val title: String,
    val body: String,
    val priority: Int,
)

data class NudgePrefsSnapshot(
    val enabled: Boolean = true,
    val states: Map<NudgeId, NudgeTipState> = emptyMap(),
    val syncedFromHost: Boolean = false,
) {
    fun stateOf(id: NudgeId): NudgeTipState = states[id] ?: NudgeTipState.ACTIVE
}

data class NudgeEvaluationContext(
    val isConnected: Boolean,
    val isGenerating: Boolean,
    val isDrivingMode: Boolean,
    val isListening: Boolean,
    val hasActiveOverlay: Boolean,
    val hasPendingInteraction: Boolean,
    val hasDraftText: Boolean,
    val hasWorkspaceFiles: Boolean,
    val hasSlashCommands: Boolean,
    val itemCount: Int,
    val hasDiagramItem: Boolean,
    val dirtyGitFileCount: Int,
    val availableAnchors: Set<NudgeId>,
    val nowMs: Long = System.currentTimeMillis(),
)

internal const val NUDGE_TIPS_ENABLED_PREF_KEY = "tips_enabled"
internal const val NUDGE_DISMISS_COOLDOWN_MS = 25_000L

internal val ANDROID_FEATURE_NUDGES: List<FeatureNudgeSpec> = listOf(
    FeatureNudgeSpec(
        id = NudgeId.DIAGRAM_EXPORT,
        title = "Export diagrams in multiple formats",
        body = "Tap Export on any Mermaid or SVG diagram to save SVG, high-res PNG, or source.",
        priority = 10,
    ),
    FeatureNudgeSpec(
        id = NudgeId.DRIVING_MODE,
        title = "Swipe up for Driving Mode",
        body = "Swipe up on the mic button for large hands-free voice controls while driving or walking.",
        priority = 20,
    ),
    FeatureNudgeSpec(
        id = NudgeId.GIT_ACTIONS,
        title = "Stage, commit & push in-app",
        body = "Tap the header to open Workspace Changes and stage, commit, switch branches, or push.",
        priority = 30,
    ),
    FeatureNudgeSpec(
        id = NudgeId.HOST_SWITCHER,
        title = "Switch hosts & manage peers",
        body = "Open the drawer to jump between tailnet hosts, wake sleeping machines, or sync settings.",
        priority = 40,
    ),
    FeatureNudgeSpec(
        id = NudgeId.FILE_MENTIONS,
        title = "Reference files with @",
        body = "Type @ followed by a filename to search and attach workspace files right in your prompt.",
        priority = 50,
    ),
    FeatureNudgeSpec(
        id = NudgeId.SLASH_COMMANDS,
        title = "Quick commands with /",
        body = "Type / to browse agent slash commands, /compact, /usage, or installed skills.",
        priority = 60,
    ),
    FeatureNudgeSpec(
        id = NudgeId.PROMPT_QUEUE,
        title = "Queue follow-ups while busy",
        body = "Send another prompt while an agent is replying to queue it—or switch to Interrupt in Preferences.",
        priority = 70,
    ),
)

internal data class HostPrefsSyncState(
    val revision: Long = 0L,
    val synced: Boolean = false,
    val hostUrl: String = "",
)

internal fun hasBlockingUiStateOverlay(state: RedstartUiState): Boolean =
    hasBlockingSheetOrNavState(state) || hasBlockingDialogOrAlertState(state)

private fun hasBlockingSheetOrNavState(state: RedstartUiState): Boolean =
    state.fleet.isOpen ||
        state.showHostManager ||
        state.showConnectionEditor ||
        state.isLoadingSession ||
        state.activeFilePreview != null ||
        state.loadingFilePreviewTitle != null ||
        state.filePreviewError != null

private fun hasBlockingDialogOrAlertState(state: RedstartUiState): Boolean =
    state.pendingAuthPrompt != null ||
        state.errorDialogMessage != null ||
        state.pendingPairingConfirmation != null ||
        state.pendingTriggerConfirmation != null ||
        state.pendingHumanOps.isNotEmpty() ||
        state.pendingMcpReconnect != null ||
        state.pendingPhoneUrl != null ||
        state.pendingPhoneClipboard != null ||
        state.pendingPhoneFile != null

internal object FeatureNudgeStore {
    private const val LOCAL_ENABLED_KEY = "nudge_tips_enabled"
    private const val LOCAL_TIP_PREFIX = "nudge_tip_"

    private val _hostSyncState = MutableStateFlow(HostPrefsSyncState())
    val hostSyncState: StateFlow<HostPrefsSyncState> = _hostSyncState.asStateFlow()

    fun loadFromPrefs(store: SharedPreferences?, syncedFromHost: Boolean = false): NudgePrefsSnapshot {
        if (store == null) return NudgePrefsSnapshot(syncedFromHost = syncedFromHost)
        val enabled = store.getBoolean(LOCAL_ENABLED_KEY, true)
        val map = LinkedHashMap<NudgeId, NudgeTipState>()
        for (id in NudgeId.entries) {
            val parsed = NudgeTipState.fromWire(store.getString("$LOCAL_TIP_PREFIX${id.prefKey}", null))
            if (parsed != null) map[id] = parsed
        }
        return NudgePrefsSnapshot(enabled = enabled, states = map, syncedFromHost = syncedFromHost)
    }

    fun applySyncedPrefsMap(
        remotePrefs: Map<String, String>,
        editor: SharedPreferences.Editor,
    ): Boolean {
        var changed = false
        remotePrefs[NUDGE_TIPS_ENABLED_PREF_KEY]?.toBooleanStrictOrNull()?.let { enabled ->
            editor.putBoolean(LOCAL_ENABLED_KEY, enabled)
            changed = true
        }
        for (id in NudgeId.entries) {
            val state = NudgeTipState.fromWire(remotePrefs[id.prefKey]) ?: continue
            editor.putString("$LOCAL_TIP_PREFIX${id.prefKey}", state.wireValue)
            changed = true
        }
        return changed
    }

    fun notifyHostPrefsSynced(hostUrl: String = "") {
        val normalized = hostUrl.trim()
        _hostSyncState.update {
            HostPrefsSyncState(revision = it.revision + 1L, synced = true, hostUrl = normalized)
        }
    }

    fun resetHostPrefsSync() {
        _hostSyncState.update {
            HostPrefsSyncState(revision = it.revision + 1L, synced = false, hostUrl = "")
        }
    }

    fun writeEnabled(store: SharedPreferences?, enabled: Boolean) {
        store?.edit()?.putBoolean(LOCAL_ENABLED_KEY, enabled)?.apply()
    }

    fun writeTipState(store: SharedPreferences?, id: NudgeId, state: NudgeTipState) {
        store?.edit()?.putString("$LOCAL_TIP_PREFIX${id.prefKey}", state.wireValue)?.apply()
    }

    fun writeResetAll(store: SharedPreferences?) {
        val edit = store?.edit() ?: return
        edit.putBoolean(LOCAL_ENABLED_KEY, true)
        for (id in NudgeId.entries) {
            edit.putString("$LOCAL_TIP_PREFIX${id.prefKey}", NudgeTipState.ACTIVE.wireValue)
        }
        edit.apply()
    }

    fun isContextualMatch(id: NudgeId, ctx: NudgeEvaluationContext): Boolean = when (id) {
        NudgeId.DIAGRAM_EXPORT -> ctx.hasDiagramItem
        NudgeId.DRIVING_MODE -> ctx.isConnected && !ctx.isDrivingMode
        NudgeId.GIT_ACTIONS -> ctx.isConnected && ctx.dirtyGitFileCount > 0
        NudgeId.HOST_SWITCHER -> ctx.isConnected
        NudgeId.FILE_MENTIONS -> ctx.isConnected && ctx.hasWorkspaceFiles
        NudgeId.SLASH_COMMANDS -> ctx.isConnected && (ctx.hasSlashCommands || ctx.itemCount > 0)
        NudgeId.PROMPT_QUEUE -> ctx.isConnected && ctx.itemCount >= 2
    }

    fun canShowNudgeNow(
        prefs: NudgePrefsSnapshot,
        ctx: NudgeEvaluationContext,
        lastDismissedAtMs: Long,
    ): Boolean {
        if (!prefs.enabled || !prefs.syncedFromHost) return false
        if (!ctx.isConnected || ctx.isGenerating || ctx.isDrivingMode || ctx.isListening) return false
        if (ctx.hasActiveOverlay || ctx.hasPendingInteraction || ctx.hasDraftText) return false
        if (lastDismissedAtMs > 0L && ctx.nowMs - lastDismissedAtMs < NUDGE_DISMISS_COOLDOWN_MS) return false
        return true
    }

    fun selectNextEligibleNudge(
        prefs: NudgePrefsSnapshot,
        ctx: NudgeEvaluationContext,
        lastDismissedAtMs: Long = 0L,
    ): FeatureNudgeSpec? {
        if (!canShowNudgeNow(prefs, ctx, lastDismissedAtMs)) return null
        return ANDROID_FEATURE_NUDGES
            .asSequence()
            .filter { prefs.stateOf(it.id) == NudgeTipState.ACTIVE }
            .filter { it.id in ctx.availableAnchors }
            .filter { isContextualMatch(it.id, ctx) }
            .minByOrNull { it.priority }
    }
}

internal class FeatureNudgeController(
    private val store: SharedPreferences?,
    private val scope: CoroutineScope,
    private val pushPrefs: suspend (Map<String, String>) -> Unit,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) {
    private val _prefs = MutableStateFlow(FeatureNudgeStore.loadFromPrefs(store, syncedFromHost = false))
    val prefs: StateFlow<NudgePrefsSnapshot> = _prefs.asStateFlow()

    @Volatile
    var lastDismissedAtMs: Long = 0L
        private set

    fun reloadFromLocalCache(markSynced: Boolean = true) {
        _prefs.value = FeatureNudgeStore.loadFromPrefs(
            store = store,
            syncedFromHost = markSynced || _prefs.value.syncedFromHost,
        )
    }

    fun resetSyncState() {
        _prefs.update { if (!it.syncedFromHost) it else it.copy(syncedFromHost = false) }
    }

    fun markSyncFallbackReady() {
        _prefs.update { if (it.syncedFromHost) it else it.copy(syncedFromHost = true) }
    }

    fun dismiss(id: NudgeId, nowMs: Long = System.currentTimeMillis()) {
        lastDismissedAtMs = nowMs
        FeatureNudgeStore.writeTipState(store, id, NudgeTipState.DISMISSED)
        _prefs.update { cur -> cur.copy(states = cur.states + (id to NudgeTipState.DISMISSED)) }
        scope.launch(ioDispatcher) { runCatching { pushPrefs(mapOf(id.prefKey to NudgeTipState.DISMISSED.wireValue)) } }
    }

    fun markUsed(id: NudgeId) {
        if (_prefs.value.stateOf(id) == NudgeTipState.USED) return
        FeatureNudgeStore.writeTipState(store, id, NudgeTipState.USED)
        _prefs.update { cur -> cur.copy(states = cur.states + (id to NudgeTipState.USED)) }
        scope.launch(ioDispatcher) { runCatching { pushPrefs(mapOf(id.prefKey to NudgeTipState.USED.wireValue)) } }
    }

    fun setTipsEnabled(enabled: Boolean) {
        FeatureNudgeStore.writeEnabled(store, enabled)
        if (enabled) lastDismissedAtMs = 0L
        _prefs.update { cur -> cur.copy(enabled = enabled) }
        scope.launch(ioDispatcher) {
            runCatching { pushPrefs(mapOf(NUDGE_TIPS_ENABLED_PREF_KEY to enabled.toString())) }
        }
    }

    fun resetAll() {
        lastDismissedAtMs = 0L
        FeatureNudgeStore.writeResetAll(store)
        val resetStates = NudgeId.entries.associateWith { NudgeTipState.ACTIVE }
        _prefs.update { cur -> cur.copy(enabled = true, states = resetStates) }
        val patch = buildMap {
            put(NUDGE_TIPS_ENABLED_PREF_KEY, "true")
            NudgeId.entries.forEach { put(it.prefKey, NudgeTipState.ACTIVE.wireValue) }
        }
        scope.launch(ioDispatcher) { runCatching { pushPrefs(patch) } }
    }
}

@Stable
internal class NudgeAnchorRegistry {
    private val entries = LinkedHashMap<NudgeId, LinkedHashMap<Any, Rect>>()
    private val activeOverlays = LinkedHashSet<Any>()
    var version by mutableIntStateOf(0)
        private set

    val hasRegisteredOverlay: Boolean
        get() {
            val rev = version
            return rev >= 0 && activeOverlays.isNotEmpty()
        }

    fun update(id: NudgeId, rect: Rect, token: Any = id) {
        if (rect.width > 0f && rect.height > 0f) {
            val bucket = entries.getOrPut(id) { LinkedHashMap() }
            if (bucket[token] != rect) {
                bucket[token] = rect
                version++
            }
        } else {
            remove(id, token)
        }
    }

    fun remove(id: NudgeId, token: Any = id) {
        val bucket = entries[id] ?: return
        if (bucket.remove(token) != null) {
            if (bucket.isEmpty()) entries.remove(id)
            version++
        }
    }

    fun registerOverlay(token: Any) {
        if (activeOverlays.add(token)) version++
    }

    fun unregisterOverlay(token: Any) {
        if (activeOverlays.remove(token)) version++
    }

    fun availableIds(viewportWidthPx: Int = 0, viewportHeightPx: Int = 0): Set<NudgeId> {
        val rev = version
        if (rev < 0) return emptySet()
        return entries.keys.filterTo(LinkedHashSet()) { id ->
            resolveRect(id, viewportWidthPx, viewportHeightPx) != null
        }
    }

    fun resolveRect(id: NudgeId, viewportWidthPx: Int = 0, viewportHeightPx: Int = 0): Rect? {
        val rev = version
        if (rev < 0) return null
        val bucket = entries[id] ?: return null
        if (viewportWidthPx <= 0 || viewportHeightPx <= 0) {
            return bucket.values.lastOrNull()
        }
        val vw = viewportWidthPx.toFloat()
        val vh = viewportHeightPx.toFloat()
        return bucket.values.lastOrNull { r ->
            r.right > 0f && r.left < vw && r.bottom > 0f && r.top < vh
        }
    }
}

internal data class NudgePlacement(
    val leftPx: Int,
    val topPx: Int,
    val cardWidthPx: Int,
    val arrowLocalXPx: Float,
    val placeAbove: Boolean,
)

internal fun computeNudgePlacement(
    anchorRect: Rect,
    containerWidthPx: Int,
    containerHeightPx: Int,
    maxCardWidthPx: Int,
    estCardHeightPx: Int,
    marginPx: Int,
    gapPx: Int,
): NudgePlacement {
    val cardWidthPx = minOf(maxCardWidthPx, (containerWidthPx - marginPx * 2).coerceAtLeast(180))
    val placeAbove = anchorRect.bottom + gapPx + estCardHeightPx > containerHeightPx - marginPx &&
        anchorRect.top - gapPx - estCardHeightPx >= marginPx
    val rawTop = if (placeAbove) {
        (anchorRect.top - estCardHeightPx - gapPx).roundToInt()
    } else {
        (anchorRect.bottom + gapPx).roundToInt()
    }
    val maxTop = (containerHeightPx - estCardHeightPx - marginPx).coerceAtLeast(marginPx)
    val clampedTop = rawTop.coerceIn(marginPx, maxTop)
    val anchorCenterX = (anchorRect.left + anchorRect.right) / 2f
    val maxLeft = (containerWidthPx - cardWidthPx - marginPx).coerceAtLeast(marginPx)
    val clampedLeft = (anchorCenterX - cardWidthPx / 2f).roundToInt().coerceIn(marginPx, maxLeft)
    val arrowLocalX = (anchorCenterX - clampedLeft).coerceIn(28f, (cardWidthPx - 28).toFloat())
    return NudgePlacement(
        leftPx = clampedLeft,
        topPx = clampedTop,
        cardWidthPx = cardWidthPx,
        arrowLocalXPx = arrowLocalX,
        placeAbove = placeAbove,
    )
}
