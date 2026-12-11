package dev.maklo.phonedeck

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The Wake-on-LAN packet and the address arithmetic behind it. */
class WakeTest {

    private fun ip(a: Int, b: Int, c: Int, d: Int) = (a shl 24) or (b shl 16) or (c shl 8) or d

    @Test
    fun magicPacketIsSixFfThenTheMacSixteenTimes() {
        val p = Wake.magicPacket(0x02005EABCDEFL)
        assertEquals(102, p.size)
        for (i in 0 until 6) assertEquals(0xFF.toByte(), p[i])
        val mac = byteArrayOf(0x02, 0x00, 0x5E, 0xAB.toByte(), 0xCD.toByte(), 0xEF.toByte())
        for (rep in 0 until 16) {
            for (i in 0 until 6) assertEquals("copy $rep byte $i", mac[i], p[6 + rep * 6 + i])
        }
    }

    @Test
    fun broadcastSetsEveryHostBit() {
        assertEquals(ip(192, 168, 1, 255), Wake.broadcast(ip(192, 168, 1, 42), 24))
        assertEquals(ip(10, 1, 255, 255), Wake.broadcast(ip(10, 1, 2, 3), 16))
        assertEquals(ip(172, 16, 3, 255), Wake.broadcast(ip(172, 16, 2, 9), 23))
        assertEquals(ip(192, 168, 1, 42), Wake.broadcast(ip(192, 168, 1, 42), 32))
        assertEquals(-1, Wake.broadcast(ip(192, 168, 1, 42), 0))
    }

    @Test
    fun sameSubnetComparesOnlyTheNetworkPart() {
        assertTrue(Wake.sameSubnet(ip(192, 168, 1, 42), ip(192, 168, 1, 7), 24))
        assertFalse(Wake.sameSubnet(ip(192, 168, 1, 42), ip(192, 168, 2, 7), 24))
        assertTrue(Wake.sameSubnet(ip(192, 168, 1, 42), ip(192, 168, 2, 7), 16))
        // The phone's USB tethering subnet is not the home network.
        assertFalse(Wake.sameSubnet(ip(10, 0, 0, 7), ip(192, 168, 1, 42), 24))
    }

    @Test
    fun textForms() {
        assertEquals("192.168.1.255", Wake.ipText(ip(192, 168, 1, 255)))
        assertEquals("02:00:5e:ab:cd:ef", Wake.macText(0x02005EABCDEFL))
    }
}
