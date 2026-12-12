package dev.maklo.phonedeck

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The tile catalog, cleaning a saved layout, and how many columns a grid gets. */
class TilesTest {

    @Test
    fun catalogIsConsistent() {
        assertEquals("ids are unique", Tiles.IDS.size, Tiles.IDS.toSet().size)
        assertTrue(Tiles.IDS.containsAll(Tiles.DEFAULT_ORDER))
        // Every metric that had history before the editor existed still has it.
        val before = listOf(
            "cpu.load", "mem.load", "gpu.load", "gpu.temp", "gpu.power",
            "net.rx", "net.tx", "disk.read", "disk.write", "phone.battery",
        )
        assertTrue(Tiles.CHART_KEYS.containsAll(before))
        for (t in Tiles.ALL) for (l in t.lines) assertTrue(l.key in Tiles.CHART_KEYS)
    }

    @Test
    fun savedLayoutIsCleaned() {
        assertEquals(listOf("net", "cpu"), Tiles.clean(listOf("net", "nie-ma", "cpu", "net")))
        assertEquals(Tiles.DEFAULT_ORDER, Tiles.clean(emptyList()))
        assertEquals(Tiles.DEFAULT_ORDER, Tiles.clean(listOf("")))
    }

    @Test
    fun gridKeepsCellsWiderThanTall() {
        // The default 8 tiles: 4 x 2 on a landscape phone (904 x 330 dp), 2 x 4 in portrait.
        assertEquals(4, Tiles.gridColumns(8, 904f, 330f, 8f))
        assertEquals(2, Tiles.gridColumns(8, 390f, 780f, 8f))
        assertEquals(1, Tiles.gridColumns(1, 904f, 330f, 8f))
        assertEquals(3, Tiles.gridColumns(3, 904f, 330f, 8f))
        // The whole catalog in the editor, above its 44 dp strip.
        assertEquals(6, Tiles.gridColumns(Tiles.ALL.size, 904f, 278f, 8f))
    }
}
