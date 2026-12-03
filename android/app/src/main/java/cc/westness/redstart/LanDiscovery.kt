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
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

data class DiscoveredLanHost(
    val name: String,
    val url: String,
    val cwd: String?,
)

/**
 * Discovers nearby `redstart-server` instances advertising `_redstart._tcp.` over LAN mDNS
 * and extracts their Tailscale `wss://` endpoint from TXT records for one-tap home onboarding.
 */
class LanDiscovery(context: Context) {
    private val nsdManager = context.applicationContext.getSystemService(Context.NSD_SERVICE) as? NsdManager
    private val executor = Executors.newSingleThreadExecutor()
    private val _hosts = MutableStateFlow<List<DiscoveredLanHost>>(emptyList())
    val hosts: StateFlow<List<DiscoveredLanHost>> = _hosts.asStateFlow()

    private val lock = Any()
    private var discoveryListener: NsdManager.DiscoveryListener? = null
    private val isDiscovering = AtomicBoolean(false)
    private val activeInfoCallbacks = CopyOnWriteArrayList<Any>()
    private val pendingResolves = ArrayDeque<NsdServiceInfo>()
    private var resolveInFlight = false

    fun start() {
        val manager = nsdManager ?: return
        if (executor.isShutdown) return
        if (!isDiscovering.compareAndSet(false, true)) return
        val listener = object : NsdManager.DiscoveryListener {
            override fun onStartDiscoveryFailed(serviceType: String?, errorCode: Int) {
                isDiscovering.set(false)
                synchronized(lock) { discoveryListener = null }
            }

            override fun onStopDiscoveryFailed(serviceType: String?, errorCode: Int) {
                isDiscovering.set(false)
            }

            override fun onDiscoveryStarted(serviceType: String?) {
                isDiscovering.set(true)
            }

            override fun onDiscoveryStopped(serviceType: String?) {
                isDiscovering.set(false)
            }

            override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                resolveServiceInfo(manager, serviceInfo)
            }

            override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                val lostName = serviceInfo.serviceName ?: return
                _hosts.update { list -> list.filterNot { it.name.equals(lostName, ignoreCase = true) } }
            }
        }
        synchronized(lock) { discoveryListener = listener }
        runCatching {
            manager.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
        }.onFailure {
            isDiscovering.set(false)
            synchronized(lock) { discoveryListener = null }
        }
    }

    fun stop() {
        val manager = nsdManager ?: return
        val listener = synchronized(lock) {
            val l = discoveryListener
            discoveryListener = null
            pendingResolves.clear()
            resolveInFlight = false
            l
        }
        isDiscovering.set(false)
        if (listener != null) {
            runCatching { manager.stopServiceDiscovery(listener) }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            unregisterAllInfoCallbacks(manager)
        }
    }

    fun release() {
        stop()
        executor.shutdownNow()
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private fun unregisterAllInfoCallbacks(manager: NsdManager) {
        val snapshot = activeInfoCallbacks.toList()
        activeInfoCallbacks.clear()
        for (cb in snapshot) {
            (cb as? NsdManager.ServiceInfoCallback)?.let {
                runCatching { manager.unregisterServiceInfoCallback(it) }
            }
        }
    }

    private fun resolveServiceInfo(manager: NsdManager, info: NsdServiceInfo) {
        if (executor.isShutdown) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            registerInfoCallbackApi34(manager, info)
        } else {
            enqueueLegacyResolve(manager, info)
        }
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private fun registerInfoCallbackApi34(manager: NsdManager, info: NsdServiceInfo) {
        val cb = object : NsdManager.ServiceInfoCallback {
            override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {
                activeInfoCallbacks.remove(this)
            }

            override fun onServiceUpdated(serviceInfo: NsdServiceInfo) {
                recordResolved(serviceInfo)
                activeInfoCallbacks.remove(this)
                runCatching { manager.unregisterServiceInfoCallback(this) }
            }

            override fun onServiceLost() {}

            override fun onServiceInfoCallbackUnregistered() {
                activeInfoCallbacks.remove(this)
            }
        }
        activeInfoCallbacks.add(cb)
        runCatching {
            manager.registerServiceInfoCallback(info, executor, cb)
        }.onFailure {
            activeInfoCallbacks.remove(cb)
        }
    }

    private fun enqueueLegacyResolve(manager: NsdManager, info: NsdServiceInfo) {
        val next = synchronized(lock) {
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
                        recordResolved(serviceInfo)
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
            if (pendingResolves.isEmpty()) {
                resolveInFlight = false
                return
            }
            pendingResolves.removeFirst()
        }
        runLegacyResolve(manager, next)
    }

    private fun recordResolved(info: NsdServiceInfo) {
        val attrs = info.attributes ?: return
        val url = attrs["url"]?.toString(Charsets.UTF_8)?.trim().orEmpty()
        if (url.isBlank()) return
        val lower = url.lowercase()
        if (!lower.startsWith("wss://") && !lower.startsWith("ws://")) return
        val name = attrs["name"]?.toString(Charsets.UTF_8)?.trim()
            ?.takeIf { it.isNotBlank() }
            ?: info.serviceName
            ?: "Redstart"
        val cwd = attrs["cwd"]?.toString(Charsets.UTF_8)?.trim()?.takeIf { it.isNotBlank() }
        val host = DiscoveredLanHost(name = name, url = url, cwd = cwd)
        _hosts.update { existing ->
            val filtered = existing.filterNot { it.url == host.url }
            filtered + host
        }
    }

    companion object {
        private const val SERVICE_TYPE = "_redstart._tcp."
    }
}
