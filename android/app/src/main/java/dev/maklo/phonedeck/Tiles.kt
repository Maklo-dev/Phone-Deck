package dev.maklo.phonedeck

import kotlin.math.abs
import kotlin.math.ln

/** Latest real value of a metric (raw / scale), or null if the PC does not report it. */
typealias Lookup = (String) -> Float?

/** One series of a chart: the primary one is white, a second one grey. */
class Line(val key: String, val primary: Boolean = true)

/** A chart tile: what it shows and how. */
class Tile(
    /** Stable name, saved in the user's layout. */
    val id: String,
    val title: String,
    val lines: List<Line>,
    val min: Float,
    /** Fixed top of the scale; null = autoscale to the visible maximum. */
    val fixedMax: Float?,
    /** Autoscale never goes below this, so noise does not look like a spike. */
    val minMax: Float,
    val value: (Float) -> String,
    /** Second line under the value, from other metrics. */
    val detail: ((Lookup) -> String?)? = null,
    /** One bar per CPU core under the chart. */
    val coreBars: Boolean = false,
    /** Label for the top of an autoscaled chart; defaults to [value]. */
    val scale: ((Float) -> String)? = null,
    /** Top of the scale from another metric (VRAM: the card's total). */
    val maxOf: ((Lookup) -> Float?)? = null,
)

/**
 * Every chart tile the phone can show. The user picks which and in what order
 * (hold a finger on the charts); every metric a tile draws is also kept in the
 * long-term history, whether the tile is shown or not, so a tile added later
 * already has its past.
 */
object Tiles {
    val ALL: List<Tile> = listOf(
        Tile("cpu", "CPU", listOf(Line("cpu.load")), 0f, 100f, 100f, { pct(it) }, coreBars = true),
        Tile("ram", "RAM", listOf(Line("mem.load")), 0f, 100f, 100f, { pct(it) }, detail = { l ->
            pair(l, "mem.used", "mem.total") { u, t -> "%.1f / %.0f GB".format(u / 1024, t / 1024) }
        }),
        Tile("gpu", "GPU", listOf(Line("gpu.load")), 0f, 100f, 100f, { pct(it) }, detail = { l ->
            l("gpu.clock")?.let { "%.0f MHz".format(it) }
        }),
        Tile("gpu_temp", "GPU · TEMPERATURA", listOf(Line("gpu.temp")), 20f, null, 80f, { "%.0f°".format(it) },
            detail = { l -> l("gpu.fan")?.let { "wentylator %.0f%%".format(it) } }),
        Tile("gpu_power", "GPU · MOC", listOf(Line("gpu.power")), 0f, null, 100f, { "%.0f W".format(it) },
            detail = { l ->
                pair(l, "gpu.mem.used", "gpu.mem.total") { u, t -> "VRAM %.1f / %.0f GB".format(u / 1024, t / 1024) }
            }),
        Tile("net", "SIEĆ", listOf(Line("net.rx"), Line("net.tx", primary = false)), 0f, null, 64f,
            { "↓ " + rate(it) }, detail = { l -> l("net.tx")?.let { "↑ " + rate(it) } }, scale = { rate(it) }),
        Tile("disk", "DYSK", listOf(Line("disk.read"), Line("disk.write", primary = false)), 0f, null, 1024f,
            { "R " + rate(it) }, detail = { l ->
                val w = l("disk.write")
                val busy = l("disk.busy")
                if (w != null && busy != null) "W ${rate(w)} · ${pct(busy)} zajęty" else null
            }, scale = { rate(it) }),
        Tile("phone", "TELEFON", listOf(Line("phone.battery")), 0f, 100f, 100f, { pct(it) }, detail = { l ->
            l("phone.temp")?.let { "%.1f °C".format(it) }
        }),
        // Not shown by default: added from the editor.
        Tile("vram", "GPU · PAMIĘĆ", listOf(Line("gpu.mem.used")), 0f, null, 1024f, { "%.1f GB".format(it / 1024) },
            detail = { l -> l("gpu.mem.total")?.let { "z %.0f GB".format(it / 1024) } },
            scale = { "%.0f GB".format(it / 1024) }, maxOf = { l -> l("gpu.mem.total") }),
        Tile("gpu_clock", "GPU · ZEGAR", listOf(Line("gpu.clock")), 0f, null, 1000f, { "%.0f MHz".format(it) },
            detail = { l -> l("gpu.load")?.let { "obciążenie ${pct(it)}" } }),
        Tile("gpu_fan", "GPU · WENTYLATOR", listOf(Line("gpu.fan")), 0f, 100f, 100f, { pct(it) },
            detail = { l -> l("gpu.temp")?.let { "%.0f°".format(it) } }),
        Tile("disk_busy", "DYSK · ZAJĘTOŚĆ", listOf(Line("disk.busy")), 0f, 100f, 100f, { pct(it) }, detail = { l ->
            pair(l, "disk.read", "disk.write") { r, w -> "R ${rate(r)} · W ${rate(w)}" }
        }),
        Tile("phone_temp", "TELEFON · TEMPERATURA", listOf(Line("phone.temp")), 20f, null, 45f,
            { "%.1f°".format(it) }, detail = { l -> l("phone.battery")?.let { "bateria ${pct(it)}" } }),
    )

    val IDS: List<String> = ALL.map { it.id }

    /** What a fresh install shows. */
    val DEFAULT_ORDER = listOf("cpu", "ram", "gpu", "gpu_temp", "gpu_power", "net", "disk", "phone")

    /** Every metric some tile draws: what the long-term history keeps. */
    val CHART_KEYS: List<String> = ALL.flatMap { t -> t.lines.map { it.key } }.distinct()

    private val byId = ALL.associateBy { it.id }
    private val indexById = IDS.withIndex().associate { it.value to it.index }

    fun byId(id: String): Tile? = byId[id]

    /** Position in [ALL]: a stable slot for per-tile caches. */
    fun indexOf(id: String): Int = indexById[id] ?: -1

    /** Known ids, each once, in the given order; the default when none is left. */
    fun clean(order: List<String>): List<String> =
        order.filter { it in indexById }.distinct().ifEmpty { DEFAULT_ORDER }

    /** Cells about this much wider than tall read best: a chart needs width, the text height. */
    private const val CELL_ASPECT = 1.35f

    /** How many columns [n] cells get in a [w] x [h] area: the count whose cells come closest to [CELL_ASPECT]. */
    fun gridColumns(n: Int, w: Float, h: Float, gap: Float): Int {
        var best = 1
        var bestScore = Float.MAX_VALUE
        for (cols in 1..maxOf(1, n)) {
            val rows = (n + cols - 1) / cols
            val cw = (w - gap * (cols - 1)) / cols
            val ch = (h - gap * (rows - 1)) / rows
            if (cw <= 0f || ch <= 0f) continue
            val score = abs(ln(cw / ch / CELL_ASPECT))
            if (score < bestScore) {
                bestScore = score
                best = cols
            }
        }
        return best
    }

    private fun pair(l: Lookup, a: String, b: String, f: (Float, Float) -> String): String? {
        val x = l(a) ?: return null
        val y = l(b) ?: return null
        return f(x, y)
    }

    fun pct(v: Float) = "%.0f%%".format(v)

    /** Agent sends KiB/s. */
    fun rate(kib: Float) = when {
        kib >= 1024 * 1024 -> "%.1f GB/s".format(kib / (1024 * 1024))
        kib >= 1024 -> "%.1f MB/s".format(kib / 1024)
        else -> "%.0f KB/s".format(kib)
    }
}
