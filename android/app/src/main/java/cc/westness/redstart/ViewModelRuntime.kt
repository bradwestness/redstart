package cc.westness.redstart

import android.app.Application
import android.content.SharedPreferences
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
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

    // Cross-coordinator callbacks bound once by RedstartViewModel after constructing coordinators.
    lateinit var onHandleEvent: (Long, uniffi.redstart_core.RedstartEvent) -> Unit
    lateinit var onHandleServerHandshake: (Long, String, uniffi.redstart_core.ServerHandshakeEventInfo) -> Unit
    lateinit var onConnectParams: (HostConnectParams) -> Unit
    lateinit var onConnect: (String, String, String?, String, String?, Boolean) -> Unit
    lateinit var onConnectInternal: (HostConnectParams, Boolean, Boolean, String?, RedstartClient?) -> Unit
    lateinit var onEnsureConnectedOrDefer: (PendingPostConnectAction, String, String?) -> Boolean
    lateinit var onPersistConnection: (String, String, String, String?, String?, Long, String?, Boolean, String?, String?) -> Unit
    lateinit var onScheduleAutoReconnect: (Long) -> Unit
    lateinit var onApplyRemoteBusySendMode: (String?, Long?, String?) -> Unit
    lateinit var onSelectSessionById: (String, String?, String?) -> Unit
    lateinit var onSelectAgent: (ServerAgentInfo, String?, String?) -> Unit
    lateinit var onStartNewSessionInCwd: (String) -> Unit
    lateinit var onForkSession: (uniffi.redstart_core.SessionInfo) -> Unit
    lateinit var onSendPrompt: (String, RecordedAudioClip?) -> Unit
    lateinit var onCancelActiveTurn: ((() -> Unit)?, String?) -> Unit
    lateinit var onCloseHostManager: () -> Unit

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
}
