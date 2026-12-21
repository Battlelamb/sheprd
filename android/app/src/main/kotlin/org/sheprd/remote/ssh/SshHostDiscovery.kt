package org.sheprd.remote.ssh

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

data class DiscoveredSshHost(
    val id: String,
    val name: String,
    val host: String,
    val port: Int,
)

/**
 * Discovers `_ssh._tcp.` hosts on the local Wi-Fi network via Android's [NsdManager]
 * while the SSH installer sheet is visible.
 */
class SshHostDiscovery(context: Context) {
    private val appContext = context.applicationContext
    private val nsd = appContext.getSystemService(Context.NSD_SERVICE) as? NsdManager
    private val wifi = appContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager

    private val _hosts = MutableStateFlow<List<DiscoveredSshHost>>(emptyList())
    val hosts: StateFlow<List<DiscoveredSshHost>> = _hosts.asStateFlow()

    private var listener: NsdManager.DiscoveryListener? = null
    private var multicastLock: WifiManager.MulticastLock? = null

    fun start() {
        val manager = nsd ?: return
        if (listener != null) return
        runCatching {
            val lock = wifi?.createMulticastLock("sheprd-ssh-mdns")?.apply {
                setReferenceCounted(false)
                acquire()
            }
            multicastLock = lock
            val next = object : NsdManager.DiscoveryListener {
                override fun onDiscoveryStarted(regType: String) = Unit
                override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) = stop()
                override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) = Unit
                override fun onDiscoveryStopped(serviceType: String) = Unit

                override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                    val name = serviceInfo.serviceName ?: return
                    @Suppress("DEPRECATION")
                    manager.resolveService(
                        serviceInfo,
                        object : NsdManager.ResolveListener {
                            override fun onResolveFailed(info: NsdServiceInfo, errorCode: Int) = Unit
                            override fun onServiceResolved(info: NsdServiceInfo) {
                                @Suppress("DEPRECATION")
                                val addr = info.host?.hostAddress ?: return
                                val port = if (info.port in 1..65535) info.port else 22
                                val entry = DiscoveredSshHost(
                                    id = "${info.serviceName}|$addr|$port",
                                    name = info.serviceName ?: name,
                                    host = addr,
                                    port = port,
                                )
                                _hosts.update { cur ->
                                    (cur.filterNot { it.name == entry.name } + entry)
                                        .sortedBy { it.name.lowercase() }
                                }
                            }
                        },
                    )
                }

                override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                    val name = serviceInfo.serviceName ?: return
                    _hosts.update { cur -> cur.filterNot { it.name == name } }
                }
            }
            listener = next
            manager.discoverServices("_ssh._tcp.", NsdManager.PROTOCOL_DNS_SD, next)
        }
    }

    fun stop() {
        val current = listener
        listener = null
        if (current != null) {
            runCatching { nsd?.stopServiceDiscovery(current) }
        }
        runCatching {
            if (multicastLock?.isHeld == true) multicastLock?.release()
        }
        multicastLock = null
    }
}
