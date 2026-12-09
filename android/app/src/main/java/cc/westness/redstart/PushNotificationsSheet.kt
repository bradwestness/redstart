package cc.westness.redstart

import android.content.Context
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.util.concurrent.ConcurrentHashMap

internal data class PushSheetActions(
    val appContext: Context,
    val hostId: String,
    val wsUrl: String,
    val token: String?,
    val onReload: (Boolean) -> Unit,
    val onStatus: (String?, Boolean) -> Unit,
)

private val hostPushMutationMutexes = ConcurrentHashMap<String, Mutex>()
private val detachedPushMutationScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PushNotificationsBottomSheet(
    hostId: String,
    hostName: String,
    wsUrl: String,
    token: String?,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    var endpoints by remember { mutableStateOf<List<PushEndpointUi>>(emptyList()) }
    var loading by remember { mutableStateOf(true) }
    var statusMessage by remember { mutableStateOf<String?>(null) }
    var statusIsError by remember { mutableStateOf(false) }
    var keepLiveTurnStatus by remember { mutableStateOf(UnifiedPushManager.isKeepLiveTurnStatusEnabled(context)) }
    var distributors by remember { mutableStateOf(UnifiedPushManager.listInstalledDistributors(context)) }
    var selectedDistributor by remember(hostId) {
        mutableStateOf(UnifiedPushManager.selectedDistributorForHost(context, hostId))
    }
    var registeredEndpoint by remember(hostId) {
        mutableStateOf(UnifiedPushManager.registeredEndpointForHost(context, hostId))
    }
    var activeReloadJob by remember(hostId) { mutableStateOf<Job?>(null) }
    var showAddForm by remember { mutableStateOf(false) }
    var draftKind by remember { mutableStateOf("ntfy") }
    var draftLabel by remember { mutableStateOf("") }
    var draftUrl by remember { mutableStateOf("") }
    var draftToken by remember { mutableStateOf("") }
    var saving by remember { mutableStateOf(false) }

    fun reload(preserveStatus: Boolean = false) {
        activeReloadJob?.cancel()
        if (wsUrl.isBlank()) { loading = false; return }
        loading = true
        if (!preserveStatus) statusMessage = null
        val startGen = UnifiedPushManager.invalidateHostPushStatus(hostId)
        activeReloadJob = scope.launch {
            val res = withContext(Dispatchers.IO) { PushApiClient.listEndpoints(wsUrl, token) }
            loading = false
            res.value?.let { data ->
                endpoints = data.endpoints
                UnifiedPushManager.setHasEnabledPushForHost(
                    context = context,
                    hostId = hostId,
                    enabled = data.hasEnabledEndpoints,
                    expectedGeneration = startGen,
                )
            } ?: run {
                statusMessage = res.error ?: "Unable to load push targets"
                statusIsError = true
            }
            distributors = UnifiedPushManager.listInstalledDistributors(context)
            selectedDistributor = UnifiedPushManager.selectedDistributorForHost(context, hostId)
            registeredEndpoint = UnifiedPushManager.registeredEndpointForHost(context, hostId)
        }
    }

    val appContext = context.applicationContext
    val actions = remember(appContext, hostId, wsUrl, token) {
        PushSheetActions(
            appContext = appContext,
            hostId = hostId,
            wsUrl = wsUrl,
            token = token,
            onReload = ::reload,
            onStatus = { msg, err -> statusMessage = msg; statusIsError = err },
        )
    }

    LaunchedEffect(hostId, wsUrl) { reload() }

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            PushSheetHeader(hostName = hostName, onRefresh = { reload() })
            PushFgsStatusCard(
                hasActivePush = endpoints.any { it.enabled },
                keepLiveTurnStatus = keepLiveTurnStatus,
                onKeepLiveTurnStatusChange = { checked ->
                    keepLiveTurnStatus = checked
                    UnifiedPushManager.setKeepLiveTurnStatusEnabled(context, checked)
                },
            )
            PushStatusBanner(message = statusMessage, isError = statusIsError)
            UnifiedPushDistributorSection(
                distributors = distributors,
                selectedDistributor = selectedDistributor,
                registeredEndpoint = registeredEndpoint,
                onRegister = { pkg ->
                    UnifiedPushManager.registerWithDistributor(context, hostId, pkg)
                    selectedDistributor = UnifiedPushManager.selectedDistributorForHost(context, hostId)
                    registeredEndpoint = UnifiedPushManager.registeredEndpointForHost(context, hostId)
                    actions.onStatus("Requested UnifiedPush endpoint from distributor. Tap refresh if it does not appear automatically.", false)
                },
                onUnregister = {
                    UnifiedPushManager.unregisterForHost(context, hostId)
                    selectedDistributor = null
                    registeredEndpoint = null
                    actions.onStatus("Unregistering UnifiedPush…", false)
                    val appCtx = context.applicationContext
                    val cleanupJob = CoroutineScope(SupervisorJob() + Dispatchers.IO).async {
                        UnifiedPushReceiver.cleanupUnregisteredHost(
                            context = appCtx,
                            hostId = hostId,
                            wsUrlOverride = wsUrl,
                            tokenOverride = token,
                            connectTimeoutMs = PushApiClient.CONNECT_TIMEOUT_MS,
                            readTimeoutMs = PushApiClient.READ_TIMEOUT_MS,
                        )
                    }
                    scope.launch {
                        val synced = cleanupJob.await()
                        if (synced) {
                            actions.onStatus("Unregistered this device from UnifiedPush.", false)
                        } else if (UnifiedPushManager.registeredEndpointForHost(appCtx, hostId) == null) {
                            actions.onStatus(
                                "Unregistered locally; host was unreachable so foreground turn alerts remain enabled.",
                                true,
                            )
                        }
                        actions.onReload(true)
                    }
                },
            )
            HorizontalDivider()
            PushTargetsHeader(showAddForm = showAddForm, onToggle = { showAddForm = !showAddForm })
            if (showAddForm) {
                AddPushTargetCard(
                    kind = draftKind,
                    label = draftLabel,
                    url = draftUrl,
                    authToken = draftToken,
                    saving = saving,
                    onKindChange = { draftKind = it },
                    onLabelChange = { draftLabel = it },
                    onUrlChange = { draftUrl = it },
                    onAuthTokenChange = { draftToken = it },
                    onSave = {
                        saving = true
                        savePushTarget(scope, draftKind, draftLabel, draftUrl, draftToken, actions) { ok ->
                            saving = false
                            if (ok) {
                                draftLabel = ""; draftUrl = ""; draftToken = ""; showAddForm = false
                            }
                        }
                    },
                )
            }
            PushEndpointsListSection(
                loading = loading,
                endpoints = endpoints,
                scope = scope,
                actions = actions,
            )
        }
    }
}

