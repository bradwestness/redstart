package cc.westness.redstart

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import androidx.annotation.RequiresApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.util.ArrayDeque
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicBoolean

data class DiscoveredLanHost(
    val name: String,
    val url: String,
    val cwd: String?,
    val serverHostId: String? = null,
)

/**
 * Discovers nearby `redstart-server` instances advertising `_redstart._tcp.` over LAN mDNS
 * and extracts their Tailscale `wss://` endpoint from TXT records for one-tap home onboarding.
 */
class LanDiscovery(context: Context) {
    private val nsdManager = context.applicationContext.getSystemService(Context.NSD_SERVICE) as? NsdManager
    private val directExecutor = Executor { it.run() }
    private val _hosts = MutableStateFlow<List<DiscoveredLanHost>>(emptyList())
    val hosts: StateFlow<List<DiscoveredLanHost>> = _hosts.asStateFlow()

    private val lock = Any()
    private var discoveryListener: NsdManager.DiscoveryListener? = null
    private val isDiscovering = AtomicBoolean(false)
    private val released = AtomicBoolean(false)
    private val activeInfoCallbacks = mutableListOf<Any>()
    private val pendingResolves = ArrayDeque<NsdServiceInfo>()
    private var resolveInFlight = false

    fun start() {
        val manager = nsdManager ?: return
        if (released.get()) return
        val listener = synchronized(lock) {
            if (released.get() || !isDiscovering.compareAndSet(false, true)) return
            createDiscoveryListener(manager).also { discoveryListener = it }
        }
        runCatching {
            manager.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
        }.onFailure {
            synchronized(lock) {
                if (discoveryListener === listener) {
                    discoveryListener = null
                    isDiscovering.set(false)
                }
            }
        }
    }

    fun stop() {
        val manager = nsdManager ?: return
        val (listener, callbacksSnapshot) = synchronized(lock) {
            val l = discoveryListener
            discoveryListener = null
            isDiscovering.set(false)
            pendingResolves.clear()
            val cbs = activeInfoCallbacks.toList()
            activeInfoCallbacks.clear()
            l to cbs
        }
        if (listener != null) {
            runCatching { manager.stopServiceDiscovery(listener) }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            unregisterInfoCallbacks(manager, callbacksSnapshot)
        }
    }

    fun release() {
        released.set(true)
        stop()
    }

    internal fun isDiscoveringForTest(): Boolean = isDiscovering.get()

    private fun createDiscoveryListener(manager: NsdManager): NsdManager.DiscoveryListener =
        object : NsdManager.DiscoveryListener {
            override fun onStartDiscoveryFailed(serviceType: String?, errorCode: Int) {
                clearListenerIfActive(this)
            }

            override fun onStopDiscoveryFailed(serviceType: String?, errorCode: Int) {
                clearListenerIfActive(this)
            }

            override fun onDiscoveryStarted(serviceType: String?) {
                synchronized(lock) {
                    if (discoveryListener === this) {
                        isDiscovering.set(true)
                    }
                }
            }

            override fun onDiscoveryStopped(serviceType: String?) {
                clearListenerIfActive(this)
            }

            override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                val active = synchronized(lock) { discoveryListener === this && !released.get() }
                if (!active) return
                resolveServiceInfo(manager, serviceInfo, this)
            }

