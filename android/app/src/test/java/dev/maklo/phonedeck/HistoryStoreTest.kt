package dev.maklo.phonedeck

import java.io.File
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The persistent chart history: ring slots, persistence across reopen, layout
 * changes, and bucket averaging. Plain JVM tests: the store uses java.nio only.
 */
class HistoryStoreTest {

    private val keys = listOf("a", "b")

    private fun file(): File = File(Files.createTempDirectory("pdh").toFile(), "tier.bin")

    private fun rows(t: Tier, col: Int, from: Long, to: Long): List<Triple<Long, Float, Float>> {
        val out = ArrayList<Triple<Long, Float, Float>>()
        t.forEach(col, from, to) { s, a, p -> out += Triple(s, a, p) }
        return out
    }

    @Test
    fun rowRoundTripAndPersistsAcrossReopen() {
        val f = file()
        val t = Tier(f, 10_000, 6, keys)
        t.write(100, floatArrayOf(1f, Float.NaN), floatArrayOf(2f, Float.NaN))
        assertEquals(listOf(Triple(1_000_000L, 1f, 2f)), rows(t, 0, 1_000_000, 1_010_000))
        assertTrue(rows(t, 1, 1_000_000, 1_010_000).single().second.isNaN())

        // Same layout: the data is still there for a new instance (a restarted app).
        val again = Tier(f, 10_000, 6, keys)
        assertEquals(listOf(Triple(1_000_000L, 1f, 2f)), rows(again, 0, 990_000, 1_040_000))
        assertEquals(1 to 1_000_000L, again.coverage())
    }

    @Test
    fun differentLayoutStartsOver() {
        val f = file()
        // An old file with another layout (written without mapping it).
        RandomAccessFile(f, "rw").use { it.setLength(Tier.HEADER + 6L * 24); it.write(byteArrayOf(9, 0, 0, 0, 1, 2, 3)) }
        val t = Tier(f, 10_000, 6, listOf("a"))
        assertEquals(0 to 0L, t.coverage())
        assertEquals(Tier.HEADER + 6L * 16, f.length())
    }

    @Test
    fun newMetricsKeepTheHistoryOfTheOthers() {
        val f = file()
        // A file written for metrics a, b, by hand: Windows cannot replace a file that is still mapped.
        val sig = "PDH1|10000|6|a,b".toByteArray()
        RandomAccessFile(f, "rw").use { raf ->
            raf.setLength(Tier.HEADER + 6L * 24)
            val head = ByteBuffer.allocate(Tier.HEADER).order(ByteOrder.LITTLE_ENDIAN)
            head.putInt(0, sig.size)
            sig.forEachIndexed { i, x -> head.put(4 + i, x) }
            raf.write(head.array())
            val row = ByteBuffer.allocate(24).order(ByteOrder.LITTLE_ENDIAN)
            row.putLong(0, 1_000_000L) // bucket 100: slot 100 % 6 = 4
            row.putFloat(8, 1f).putFloat(12, 2f) // a: avg, peak
            row.putFloat(16, 3f).putFloat(20, 4f) // b
            raf.seek(Tier.HEADER + 4L * 24)
            raf.write(row.array())
        }
        val t = Tier(f, 10_000, 6, listOf("b", "c", "a"))
        assertEquals(listOf(Triple(1_000_000L, 3f, 4f)), rows(t, 0, 1_000_000, 1_010_000))
        assertTrue("a new metric has no history, not zeros", rows(t, 1, 1_000_000, 1_010_000).single().second.isNaN())
        assertEquals(listOf(Triple(1_000_000L, 1f, 2f)), rows(t, 2, 1_000_000, 1_010_000))
        assertEquals(Tier.HEADER + 6L * 32, f.length())
    }

    @Test
    fun staleRowsFromEarlierLapsAreSkipped() {
        val t = Tier(file(), 10_000, 6, keys)
        t.write(100, floatArrayOf(1f, 1f), floatArrayOf(1f, 1f))
        t.write(106, floatArrayOf(7f, 7f), floatArrayOf(7f, 7f)) // same slot, one lap later
        assertTrue(rows(t, 0, 1_000_000, 1_010_000).isEmpty())
        assertEquals(listOf(Triple(1_060_000L, 7f, 7f)), rows(t, 0, 1_060_000, 1_070_000))
        // A window longer than the ring visits each slot once, newest lap only.
        assertEquals(1, rows(t, 0, 0, 1_070_000).size)
    }

    @Test
    fun recorderAveragesAndKeepsPeaks() {
        val t = Tier(file(), 10_000, 6, keys)
        val r = BucketRecorder(t)
        r.add(1_000_000, floatArrayOf(1f, Float.NaN))
        r.add(1_005_000, floatArrayOf(3f, 5f))
        r.add(1_010_000, floatArrayOf(10f, 10f)) // next bucket: row 100 is written
        assertEquals(listOf(Triple(1_000_000L, 2f, 3f)), rows(t, 0, 1_000_000, 1_010_000))
        assertEquals(listOf(Triple(1_000_000L, 5f, 5f)), rows(t, 1, 1_000_000, 1_010_000))
    }

    @Test
    fun partialWriteKeepsAccumulating() {
        val t = Tier(file(), 10_000, 6, keys)
        val r = BucketRecorder(t)
        r.add(1_000_000, floatArrayOf(2f, 2f))
        r.writeCurrent() // app went to the background mid-bucket
        assertEquals(2f, rows(t, 0, 1_000_000, 1_010_000).single().second)
        r.add(1_001_000, floatArrayOf(4f, 4f))
        r.add(1_010_000, floatArrayOf(0f, 0f))
        assertEquals(Triple(1_000_000L, 3f, 4f), rows(t, 0, 1_000_000, 1_010_000).single())
    }
}
