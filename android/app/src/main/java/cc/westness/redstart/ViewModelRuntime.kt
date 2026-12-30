package cc.westness.redstart

import android.app.Application
import android.content.SharedPreferences
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.redstart_core.ClientCoreActor
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.RedstartClient
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

/**
 * Shared synchronization, state, and service handles owned by [RedstartViewModel] and passed
 * into its focused coordinators (`ConnectionCoordinator`, `SessionSwitchCoordinator`,
 * `PromptTurnCoordinator`, `RedstartEventCoordinator`, `SettingsAndTriggerCoordinator`).
 */
@Suppress("LongParameterList")
internal class ViewModelRuntime(
    val application: Application,
    val prefs: SharedPreferences,
    val scope: CoroutineScope,
    val state: MutableStateFlow<RedstartUiState>,
    val voice: VoiceController,
    val lanDiscovery: LanDiscovery,
    val vpnMonitor: TailscaleVpnMonitor,
    val mediaButton: MediaButtonController,
    val searchIndex: SessionSearchIndex,
    val clientHolder: ClientConnectionHolder,
    val pendingConnectActions: PendingConnectActionCoordinator,
    val cleanupTracker: DetachedCleanupTracker,
    val reconnectCoordinator: AutoReconnectCoordinator,
    val silentSnapshotGate: SilentSnapshotGate,
    val hostManager: HostManagerCoordinator,
    val workspaceInspector: WorkspaceInspectorCoordinator,
    val panelsCoordinator: DynamicPanelsCoordinator,
    val attentionCoordinator: AttentionInboxCoordinator,
    val voiceCoordinator: VoiceSessionCoordinator,
    val bgIndexer: BackgroundSessionIndexer,
    val replayBuffer: ReplayBufferCoordinator = ReplayBufferCoordinator(),
    val serverSelfUpdate: ServerSelfUpdateCoordinator,
    val fleet: FleetCoordinator,
    val worktrees: WorktreeCoordinator,
    val gitActions: GitActionsCoordinator,
    val promptQueueStore: PromptQueueStore,
    val draftStore: SessionDraftStore = SessionDraftStore(),
    val sessionRefresher: SessionRefreshCoordinator<RedstartClient>,
    val coreActor: ClientCoreActor = ClientCoreActor(),
    val nextLocalId: AtomicLong = AtomicLong(1L),
    val connectionEpoch: AtomicLong = AtomicLong(0L),
    val selectSessionGen: AtomicLong = AtomicLong(0L),
    val turnGeneration: AtomicLong = AtomicLong(0L),
) {
    val cancelledPendingQueueIds: MutableSet<String> =
        Collections.newSetFromMap(ConcurrentHashMap<String, Boolean>())
    val epochHostIds: ConcurrentHashMap<Long, String> = ConcurrentHashMap()
    private val cachedSessionConfigOptions: ConcurrentHashMap<String, Pair<Long, List<ConfigOptionInfo>>> =
        ConcurrentHashMap()
    val connectSetupLock: Any = Any()

    @Volatile var connectJob: Job? = null
    @Volatile var selectSessionJob: Job? = null
    @Volatile var searchJob: Job? = null
    @Volatile var suppressErrorDialog: Boolean = false
    @Volatile var pendingPromptAfterConnect: QueuedPrompt? = null

    @Volatile var turnStartedAtMs: Long = 0L
    @Volatile var turnStartUsedTokens: ULong? = null
    val turnToolCallIds: MutableSet<String> = mutableSetOf()
    val notifiedQuestionToolIds: MutableSet<String> =
        Collections.newSetFromMap(ConcurrentHashMap<String, Boolean>())
    val turnThoughtChars: AtomicInteger = AtomicInteger(0)
    val turnOutputChars: AtomicInteger = AtomicInteger(0)
    val thoughtStartedAtMs: AtomicLong = AtomicLong(0L)
    @Volatile var activePromptJob: Job? = null
    val activePromptOwner: AtomicReference<ActivePromptOwner?> = AtomicReference(null)

    @Volatile private var busRef: CoordinatorBus? = null
    val bus: CoordinatorBus
        get() = checkNotNull(busRef) { "ViewModelRuntime.bindBus() must be called before dispatching commands" }

    fun bindBus(coordinatorBus: CoordinatorBus) {
        busRef = coordinatorBus
    }

    val client: RedstartClient?
        get() = clientHolder.current

    val catalogRevTracker: CatalogRevTracker
        get() = sessionRefresher.catalogRevTracker

    fun hasActiveLocalPromptFor(sessionId: String?): Boolean =
        sessionId != null &&
            activePromptJob?.let { !it.isCompleted && !it.isCancelled } == true &&
            activePromptOwner.get()?.sessionId == sessionId

    fun isSelectionCurrent(myGen: Long, myEpoch: Long): Boolean =
        myGen == selectSessionGen.get() && myEpoch == connectionEpoch.get()

    fun isStaleTurn(myTurnGen: Long, myEpoch: Long): Boolean =
        myTurnGen != turnGeneration.get() || myEpoch != connectionEpoch.get()

    fun sameSessionContext(epoch: Long, selectGen: Long, sessionId: String?): Boolean =
        epoch == connectionEpoch.get() && selectGen == selectSessionGen.get() && state.value.sessionId == sessionId

    fun matchesActiveSession(eventSessionId: String): Boolean {
        val current = state.value.sessionId ?: return false
        return eventSessionId.isBlank() || current == eventSessionId
    }

    fun matchesActiveSessionForEpoch(epoch: Long, eventSessionId: String): Boolean =
        epoch == connectionEpoch.get() && matchesActiveSession(eventSessionId)

    fun updateComposerDraft(text: String) {
        var snapshot: RedstartUiState? = null
        state.update { cur ->
            cur.copy(composerDraft = text).also { snapshot = it }
        }
        snapshot?.let { draftStore.saveFromState(it) }
    }

    fun pruneAlreadySentDraft(hostId: String, sessionId: String, items: List<TimelineItem>) {
        if (sessionId.isBlank() || items.isEmpty()) return
        val stored = draftStore.get(hostId, sessionId)
        val storedAlreadySent = stored.text.isNotBlank() &&
            stored.images.isEmpty() &&
            stored.resources.isEmpty() &&
            DraftRestoreReducers.isDraftAlreadySentInTimeline(stored.text, items)
        if (storedAlreadySent) {
            draftStore.remove(hostId, sessionId)
        }
        state.update { cur ->
            if (cur.sessionId != sessionId) return@update cur
            val clearActive = cur.composerDraft.isNotBlank() &&
                cur.pendingImages.isEmpty() &&
                cur.pendingResources.isEmpty() &&
                DraftRestoreReducers.isDraftAlreadySentInTimeline(cur.composerDraft, items)
            if (clearActive) {
                draftStore.remove(cur.activeHostId, sessionId)
                cur.copy(composerDraft = "")
            } else {
                cur
            }
        }
    }

    fun cacheConfigOptions(epoch: Long, sessionId: String, options: List<ConfigOptionInfo>) {
        if (sessionId.isBlank()) return
        if (cachedSessionConfigOptions.size >= 64) {
            cachedSessionConfigOptions.entries.removeIf { it.value.first != epoch }
            if (cachedSessionConfigOptions.size >= 64) cachedSessionConfigOptions.clear()
        }
        cachedSessionConfigOptions[sessionId] = epoch to options
    }

    fun cachedConfigOptions(epoch: Long, sessionId: String): List<ConfigOptionInfo>? {
        val entry = cachedSessionConfigOptions[sessionId] ?: return null
        return if (entry.first == epoch) entry.second else null
    }

    fun notifyViewingSessionIfSupported(expectedEpoch: Long, sessionId: String?) {
        val sid = sessionId?.trim()?.takeIf { it.isNotEmpty() } ?: return
        if (expectedEpoch != connectionEpoch.get()) return
        if (state.value.serverHandshake?.hasCapability("client_session_lease") != true) return
        val activeClient = client ?: return
        scope.launch(Dispatchers.IO) {
            if (expectedEpoch != connectionEpoch.get()) return@launch
            runCatching { activeClient.notifyViewingSession(sid) }
        }
    }
}
