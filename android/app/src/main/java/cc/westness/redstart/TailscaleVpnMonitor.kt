package cc.westness.redstart

import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.provider.Settings
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.net.URI

/**
 * Pure URL/IP detection helpers for Tailscale endpoints (`.ts.net` MagicDNS, `100.64.0.0/10`
 * CGNAT IPv4, and `fd7a:115c:a1e0::/48` Tailscale IPv6 ULA).
 */
object TailscaleDetector {
    fun isTailscaleUrl(rawUrl: String): Boolean {
        val trimmed = rawUrl.trim()
        if (trimmed.isEmpty()) return false
        val host = runCatching { URI(trimmed).host }
            .getOrNull()
            ?.trim('[', ']')
            ?.lowercase()
            ?: return trimmed.contains(".ts.net", ignoreCase = true)
        if (host.endsWith(".ts.net")) return true
        return isTailscaleAddress(host)
    }

    fun isTailscaleAddress(hostAddress: String): Boolean {
        val clean = hostAddress.trim().substringBefore('%').lowercase()
        if (clean.startsWith("fd7a:115c:a1e0:")) return true
        val parts = clean.split('.')
        if (parts.size == 4) {
            val a = parts[0].toIntOrNull() ?: return false
            val b = parts[1].toIntOrNull() ?: return false
            val c = parts[2].toIntOrNull() ?: return false
            val d = parts[3].toIntOrNull() ?: return false
            if (c !in 0..255 || d !in 0..255) return false
            // Tailscale uses CGNAT 100.64.0.0/10 (100.64.0.0 .. 100.127.255.255)
            return a == 100 && b in 64..127
        }
        return false
    }

    fun isLikelyUnreachableError(message: String?): Boolean {
        val low = message?.lowercase().orEmpty()
        if (low.isBlank()) return false
        return low.contains("lookup") ||
            low.contains("name or service") ||
            low.contains("no address associated") ||
            low.contains("nodename") ||
            low.contains("unreachable") ||
            low.contains("timed out") ||
            low.contains("timeout") ||
            low.contains("connection refused") ||
            low.contains("failed to connect") ||
            low.contains("no route to host")
    }
}

/**
 * Live reactive monitor for Android VPN / Tailscale connectivity using [ConnectivityManager].
 *
 * Emits updates immediately whenever the user toggles Tailscale on or off so Redstart can show
 * a friendly reminder when disconnected and automatically reconnect once Tailscale comes back up.
 */
class TailscaleVpnMonitor(context: Context) {
    private val appContext = context.applicationContext
    private val cm = appContext.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
    private val _vpnActive = MutableStateFlow(queryVpnActive())
    val vpnActive: StateFlow<Boolean> = _vpnActive.asStateFlow()

    private var callback: ConnectivityManager.NetworkCallback? = null

    init {
        register()
    }

    fun isVpnCurrentlyActive(): Boolean {
        val active = queryVpnActive()
        _vpnActive.value = active
        return active
    }

    fun release() {
        val cb = callback ?: return
        callback = null
        runCatching { cm?.unregisterNetworkCallback(cb) }
    }

    private fun register() {
        val manager = cm ?: return
        val request = runCatching {
            NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_VPN)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                .build()
        }.getOrNull() ?: return

        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                _vpnActive.value = true
            }

            override fun onLost(network: Network) {
                _vpnActive.value = queryVpnActive()
            }

            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
                _vpnActive.value = caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) || queryVpnActive()
            }
        }
        runCatching {
            manager.registerNetworkCallback(request, cb)
            callback = cb
        }
    }

    @Suppress("DEPRECATION")
    private fun queryVpnActive(): Boolean {
        val manager = cm ?: return false
        return runCatching {
            val activeCaps = manager.activeNetwork?.let { manager.getNetworkCapabilities(it) }
            if (activeCaps?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true) {
                return@runCatching true
            }
            // Also scan all networks because split-tunnel VPNs like Tailscale may not always be
            // reported as the single `activeNetwork` on all Android OEM builds.
            manager.allNetworks.any { net ->
                val caps = manager.getNetworkCapabilities(net)
                if (caps?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true) {
                    return@any true
                }
                val lp = manager.getLinkProperties(net)
                val hasTsAddr = lp?.linkAddresses?.any { la ->
                    val hostAddr = la.address?.hostAddress.orEmpty()
                    TailscaleDetector.isTailscaleAddress(hostAddr)
                } == true
                val hasTsDomain = lp?.domains?.contains("ts.net", ignoreCase = true) == true
                hasTsAddr || hasTsDomain
            }
        }.getOrDefault(false)
    }

    companion object {
        private const val TAILSCALE_PACKAGE = "com.tailscale.ipn"

        /**
         * Opens the Tailscale Android app if installed, otherwise falls back to system VPN settings.
         */
        fun openTailscaleOrVpnSettings(context: Context): Boolean {
            val launchIntent = runCatching {
                context.packageManager.getLaunchIntentForPackage(TAILSCALE_PACKAGE)
            }.getOrNull()
            if (launchIntent != null) {
                launchIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                return runCatching {
                    context.startActivity(launchIntent)
                    true
                }.getOrDefault(false)
            }
            val vpnSettings = Intent(Settings.ACTION_VPN_SETTINGS).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            return runCatching {
                context.startActivity(vpnSettings)
                true
            }.getOrDefault(false)
        }
    }
}
