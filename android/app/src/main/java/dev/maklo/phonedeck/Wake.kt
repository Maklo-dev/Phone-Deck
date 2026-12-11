package dev.maklo.phonedeck

import android.content.Context
import android.content.SharedPreferences
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Build
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress

/**
 * Wake-on-LAN from the phone: a "magic packet" (6 × 0xFF, then the PC's MAC 16
 * times) broadcast to the PC's subnet. The PC's network adapter listens for it
 * even while the PC is off, and powers the PC on.
 *
 * It must go over Wi-Fi in the PC's home network: with the PC off, the USB link
 * is gone, and mobile data cannot reach the home network.
 */
object Wake {
    /** Discard (9) and echo (7): the usual Wake-on-LAN ports. The adapter does not care. */
    private val PORTS = intArrayOf(9, 7)

    /** 6 × 0xFF, then the 6-byte MAC 16 times: 102 bytes. */
    fun magicPacket(mac: Long): ByteArray {
        val p = ByteArray(102)
        for (i in 0 until 6) p[i] = 0xFF.toByte()
        for (rep in 0 until 16) {
            for (i in 0 until 6) p[6 + rep * 6 + i] = (mac ushr (8 * (5 - i))).toByte()
        }
        return p
    }

    fun mask(prefix: Int): Int = if (prefix <= 0) 0 else -1 shl (32 - prefix.coerceAtMost(32))

    /** The subnet's broadcast address: every host bit set. */
    fun broadcast(ipv4: Int, prefix: Int): Int = ipv4 or mask(prefix).inv()

    fun sameSubnet(a: Int, b: Int, prefix: Int): Boolean = ((a xor b) and mask(prefix)) == 0

    fun ipText(ip: Int) = "${ip ushr 24}.${(ip ushr 16) and 0xFF}.${(ip ushr 8) and 0xFF}.${ip and 0xFF}"

    fun macText(mac: Long) = (5 downTo 0).joinToString(":") { "%02x".format((mac ushr (8 * it)) and 0xFF) }

    private fun ipBytes(ip: Int) = byteArrayOf((ip ushr 24).toByte(), (ip ushr 16).toByte(), (ip ushr 8).toByte(), ip.toByte())

    /** The phone's Wi-Fi network, with its IPv4 address and prefix length. */
    class WifiLink(val network: Network, val ipv4: Int, val prefix: Int)

    /** Null while Wi-Fi is off or not connected. */
    @Suppress("DEPRECATION") // allNetworks: still the simplest way from API 21 up
    fun wifi(context: Context): WifiLink? {
        val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return null
        for (n in cm.allNetworks) {
            val caps = cm.getNetworkCapabilities(n) ?: continue
            if (!caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) continue
            val la = cm.getLinkProperties(n)?.linkAddresses?.firstOrNull { it.address is Inet4Address } ?: continue
            val b = la.address.address
            val ip = ((b[0].toInt() and 0xFF) shl 24) or ((b[1].toInt() and 0xFF) shl 16) or
                ((b[2].toInt() and 0xFF) shl 8) or (b[3].toInt() and 0xFF)
            return WifiLink(n, ip, la.prefixLength)
        }
        return null
    }

    sealed interface Result {
        /** Sent over Wi-Fi; [sameNetwork] false: the phone's Wi-Fi is not the PC's subnet. */
        data class Sent(val sameNetwork: Boolean) : Result

        object NoWifi : Result

        data class Failed(val message: String) : Result
    }

    /**
     * Sends the packet three times to the PC's subnet broadcast and to
     * 255.255.255.255 (a single UDP packet may get lost). Blocking: call it off
     * the UI thread.
     */
    fun send(context: Context, t: WakeTarget): Result {
        val link = wifi(context) ?: return Result.NoWifi
        val packet = magicPacket(t.mac)
        val targets = listOf(
            InetAddress.getByAddress(ipBytes(broadcast(t.ipv4, t.prefix))),
            InetAddress.getByAddress(ipBytes(-1)),
        )
        return try {
            DatagramSocket().use { s ->
                // Through Wi-Fi even when mobile data is the default network.
                if (Build.VERSION.SDK_INT >= 22) link.network.bindSocket(s)
                s.broadcast = true
                repeat(3) { round ->
                    for (to in targets) for (port in PORTS) s.send(DatagramPacket(packet, packet.size, to, port))
                    if (round < 2) Thread.sleep(150)
                }
            }
            Result.Sent(sameSubnet(link.ipv4, t.ipv4, t.prefix))
        } catch (e: Exception) {
            Result.Failed(e.message ?: e.javaClass.simpleName)
        }
    }

    /** What to check when the PC did not come up; "\n" breaks lines. */
    fun hints(t: WakeTarget): String = when {
        t.armed == false ->
            "Windows nie pozwala karcie sieciowej budzić PC:\nMenedżer urządzeń → karta → Zarządzanie energią"
        !t.wired -> "PC łączy się przez Wi-Fi; budzić da się zwykle\ntylko kartę podłączoną kablem"
        else -> "Sprawdź Wake-on-LAN w BIOS-ie (budzenie przez PCI-E\nwłączone, ErP wyłączone). Z uśpienia działa łatwiej."
    }

    /** One line for the Lista tab: what the phone would wake and whether it can from here. */
    fun summary(context: Context, t: WakeTarget?, noAdapter: Boolean): String {
        if (t == null) {
            return if (noAdapter) "PC nie ma karty sieciowej, która mogłaby go obudzić"
            else "jeszcze nie wiem jak (połącz z agentem w nowej wersji)"
        }
        val link = wifi(context)
        val ready = when {
            link == null -> "włącz Wi-Fi w telefonie"
            !sameSubnet(link.ipv4, t.ipv4, t.prefix) -> "telefon jest w innej sieci Wi-Fi niż PC"
            t.armed == false -> "Windows nie pozwala karcie budzić PC"
            else -> "gotowe"
        }
        return "${t.adapter} (${macText(t.mac)}, ${ipText(t.ipv4)}/${t.prefix}" +
            (if (t.wired) ", kabel" else ", Wi-Fi") + ") · " + ready
    }

    fun save(p: SharedPreferences, t: WakeTarget) {
        p.edit()
            .putString("wake_adapter", t.adapter)
            .putLong("wake_mac", t.mac)
            .putInt("wake_ip", t.ipv4)
            .putInt("wake_prefix", t.prefix)
            .putBoolean("wake_wired", t.wired)
            .putInt("wake_armed", when (t.armed) { true -> 1; false -> 0; null -> -1 })
            .apply()
    }

    fun load(p: SharedPreferences): WakeTarget? {
        if (!p.contains("wake_mac")) return null
        return WakeTarget(
            adapter = p.getString("wake_adapter", "") ?: "",
            mac = p.getLong("wake_mac", 0),
            ipv4 = p.getInt("wake_ip", 0),
            prefix = p.getInt("wake_prefix", 24),
            wired = p.getBoolean("wake_wired", true),
            armed = when (p.getInt("wake_armed", -1)) { 1 -> true; 0 -> false; else -> null },
        )
    }
}