            override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                val lostName = serviceInfo.serviceName ?: return
                _hosts.update { list -> list.filterNot { it.name.equals(lostName, ignoreCase = true) } }
            }
        }

    private fun clearListenerIfActive(listener: NsdManager.DiscoveryListener) {
        synchronized(lock) {
            if (discoveryListener === listener) {
                discoveryListener = null
                isDiscovering.set(false)
            }
        }
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private fun unregisterInfoCallbacks(manager: NsdManager, snapshot: List<Any>) {
        for (cb in snapshot) {
            (cb as? NsdManager.ServiceInfoCallback)?.let {
                runCatching { manager.unregisterServiceInfoCallback(it) }
            }
        }
    }

    private fun resolveServiceInfo(
        manager: NsdManager,
        info: NsdServiceInfo,
        expectedListener: NsdManager.DiscoveryListener,
    ) {
        if (released.get()) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            registerInfoCallbackApi34(manager, info, expectedListener)
        } else {
            enqueueLegacyResolve(manager, info, expectedListener)
        }
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private fun registerInfoCallbackApi34(
        manager: NsdManager,
        info: NsdServiceInfo,
        expectedListener: NsdManager.DiscoveryListener,
    ) {
        val cb = object : NsdManager.ServiceInfoCallback {
            override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {
                synchronized(lock) { activeInfoCallbacks.remove(this) }
            }

            override fun onServiceUpdated(serviceInfo: NsdServiceInfo) {
                val stillActive = synchronized(lock) {
                    !released.get() && discoveryListener === expectedListener && this in activeInfoCallbacks
                }
                if (!stillActive) {
                    synchronized(lock) { activeInfoCallbacks.remove(this) }
                    runCatching { manager.unregisterServiceInfoCallback(this) }
                    return
                }
                if (recordResolved(serviceInfo)) {
                    synchronized(lock) { activeInfoCallbacks.remove(this) }
                    runCatching { manager.unregisterServiceInfoCallback(this) }
                }
            }

            override fun onServiceLost() {
                synchronized(lock) { activeInfoCallbacks.remove(this) }
                runCatching { manager.unregisterServiceInfoCallback(this) }
            }

            override fun onServiceInfoCallbackUnregistered() {
                synchronized(lock) { activeInfoCallbacks.remove(this) }
            }
        }
        val registered = synchronized(lock) {
            if (discoveryListener !== expectedListener || released.get()) {
                false
            } else {
                activeInfoCallbacks.add(cb)
                true
            }
        }
        if (!registered) return
        val succeeded = runCatching {
            manager.registerServiceInfoCallback(info, directExecutor, cb)
            true
        }.getOrElse {
            synchronized(lock) { activeInfoCallbacks.remove(cb) }
            false
        }
        if (!succeeded) return
        val becameStale = synchronized(lock) {
            if (discoveryListener !== expectedListener || released.get()) {
                activeInfoCallbacks.remove(cb)
                true
            } else {
                false
            }
        }
        if (becameStale) {
            runCatching { manager.unregisterServiceInfoCallback(cb) }
        }
    }

    private fun enqueueLegacyResolve(
        manager: NsdManager,
        info: NsdServiceInfo,
        expectedListener: NsdManager.DiscoveryListener,
    ) {
        val next = synchronized(lock) {
            if (discoveryListener !== expectedListener) return
            pendingResolves.addLast(info)
            if (resolveInFlight) return
            resolveInFlight = true
            pendingResolves.removeFirst()
        }
        runLegacyResolve(manager, next)
    }

    private fun runLegacyResolve(manager: NsdManager, info: NsdServiceInfo) {
        @Suppress("DEPRECATION")
        runCatching {
            manager.resolveService(
                info,
                object : NsdManager.ResolveListener {
                    override fun onResolveFailed(serviceInfo: NsdServiceInfo?, errorCode: Int) {
                        drainNextLegacyResolve(manager)
                    }

                    override fun onServiceResolved(serviceInfo: NsdServiceInfo) {
                        val stillActive = synchronized(lock) { !released.get() && discoveryListener != null }
                        if (stillActive) recordResolved(serviceInfo)
                        drainNextLegacyResolve(manager)
                    }
                },
            )
        }.onFailure {
            drainNextLegacyResolve(manager)
        }
    }

    private fun drainNextLegacyResolve(manager: NsdManager) {
        val next = synchronized(lock) {
            if (pendingResolves.isEmpty() || discoveryListener == null) {
                pendingResolves.clear()
                resolveInFlight = false
                return
            }
            pendingResolves.removeFirst()
        }
        runLegacyResolve(manager, next)
    }

    private fun recordResolved(info: NsdServiceInfo): Boolean {
        val attrs = info.attributes ?: return false
        val host = parseDiscoveredHost(
            rawUrl = attrs["url"]?.toString(Charsets.UTF_8),
            rawName = attrs["name"]?.toString(Charsets.UTF_8),
            fallbackServiceName = info.serviceName,
            rawCwd = attrs["cwd"]?.toString(Charsets.UTF_8),
            rawHostId = attrs["host_id"]?.toString(Charsets.UTF_8),
        ) ?: return false
        _hosts.update { existing ->
            val filtered = existing.filterNot { it.url == host.url }
            filtered + host
        }
        return true
    }

    companion object {
        private const val SERVICE_TYPE = "_redstart._tcp."

        internal fun parseDiscoveredHost(
            rawUrl: String?,
            rawName: String?,
            fallbackServiceName: String?,
            rawCwd: String?,
            rawHostId: String? = null,
        ): DiscoveredLanHost? {
            val url = rawUrl?.trim().orEmpty()
            if (url.isBlank()) return null
            val origin = ServerUrlResolver.normalizedOrigin(url) ?: return null
            if (origin.scheme != "wss") return null

            val cleanName = rawName?.let(IntentSecurityHelper::sanitizeSingleLineDisplay)
                ?.takeIf { it.isNotBlank() }
                ?: fallbackServiceName?.let(IntentSecurityHelper::sanitizeSingleLineDisplay)
                    ?.takeIf { it.isNotBlank() }
                ?: "Redstart"
            val cleanCwd = rawCwd?.trim()
                ?.takeIf { it.isNotBlank() && !IntentSecurityHelper.containsForbiddenChars(it, allowNewlines = false) }
            val cleanHostId = rawHostId?.trim()
                ?.takeIf { it.isNotBlank() && it.length <= 128 && it.all { ch -> ch.isLetterOrDigit() || ch == '-' || ch == '_' || ch == '.' } }
            return DiscoveredLanHost(name = cleanName, url = url, cwd = cleanCwd, serverHostId = cleanHostId)
        }
    }
}
