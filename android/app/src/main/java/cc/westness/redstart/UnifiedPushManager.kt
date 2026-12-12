package cc.westness.redstart

import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.os.Build
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import java.util.UUID

data class UnifiedPushDistributorUi(
    val packageName: String,
    val label: String,
)

/**
 * Zero-dependency native Android UnifiedPush distributor discovery, registration state,
 * and foreground-service bypass policy.
 *
 * Implements the UnifiedPush Android broadcast protocol directly without proprietary SDKs
 * or Google Play Services, keeping both `gms` and `foss` builds 100% cloud-relay-free.
 */
object UnifiedPushManager {
    const val ACTION_DISTRIBUTOR_REGISTER = "org.unifiedpush.android.distributor.REGISTER"
    const val ACTION_DISTRIBUTOR_UNREGISTER = "org.unifiedpush.android.distributor.UNREGISTER"
    const val ACTION_CONNECTOR_NEW_ENDPOINT = "org.unifiedpush.android.connector.NEW_ENDPOINT"
    const val ACTION_CONNECTOR_MESSAGE = "org.unifiedpush.android.connector.MESSAGE"
    const val ACTION_CONNECTOR_UNREGISTERED = "org.unifiedpush.android.connector.UNREGISTERED"
    const val ACTION_CONNECTOR_REGISTRATION_FAILED =
        "org.unifiedpush.android.connector.REGISTRATION_FAILED"

    const val EXTRA_APPLICATION = "application"
    const val EXTRA_TOKEN = "token"
    const val EXTRA_ENDPOINT = "endpoint"
    const val EXTRA_MESSAGE = "message"
    const val EXTRA_BYTES_MESSAGE = "bytesMessage"

    private const val PUSH_PREFS_NAME = "redstart_push_prefs"
    private const val KEY_DEVICE_ID = "push_device_id"
    private const val KEY_DISTRIBUTOR_PREFIX = "up_distributor_host_"
    private const val KEY_LEGACY_DISTRIBUTOR = "up_distributor_pkg"
    private const val KEY_KEEP_LIVE_TURN_NOTIF = "keep_live_turn_status_with_push"
    private const val KEY_TOKEN_PREFIX = "up_token_host_"
    private const val KEY_HOST_FOR_TOKEN_PREFIX = "up_host_token_"
    private const val KEY_ENDPOINT_PREFIX = "up_endpoint_host_"
    private const val KEY_HAS_PUSH_PREFIX = "host_has_enabled_push_"
    private const val KEY_LAST_ERROR_PREFIX = "up_last_error_host_"

    private val lock = Any()
    private val hostGenerations = HashMap<String, Long>()
    private val hostWriteGenerations = HashMap<String, Long>()

    private data class RegisterTransition(
        val token: String,
        val previousDistributor: String?,
        val previousToken: String?,
    )

    private fun pushPrefs(context: Context): SharedPreferences =
        context.applicationContext.getSharedPreferences(PUSH_PREFS_NAME, Context.MODE_PRIVATE)

    private fun bumpHostGenerationLocked(cleanHost: String): Long {
        val next = (hostGenerations[cleanHost] ?: 0L) + 1L
        hostGenerations[cleanHost] = next
        return next
    }

    private fun bumpHostWriteGenerationLocked(cleanHost: String): Long {
        val next = (hostWriteGenerations[cleanHost] ?: 0L) + 1L
        hostWriteGenerations[cleanHost] = next
        return next
    }

    private fun distributorForHostLocked(prefs: SharedPreferences, cleanHost: String): String? {
        val perHost = prefs.getString("$KEY_DISTRIBUTOR_PREFIX$cleanHost", null)
            ?.trim()
            ?.takeIf { it.isNotEmpty() }
        if (perHost != null) return perHost
        val hasLegacyReg = !prefs.getString("$KEY_TOKEN_PREFIX$cleanHost", null).isNullOrBlank() ||
            !prefs.getString("$KEY_ENDPOINT_PREFIX$cleanHost", null).isNullOrBlank()
        if (!hasLegacyReg) return null
        return prefs.getString(KEY_LEGACY_DISTRIBUTOR, null)?.trim()?.takeIf { it.isNotEmpty() }
    }

    fun deviceId(context: Context): String = synchronized(lock) {
        val prefs = pushPrefs(context)
        prefs.getString(KEY_DEVICE_ID, null)?.takeIf { it.isNotBlank() }
            ?: "android-${UUID.randomUUID().toString().take(12)}".also { id ->
                prefs.edit().putString(KEY_DEVICE_ID, id).apply()
            }
    }

