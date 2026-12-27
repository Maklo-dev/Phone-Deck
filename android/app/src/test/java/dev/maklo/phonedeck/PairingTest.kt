package dev.maklo.phonedeck

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** The answer to the agent's challenge must be the one crates/agent/src/auth.rs computes. */
class PairingTest {

    private fun hex(b: ByteArray) = b.joinToString("") { "%02x".format(it) }

    @Test
    fun proofIsTheOneTheAgentExpects() {
        // The same key, nonce and answer as in the agent's test.
        val key = ByteArray(32) { it.toByte() }
        val nonce = ByteArray(16) { (0xa0 + it).toByte() }
        assertEquals("b1489727b2602a0e047cb237580a4c795aaf9023c5bc6b0b865c7fa17e0a2367", hex(Pairing.sign(key, nonce)))
    }

    @Test
    fun keysAreSixtyFourHexDigits() {
        assertArrayEquals(ByteArray(32) { 0xab.toByte() }, Pairing.parse("ab".repeat(32)))
        assertNull(Pairing.parse("ab".repeat(31)))
        assertNull(Pairing.parse("xy".repeat(32)))
        assertNull(Pairing.parse(""))
    }
}
