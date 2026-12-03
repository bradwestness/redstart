package cc.westness.redstart

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.util.concurrent.Executors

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

    private var discoveryListener: NsdManager.DiscoveryListener? = null
    private var isDiscovering = false

    fun start() {
        val manager = nsdManager ?: return
        if (isDiscovering) return
        val listener = object : NsdManager.DiscoveryListener {
            override fun onStartDiscoveryFailed(serviceType: String?, errorCode: Int) {
                isDiscovering = false
            }

            override fun onStopDiscoveryFailed(serviceType: String?, errorCode: Int) {
                isDiscovering = false
            }

            override fun onDiscoveryStarted(serviceType: String?) {
                isDiscovering = true
            }

            override fun onDiscoveryStopped(serviceType: String?) {
                isDiscovering = false
            }

            override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                resolveServiceInfo(manager, serviceInfo)
            }

            override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                val lostName = serviceInfo.serviceName ?: return
                _hosts.update { list -> list.filterNot { it.name.equals(lostName, ignoreCase = true) } }
            }
        }
        discoveryListener = listener
        runCatching {
            manager.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
        }
    }

    fun stop() {
        val manager = nsdManager ?: return
        val listener = discoveryListener ?: return
        discoveryListener = null
        isDiscovering = false
        runCatching { manager.stopServiceDiscovery(listener) }
    }

    fun release() {
        stop()
        executor.shutdownNow()
    }

    private fun resolveServiceInfo(manager: NsdManager, info: NsdServiceInfo) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            runCatching {
                manager.registerServiceInfoCallback(
                    info,
                    executor,
                    object : NsdManager.ServiceInfoCallback {
                        override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {}
                        override fun onServiceUpdated(serviceInfo: NsdServiceInfo) {
                            recordResolved(serviceInfo)
                            runCatching { manager.unregisterServiceInfoCallback(this) }
                        }

                        override fun onServiceLost() {}
                        override fun onServiceInfoCallbackUnregistered() {}
                    },
                )
            }
        } else {
            @Suppress("DEPRECATION")
            runCatching {
                manager.resolveService(
                    info,
                    object : NsdManager.ResolveListener {
                        override fun onResolveFailed(serviceInfo: NsdServiceInfo?, errorCode: Int) {}
                        override fun onServiceResolved(serviceInfo: NsdServiceInfo) {
                            recordResolved(serviceInfo)
                        }
                    },
                )
            }
        }
    }

    private fun recordResolved(info: NsdServiceInfo) {
        val attrs = info.attributes ?: return
        val url = attrs["url"]?.toString(Charsets.UTF_8)?.trim().orEmpty()
        if (url.isBlank()) return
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