    fun selectedDistributorForHost(context: Context, hostId: String): String? {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty()) return null
        return synchronized(lock) {
            distributorForHostLocked(pushPrefs(context), cleanHost)
        }
    }

    fun isKeepLiveTurnStatusEnabled(context: Context): Boolean =
        pushPrefs(context).getBoolean(KEY_KEEP_LIVE_TURN_NOTIF, false)

    fun setKeepLiveTurnStatusEnabled(context: Context, enabled: Boolean) {
        pushPrefs(context).edit().putBoolean(KEY_KEEP_LIVE_TURN_NOTIF, enabled).apply()
    }

    fun hasEnabledPushForHost(context: Context, hostId: String?): Boolean {
        val clean = hostId?.trim().orEmpty()
        if (clean.isEmpty()) return false
        return synchronized(lock) {
            pushPrefs(context).getBoolean("$KEY_HAS_PUSH_PREFIX$clean", false)
        }
    }

    /**
     * Advances the per-host status generation so any older in-flight push-status refresh or
     * endpoint-list reload is discarded when it completes, returning the new generation token.
     *
     * When [isMutation] is `true`, also advances the per-host write generation and returns that
     * write token so concurrent read refreshes cannot invalidate an in-flight `POST`/`DELETE`
     * commit, while any subsequent write or UnifiedPush registration change still supersedes it.
     */
    internal fun invalidateHostPushStatus(hostId: String?, isMutation: Boolean = false): Long =
        synchronized(lock) {
            val clean = hostId?.trim().orEmpty()
            if (clean.isEmpty()) return 0L
            val readGen = bumpHostGenerationLocked(clean)
            if (isMutation) bumpHostWriteGenerationLocked(clean) else readGen
        }

    fun setHasEnabledPushForHost(
        context: Context,
        hostId: String?,
        enabled: Boolean,
        expectedGeneration: Long? = null,
        isMutation: Boolean = false,
    ): Boolean = synchronized(lock) {
        val clean = hostId?.trim().orEmpty()
        if (clean.isEmpty()) return false
        if (expectedGeneration != null) {
            val currentGen = if (isMutation) {
                hostWriteGenerations[clean] ?: 0L
            } else {
                hostGenerations[clean] ?: 0L
            }
            if (currentGen != expectedGeneration) return false
        }
        bumpHostGenerationLocked(clean)
        if (isMutation || expectedGeneration == null) {
            bumpHostWriteGenerationLocked(clean)
        }
        pushPrefs(context).edit().putBoolean("$KEY_HAS_PUSH_PREFIX$clean", enabled).apply()
        true
    }

    /**
     * Policy deciding whether [RedstartTurnService] should be started for background turn tracking.
     *
     * When wake-up push is enabled on the active host, normal background turns skip the foreground
     * service (avoiding the persistent status-bar notification and Android 15+ `dataSync` quotas),
     * while Hands-Free Mode, active notification quick-replies, notification-action exemptions, and
     * the explicit user opt-in toggle continue to keep [RedstartTurnService] active.
     */
    fun shouldStartTurnService(
        context: Context,
        state: RedstartUiState,
        allowFromNotificationAction: Boolean = false,
    ): Boolean {
        if (state.isHandsFreeMode) return true
        if (allowFromNotificationAction) return true
        if (NotificationQuickReply.hasActiveBackgroundReplies()) return true
        if (isKeepLiveTurnStatusEnabled(context)) return true
        return !hasEnabledPushForHost(context, state.activeHostId)
    }

    fun listInstalledDistributors(context: Context): List<UnifiedPushDistributorUi> {
        val pm = context.packageManager
        val intent = Intent(ACTION_DISTRIBUTOR_REGISTER)
        val resolved = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            pm.queryBroadcastReceivers(intent, PackageManager.ResolveInfoFlags.of(0L))
        } else {
            @Suppress("DEPRECATION")
            pm.queryBroadcastReceivers(intent, 0)
        }
        val seen = LinkedHashSet<String>()
        return buildList {
            for (info in resolved) {
                val pkg = info.activityInfo?.packageName?.trim().orEmpty()
                if (pkg.isEmpty() || !seen.add(pkg)) continue
                val appLabel = runCatching {
                    val appInfo = pm.getApplicationInfo(pkg, 0)
                    pm.getApplicationLabel(appInfo).toString()
                }.getOrDefault(pkg)
                add(UnifiedPushDistributorUi(packageName = pkg, label = appLabel.ifBlank { pkg }))
            }
        }
    }

    fun registeredEndpointForHost(context: Context, hostId: String): String? =
        pushPrefs(context).getString("$KEY_ENDPOINT_PREFIX$hostId", null)?.takeIf { it.isNotBlank() }

    fun lastErrorForHost(context: Context, hostId: String): String? =
        pushPrefs(context).getString("$KEY_LAST_ERROR_PREFIX$hostId", null)?.takeIf { it.isNotBlank() }

    fun tokenForHost(context: Context, hostId: String): String? =
        pushPrefs(context).getString("$KEY_TOKEN_PREFIX$hostId", null)?.takeIf { it.isNotBlank() }

    fun hostIdForToken(context: Context, token: String): String? {
        val clean = token.trim()
        if (clean.isEmpty()) return null
        return pushPrefs(context).getString("$KEY_HOST_FOR_TOKEN_PREFIX$clean", null)
            ?.takeIf { it.isNotBlank() }
    }

    fun registerWithDistributor(
        context: Context,
        hostId: String,
        distributorPackage: String,
    ): String {
        val cleanHost = hostId.trim()
        val cleanPkg = distributorPackage.trim()
        if (cleanHost.isEmpty() || cleanPkg.isEmpty()) return ""
        val transition = synchronized(lock) {
            recordDistributorRegistrationLocked(pushPrefs(context), cleanHost, cleanPkg)
        }
        sendUnregisterBroadcast(context, transition.previousDistributor, transition.previousToken)
        val intent = Intent(ACTION_DISTRIBUTOR_REGISTER).apply {
            setPackage(cleanPkg)
            putExtra(EXTRA_TOKEN, transition.token)
            putExtra(EXTRA_APPLICATION, context.packageName)
        }
        context.applicationContext.sendBroadcast(intent)
        return transition.token
    }

    private fun recordDistributorRegistrationLocked(
        prefs: SharedPreferences,
        cleanHost: String,
        cleanPkg: String,
    ): RegisterTransition {
        val prevDist = distributorForHostLocked(prefs, cleanHost)
        val existingToken = prefs.getString("$KEY_TOKEN_PREFIX$cleanHost", null)
            ?.takeIf { it.isNotBlank() }
        val switchingDistributor = prevDist != cleanPkg
        val resolved = if (!switchingDistributor && existingToken != null) {
            existingToken
        } else {
            UUID.randomUUID().toString()
        }
        bumpHostGenerationLocked(cleanHost)
        bumpHostWriteGenerationLocked(cleanHost)
        prefs.edit().apply {
            putString("$KEY_DISTRIBUTOR_PREFIX$cleanHost", cleanPkg)
            putString("$KEY_TOKEN_PREFIX$cleanHost", resolved)
            putString("$KEY_HOST_FOR_TOKEN_PREFIX$resolved", cleanHost)
            remove("$KEY_LAST_ERROR_PREFIX$cleanHost")
            if (switchingDistributor) {
                if (existingToken != null && existingToken != resolved) {
                    remove("$KEY_HOST_FOR_TOKEN_PREFIX$existingToken")
                }
                remove("$KEY_ENDPOINT_PREFIX$cleanHost")
                remove("$KEY_HAS_PUSH_PREFIX$cleanHost")
            }
        }.apply()
        return RegisterTransition(
            token = resolved,
            previousDistributor = prevDist.takeIf { switchingDistributor && !it.isNullOrEmpty() },
            previousToken = existingToken.takeIf { switchingDistributor && !it.isNullOrEmpty() },
        )
    }

    private fun sendUnregisterBroadcast(context: Context, pkg: String?, token: String?) {
        if (pkg.isNullOrEmpty() || token.isNullOrEmpty()) return
        val intent = Intent(ACTION_DISTRIBUTOR_UNREGISTER).apply {
            setPackage(pkg)
            putExtra(EXTRA_TOKEN, token)
        }
        context.applicationContext.sendBroadcast(intent)
    }

    fun unregisterForHost(context: Context, hostId: String) {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty()) return
        val (pkg, token) = synchronized(lock) {
            val prefs = pushPrefs(context)
            val dist = distributorForHostLocked(prefs, cleanHost)
            val tok = prefs.getString("$KEY_TOKEN_PREFIX$cleanHost", null)?.trim()
            bumpHostGenerationLocked(cleanHost)
            bumpHostWriteGenerationLocked(cleanHost)
            prefs.edit().apply {
                remove("$KEY_DISTRIBUTOR_PREFIX$cleanHost")
                remove("$KEY_TOKEN_PREFIX$cleanHost")
                remove("$KEY_ENDPOINT_PREFIX$cleanHost")
                remove("$KEY_LAST_ERROR_PREFIX$cleanHost")
                remove("$KEY_HAS_PUSH_PREFIX$cleanHost")
                if (!tok.isNullOrEmpty()) remove("$KEY_HOST_FOR_TOKEN_PREFIX$tok")
            }.apply()
            dist to tok
        }
        sendUnregisterBroadcast(context, pkg, token)
    }

    /**
     * Atomically updates `hasEnabledPushForHost` for [statusHostId] only if the current registered
     * UnifiedPush endpoint for [registeredHostId] still equals [expectedEndpoint] (pass `null` to
     * assert the host is still unregistered). Returns `false` if registration changed in flight.
     */
    internal fun updateHostPushStatusIfEndpointMatches(
        context: Context,
        registeredHostId: String,
        expectedEndpoint: String?,
        enabled: Boolean,
        statusHostId: String = registeredHostId,
    ): Boolean = synchronized(lock) {
        val cleanReg = registeredHostId.trim()
        val cleanStatus = statusHostId.trim()
        if (cleanReg.isEmpty() || cleanStatus.isEmpty()) return false
        val prefs = pushPrefs(context)
        val current = prefs.getString("$KEY_ENDPOINT_PREFIX$cleanReg", null)
            ?.takeIf { it.isNotBlank() }
        if (current != expectedEndpoint) return false
        bumpHostGenerationLocked(cleanStatus)
        bumpHostWriteGenerationLocked(cleanStatus)
        if (cleanReg != cleanStatus) {
            bumpHostGenerationLocked(cleanReg)
            bumpHostWriteGenerationLocked(cleanReg)
        }
        prefs.edit().putBoolean("$KEY_HAS_PUSH_PREFIX$cleanStatus", enabled).apply()
        true
    }

    internal fun recordEndpointForToken(context: Context, token: String, endpoint: String): String? =
        synchronized(lock) {
            val prefs = pushPrefs(context)
            val hostId = prefs.getString("$KEY_HOST_FOR_TOKEN_PREFIX$token", null)
                ?.takeIf { it.isNotBlank() } ?: return null
            bumpHostGenerationLocked(hostId)
            bumpHostWriteGenerationLocked(hostId)
            prefs.edit()
                .putString("$KEY_ENDPOINT_PREFIX$hostId", endpoint)
                .remove("$KEY_LAST_ERROR_PREFIX$hostId")
                .apply()
            hostId
        }

    internal fun clearRegistrationForToken(
        context: Context,
        token: String,
        errorMsg: String? = null,
    ): String? = synchronized(lock) {
        val prefs = pushPrefs(context)
        val hostId = prefs.getString("$KEY_HOST_FOR_TOKEN_PREFIX$token", null)
            ?.takeIf { it.isNotBlank() } ?: return null
        bumpHostGenerationLocked(hostId)
        bumpHostWriteGenerationLocked(hostId)
        prefs.edit().apply {
            remove("$KEY_ENDPOINT_PREFIX$hostId")
            remove("$KEY_HAS_PUSH_PREFIX$hostId")
            if (errorMsg.isNullOrBlank()) {
                remove("$KEY_DISTRIBUTOR_PREFIX$hostId")
                remove("$KEY_TOKEN_PREFIX$hostId")
                remove("$KEY_HOST_FOR_TOKEN_PREFIX$token")
                remove("$KEY_LAST_ERROR_PREFIX$hostId")
            } else {
                putString("$KEY_LAST_ERROR_PREFIX$hostId", errorMsg.take(180))
            }
        }.apply()
        hostId
    }

    /**
     * Refreshes `has_enabled_endpoints` from the connected host asynchronously so
     * [shouldStartTurnService] reflects the server's live push configuration.
     */
    fun refreshHostPushStatusAsync(
        scope: CoroutineScope,
        context: Context,
        hostId: String,
        wsUrl: String,
        token: String?,
    ) {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty() || wsUrl.isBlank()) return
        val appCtx = context.applicationContext
        val startGen = invalidateHostPushStatus(cleanHost)
        scope.launch(Dispatchers.IO) {
            val res = PushApiClient.listEndpoints(wsUrl, token)
            res.value?.let { data ->
                setHasEnabledPushForHost(
                    context = appCtx,
                    hostId = cleanHost,
                    enabled = data.hasEnabledEndpoints,
                    expectedGeneration = startGen,
                )
            }
        }
    }
}