@Composable
private fun PushSheetHeader(hostName: String, onRefresh: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text("Wake-Up Push Notifications", style = MaterialTheme.typography.titleMedium)
            Text(
                text = hostName.ifBlank { "Active host" },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        IconButton(onClick = onRefresh) {
            Icon(Icons.Default.Refresh, contentDescription = "Refresh push targets")
        }
    }
}

@Composable
private fun PushStatusBanner(message: String?, isError: Boolean) {
    if (message.isNullOrBlank()) return
    Text(
        text = message,
        style = MaterialTheme.typography.bodySmall,
        color = if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
    )
}

@Composable
private fun PushTargetsHeader(showAddForm: Boolean, onToggle: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("Host Push Targets", style = MaterialTheme.typography.titleSmall)
        TextButton(onClick = onToggle) {
            Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(16.dp))
            Text(if (showAddForm) "Hide form" else "Add target")
        }
    }
}

@Composable
private fun PushEndpointsListSection(
    loading: Boolean,
    endpoints: List<PushEndpointUi>,
    scope: CoroutineScope,
    actions: PushSheetActions,
) {
    when {
        loading && endpoints.isEmpty() -> Text(
            "Loading push targets…",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        endpoints.isEmpty() -> Text(
            "No push targets configured on this host yet. Register UnifiedPush above or add a self-hosted ntfy/webhook endpoint.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        else -> endpoints.forEach { ep ->
            PushEndpointRowCard(
                endpoint = ep,
                onTest = { testPushEndpoint(scope, ep, actions) },
                onToggleEnabled = { next -> togglePushEndpoint(scope, ep, next, actions) },
                onDelete = { deletePushEndpoint(scope, ep, actions) },
            )
        }
    }
}

internal fun <T> launchDetachedPushMutation(
    appContext: Context,
    hostId: String,
    wsUrl: String,
    token: String?,
    execute: () -> PushApiResult<T>,
    extractHasEnabled: (T) -> Boolean?,
): Deferred<PushApiResult<T>> {
    val cleanHost = hostId.trim()
    val safeAppCtx = appContext.applicationContext
    if (cleanHost.isNotEmpty()) {
        UnifiedPushManager.invalidateHostPushStatus(cleanHost)
    }
    return detachedPushMutationScope.async {
        val mutex = if (cleanHost.isNotEmpty()) {
            hostPushMutationMutexes.computeIfAbsent(cleanHost) { Mutex() }
        } else {
            null
        }
        val perform: () -> PushApiResult<T> = {
            val mutGen = if (cleanHost.isNotEmpty()) {
                UnifiedPushManager.invalidateHostPushStatus(cleanHost, isMutation = true)
            } else {
                0L
            }
            val result = execute()
            val value = result.value
            if (value != null && cleanHost.isNotEmpty()) {
                val hasEnabled = extractHasEnabled(value)
                    ?: PushApiClient.listEndpoints(wsUrl, token).value?.hasEnabledEndpoints
                if (hasEnabled != null) {
                    UnifiedPushManager.setHasEnabledPushForHost(
                        context = safeAppCtx,
                        hostId = cleanHost,
                        enabled = hasEnabled,
                        expectedGeneration = mutGen,
                        isMutation = true,
                    )
                } else {
                    UnifiedPushManager.invalidateHostPushStatus(cleanHost)
                }
            }
            result
        }
        if (mutex != null) mutex.withLock { perform() } else perform()
    }
}

internal fun savePushTarget(
    scope: CoroutineScope,
    kind: String,
    label: String,
    url: String,
    authToken: String,
    actions: PushSheetActions,
    onDone: (Boolean) -> Unit,
): Deferred<PushApiResult<PushUpsertResponseUi>> {
    val mutationJob = launchDetachedPushMutation(
        appContext = actions.appContext,
        hostId = actions.hostId,
        wsUrl = actions.wsUrl,
        token = actions.token,
        execute = {
            PushApiClient.upsertEndpoint(
                wsUrl = actions.wsUrl,
                token = actions.token,
                payload = PushUpsertPayload(
                    label = label.trim(),
                    kind = kind,
                    url = url.trim(),
                    authToken = authToken.trim().ifBlank { null },
                    events = PushApiClient.DEFAULT_EVENTS,
                    enabled = true,
                ),
            )
        },
        extractHasEnabled = { it.hasEnabledEndpoints },
    )
    scope.launch {
        val res = mutationJob.await()
        val ok = res.value != null
        onDone(ok)
        if (ok) {
            actions.onStatus("Saved push target.", false)
            actions.onReload(true)
        } else {
            actions.onStatus(res.error ?: "Failed saving target", true)
        }
    }
    return mutationJob
}

private fun testPushEndpoint(
    scope: CoroutineScope,
    ep: PushEndpointUi,
    actions: PushSheetActions,
) {
    scope.launch {
        actions.onStatus("Testing ${ep.label}…", false)
        val res = withContext(Dispatchers.IO) { PushApiClient.testEndpoint(actions.wsUrl, actions.token, ep.id) }
        val out = res.value
        val msg = out?.let { "${ep.label}: ${it.message}" } ?: (res.error ?: "Test failed")
        actions.onStatus(msg, out == null || !out.ok)
        actions.onReload(true)
    }
}

internal fun togglePushEndpoint(
    scope: CoroutineScope,
    ep: PushEndpointUi,
    enabled: Boolean,
    actions: PushSheetActions,
): Deferred<PushApiResult<PushUpsertResponseUi>> {
    val mutationJob = launchDetachedPushMutation(
        appContext = actions.appContext,
        hostId = actions.hostId,
        wsUrl = actions.wsUrl,
        token = actions.token,
        execute = {
            PushApiClient.upsertEndpoint(
                wsUrl = actions.wsUrl,
                token = actions.token,
                payload = PushUpsertPayload(
                    id = ep.id,
                    label = ep.label,
                    kind = ep.kind,
                    url = ep.url,
                    events = ep.events,
                    enabled = enabled,
                    deviceId = ep.deviceId,
                ),
            )
        },
        extractHasEnabled = { it.hasEnabledEndpoints },
    )
    scope.launch {
        val res = mutationJob.await()
        if (res.error != null) actions.onStatus(res.error, true) else actions.onReload(true)
    }
    return mutationJob
}

internal fun deletePushEndpoint(
    scope: CoroutineScope,
    ep: PushEndpointUi,
    actions: PushSheetActions,
): Deferred<PushApiResult<PushDeleteResponseUi>> {
    val mutationJob = launchDetachedPushMutation(
        appContext = actions.appContext,
        hostId = actions.hostId,
        wsUrl = actions.wsUrl,
        token = actions.token,
        execute = { PushApiClient.deleteEndpoint(actions.wsUrl, actions.token, ep.id) },
        extractHasEnabled = { it.hasEnabledEndpoints },
    )
    scope.launch {
        val res = mutationJob.await()
        if (res.error != null) {
            actions.onStatus(res.error, true)
        } else {
            actions.onStatus("Removed ${ep.label}.", false)
            actions.onReload(true)
        }
    }
    return mutationJob
}
