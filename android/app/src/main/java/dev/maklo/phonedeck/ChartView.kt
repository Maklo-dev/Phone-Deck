package dev.maklo.phonedeck

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.os.SystemClock
import android.view.View
import kotlin.math.ceil

/**
 * Grid of metric tiles, monochrome: a dim outline, an uppercase label, the
 * live value in white and a line chart of the chosen window, from 1 minute to
 * 30 days. Text scales with the tile so the grid fits any screen.
 *
 * Charts are reduced to one value per pixel column before drawing: the average
 * (white line) and, when a column covers many samples, the peak (dim line above
 * it), so a 30-day chart still shows short spikes and costs the same to draw
 * as a 1-minute one. Windows up to 15 minutes use the 500 ms samples in memory
 * ([History]), topped up from the 10 s tier after an app restart; longer ones
 * read the persistent tiers ([HistoryStore]) and are only recomputed when a
 * new row arrives. Paints, the Path and the per-column arrays are reused.
 */
class ChartView(context: Context) : View(context) {

    /** Latest real value of a metric (raw / scale), or null if the PC does not report it. */
    var latest: (String) -> Float? = { null }

    /** Persistent history for long windows; null until the app has opened it. */
    var store: HistoryStore? = null

    /** Called when the window changes, e.g. by a tap, so a selector can follow. */
    var onWindowChanged: (Int) -> Unit = {}

    var windowIndex = 1
        set(value) {
            val v = value.coerceIn(0, WINDOWS.size - 1)
            if (v == field) return
            field = v
            invalidate()
            onWindowChanged(v)
        }

    fun cycleWindow() {
        windowIndex = (windowIndex + 1) % WINDOWS.size
    }

    private class Line(val key: String, val primary: Boolean = true)

    private class Tile(
        val title: String,
        val lines: List<Line>,
        val min: Float,
        /** Fixed top of the scale; null = autoscale to the visible maximum. */
        val fixedMax: Float?,
        /** Autoscale never goes below this, so noise does not look like a spike. */
        val minMax: Float,
        val value: (Float) -> String,
        val detail: (() -> String?)? = null,
        val coreBars: Boolean = false,
        /** Label for the top of an autoscaled chart; defaults to [value]. */
        val scale: ((Float) -> String)? = null,
    )

    /** One series reduced to one average and one peak per pixel column. */
    private class Agg {
        var n = 0
        var sum = FloatArray(0)
        var peak = FloatArray(0)
        var cnt = IntArray(0)

        /** Columns before this one come from the 10 s tier (older than the samples in memory). */
        var split = 0
        private var tier: Tier? = null
        private var version = -1L
        private var window = 0L
        private var key = ""

        fun reset(cols: Int, key: String) {
            if (sum.size < cols) {
                sum = FloatArray(cols)
                peak = FloatArray(cols)
                cnt = IntArray(cols)
            }
            n = cols
            sum.fill(0f, 0, cols)
            cnt.fill(0, 0, cols)
            peak.fill(Float.NEGATIVE_INFINITY, 0, cols)
            this.key = key
            split = 0
            tier = null
        }

        /** Still valid for this tier state, window and width: no need to read the file again. */
        fun isFor(t: Tier, key: String, window: Long, cols: Int) =
            tier === t && version == t.version && this.window == window && n == cols && this.key == key

        fun remember(t: Tier, window: Long) {
            tier = t
            version = t.version
            this.window = window
        }

        fun add(x: Int, v: Float, pk: Float) {
            if (x < 0 || x >= n || v.isNaN()) return
            sum[x] += v
            cnt[x]++
            if (pk > peak[x]) peak[x] = pk
        }

        fun avg(x: Int) = sum[x] / cnt[x]
    }

    private val dp = resources.displayMetrics.density
    private val coreKeys = Array(128) { "cpu.core$it.load" }

    private val tiles = listOf(
        Tile("CPU", listOf(Line("cpu.load")), 0f, 100f, 100f, { pct(it) }, coreBars = true),
        Tile("RAM", listOf(Line("mem.load")), 0f, 100f, 100f, { pct(it) }, detail = {
            pair("mem.used", "mem.total") { u, t -> "%.1f / %.0f GB".format(u / 1024, t / 1024) }
        }),
        Tile("GPU", listOf(Line("gpu.load")), 0f, 100f, 100f, { pct(it) }, detail = {
            latest("gpu.clock")?.let { "%.0f MHz".format(it) }
        }),
        Tile("GPU · TEMPERATURA", listOf(Line("gpu.temp")), 20f, null, 80f, { "%.0f°".format(it) }, detail = {
            latest("gpu.fan")?.let { "wentylator %.0f%%".format(it) }
        }),
        Tile("GPU · MOC", listOf(Line("gpu.power")), 0f, null, 100f, { "%.0f W".format(it) }, detail = {
            pair("gpu.mem.used", "gpu.mem.total") { u, t -> "VRAM %.1f / %.0f GB".format(u / 1024, t / 1024) }
        }),
        Tile("SIEĆ", listOf(Line("net.rx"), Line("net.tx", primary = false)), 0f, null, 64f, { "↓ " + rate(it) },
            detail = { latest("net.tx")?.let { "↑ " + rate(it) } }, scale = { rate(it) }),
        Tile("DYSK", listOf(Line("disk.read"), Line("disk.write", primary = false)), 0f, null, 1024f, { "R " + rate(it) },
            detail = {
                val w = latest("disk.write")
                val busy = latest("disk.busy")
                if (w != null && busy != null) "W ${rate(w)} · ${pct(busy)} zajęty" else null
            }, scale = { rate(it) }),
        Tile("TELEFON", listOf(Line("phone.battery")), 0f, 100f, 100f, { pct(it) }, detail = {
            latest("phone.temp")?.let { "%.1f °C".format(it) }
        }),
    )
    private val aggs = Array(tiles.size * 2) { Agg() }
    private val steps = LongArray(2)

    private val outline = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = dp
        color = Theme.LINE
    }
    private val gridPaint = Paint().apply { color = Theme.FAINT; strokeWidth = dp }
    private val titlePaint = Theme.textPaint(context, 11f, Theme.TEXT_3, Theme.medium).apply { letterSpacing = 0.12f }
    private val valuePaint = Theme.textPaint(context, 30f, Theme.WHITE, Theme.light)
    private val detailPaint = Theme.textPaint(context, 12f, Theme.TEXT_2)
    private val labelPaint = Theme.textPaint(context, 10f, Theme.TEXT_3).apply { letterSpacing = 0.1f }
    private val linePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeJoin = Paint.Join.ROUND
        strokeCap = Paint.Cap.ROUND
        strokeWidth = 1.6f * dp
    }
    private val peakPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeJoin = Paint.Join.ROUND
        strokeCap = Paint.Cap.ROUND
        strokeWidth = 1.2f * dp
        color = PEAK
    }
    private val barPaint = Paint()
    private val path = Path()
    private val rect = RectF()

    private fun pair(a: String, b: String, f: (Float, Float) -> String): String? {
        val x = latest(a) ?: return null
        val y = latest(b) ?: return null
        return f(x, y)
    }

    override fun onDraw(canvas: Canvas) {
        val cols = if (width > height) 4 else 2
        val rows = (tiles.size + cols - 1) / cols
        val gap = 8 * dp
        val tw = (width - gap * (cols - 1)) / cols
        val th = (height - gap * (rows - 1)) / rows
        // Scale all text with the tile, so the grid fits small and large screens alike.
        val s = (th / (170 * dp)).coerceIn(0.7f, 1.4f)
        titlePaint.textSize = 11 * dp * s
        valuePaint.textSize = 30 * dp * s
        detailPaint.textSize = 12 * dp * s
        labelPaint.textSize = 10 * dp * s
        val wallNow = System.currentTimeMillis()
        val elapsedNow = SystemClock.elapsedRealtime()
        for ((i, t) in tiles.withIndex()) {
            drawTile(canvas, t, i, (i % cols) * (tw + gap), (i / cols) * (th + gap), tw, th, wallNow, elapsedNow)
        }
    }

    private fun drawTile(
        c: Canvas, t: Tile, index: Int, left: Float, top: Float, w: Float, h: Float, wallNow: Long, elapsedNow: Long,
    ) {
        rect.set(left + dp / 2, top + dp / 2, left + w - dp / 2, top + h - dp / 2)
        c.drawRoundRect(rect, 10 * dp, 10 * dp, outline)
        val pad = 12 * dp
        var y = top + pad + titlePaint.textSize
        c.drawText(t.title, left + pad, y, titlePaint)
        y += valuePaint.textSize * 1.05f
        c.drawText(latest(t.lines[0].key)?.let(t.value) ?: "–", left + pad - 1.5f * dp, y, valuePaint)
        y += detailPaint.textSize + 4 * dp
        t.detail?.invoke()?.let { c.drawText(it, left + pad, y, detailPaint) }

        val chartTop = y + 10 * dp
        var chartBottom = top + h - pad
        if (t.coreBars) {
            val barsH = ((chartBottom - chartTop) * 0.3f).coerceAtMost(28 * dp)
            drawCoreBars(c, left + pad, chartBottom - barsH, left + w - pad, chartBottom)
            chartBottom -= barsH + 8 * dp
        }
        if (chartBottom - chartTop < 12 * dp) return
        val chartLeft = left + pad
        val chartRight = left + w - pad

        val window = WINDOWS[windowIndex]
        val cols = ((chartRight - chartLeft) / dp).toInt().coerceIn(16, 1024)
        val msPerCol = window.toFloat() / cols
        var visible = 0f
        // A peak line only when a column spans several samples: below that it just doubles the average.
        val peaks = msPerCol >= PEAK_MIN_MS
        for ((j, line) in t.lines.withIndex()) {
            val a = aggs[index * 2 + j]
            steps[j] = aggregate(a, line.key, cols, wallNow, elapsedNow, window)
            for (x in 0 until a.n) {
                if (a.cnt[x] == 0) continue
                val v = if (peaks && line.primary) a.peak[x] else a.avg(x)
                if (v > visible) visible = v
            }
        }
        val max = t.fixedMax ?: (visible * 1.15f).coerceAtLeast(t.minMax)

        c.drawLine(chartLeft, chartBottom, chartRight, chartBottom, gridPaint)
        c.drawLine(chartLeft, (chartTop + chartBottom) / 2, chartRight, (chartTop + chartBottom) / 2, gridPaint)
        if (t.fixedMax == null) {
            val scaleTop = (t.scale ?: t.value)(max)
            c.drawText(scaleTop, chartRight - labelPaint.measureText(scaleTop), chartTop + labelPaint.textSize, labelPaint)
        }
        // Grey series first, so the white one stays on top.
        val gapTier = gapColumns(store?.fine?.bucketMs ?: RAW_STEP_MS, msPerCol)
        for (pass in 0..1) {
            for ((j, line) in t.lines.withIndex()) {
                if (line.primary != (pass == 1)) continue
                val a = aggs[index * 2 + j]
                drawAgg(c, a, chartLeft, chartTop, chartRight, chartBottom, t.min, max,
                    gapTier, gapColumns(steps[j], msPerCol), peaks && line.primary,
                    if (line.primary) Theme.WHITE else Theme.SERIES_2)
            }
        }
    }

    /** Empty columns a line may bridge: a few missed samples are not a gap, a PC that was off is. */
    private fun gapColumns(stepMs: Long, msPerCol: Float) =
        ceil(maxOf(GAP_MS, 3 * stepMs).toFloat() / msPerCol).toInt().coerceAtLeast(1)

    /**
     * Reduces one series to [cols] columns for the window ending now. Returns
     * the source's sample step in ms (for gap detection).
     */
    private fun aggregate(a: Agg, key: String, cols: Int, wallNow: Long, elapsedNow: Long, window: Long): Long {
        val from = wallNow - window
        val st = store
        if (window <= RAW_MAX_MS || st == null) {
            a.reset(cols, key)
            // In-memory samples carry elapsedRealtime; shift them to wall-clock time.
            val offset = wallNow - elapsedNow
            var rawOldest = wallNow
            History.series(key)?.let { s ->
                val n = History.count
                val start = History.start()
                var first = true
                for (j in 0 until n) {
                    val i = (start + j) % History.CAPACITY
                    val t = History.times[i] + offset
                    if (t < from) continue
                    val v = s[i]
                    if (v.isNaN()) continue
                    if (first) {
                        rawOldest = t
                        first = false
                    }
                    a.add(column(t, from, window, cols), v, v)
                }
            }
            // Older part of the window (e.g. right after an app restart) from the 10 s tier.
            if (st != null && rawOldest > from) {
                val tier = st.fine
                tier.forEach(tier.column(key), from, rawOldest) { start, avg, pk ->
                    a.add(column(start + tier.bucketMs / 2, from, window, cols), avg, pk)
                }
                a.split = column(rawOldest, from, window, cols).coerceIn(0, cols)
            }
            return RAW_STEP_MS
        }
        val tier = if (window <= st.fine.spanMs) st.fine else st.coarse
        if (a.isFor(tier, key, window, cols)) return tier.bucketMs
        a.reset(cols, key)
        tier.forEach(tier.column(key), from, wallNow) { start, avg, pk ->
            a.add(column(start + tier.bucketMs / 2, from, window, cols), avg, pk)
        }
        a.remember(tier, window)
        return tier.bucketMs
    }

    private fun column(t: Long, from: Long, window: Long, cols: Int) = ((t - from) * cols / window).toInt()

    private fun drawAgg(
        c: Canvas, a: Agg, left: Float, top: Float, right: Float, bottom: Float,
        min: Float, max: Float, gapTier: Int, gapCols: Int, peaks: Boolean, color: Int,
    ) {
        val span = (max - min).coerceAtLeast(1e-6f)
        val colW = (right - left) / a.n
        if (peaks) trace(c, a, left, colW, gapTier, gapCols, peakPaint) { x -> y(a.peak[x], min, span, top, bottom) }
        linePaint.color = color
        trace(c, a, left, colW, gapTier, gapCols, linePaint) { x -> y(a.avg(x), min, span, top, bottom) }
    }

    private fun y(v: Float, min: Float, span: Float, top: Float, bottom: Float) =
        bottom - ((v - min) / span).coerceIn(0f, 1f) * (bottom - top)

    /**
     * One polyline through the filled columns. A run of empty columns longer than
     * the limit breaks it: [gapTier] before [Agg.split], [gapCols] after. A point
     * without neighbours is drawn as a dot, e.g. the first hour on the 30-day chart.
     */
    private inline fun trace(
        c: Canvas, a: Agg, left: Float, colW: Float, gapTier: Int, gapCols: Int, paint: Paint, yOf: (Int) -> Float,
    ) {
        path.reset()
        var pen = false
        var empty = 0
        for (x in 0 until a.n) {
            if (a.cnt[x] == 0) {
                if (++empty > (if (x < a.split) gapTier else gapCols)) pen = false
                continue
            }
            empty = 0
            val px = left + (x + 0.5f) * colW
            val py = yOf(x)
            if (pen) {
                path.lineTo(px, py)
            } else {
                path.moveTo(px, py)
                path.lineTo(px + DOT, py) // round caps turn this into a dot
            }
            pen = true
        }
        c.drawPath(path, paint)
    }

    /** One thin bar per core: grey, white when the core is busy. */
    private fun drawCoreBars(c: Canvas, left: Float, top: Float, right: Float, bottom: Float) {
        var n = 0
        while (n < coreKeys.size && latest(coreKeys[n]) != null) n++
        if (n == 0) return
        val bw = (right - left) / n
        val gap = if (bw > 4 * dp) bw * 0.25f else 0f
        for (i in 0 until n) {
            val v = latest(coreKeys[i]) ?: 0f
            val x = left + i * bw
            barPaint.color = Theme.FAINT
            c.drawRect(x + gap / 2, top, x + bw - gap / 2, bottom, barPaint)
            barPaint.color = if (v >= 80) Theme.WHITE else Theme.TEXT_2
            val h = ((bottom - top) * (v / 100f)).coerceIn(if (v > 0) dp else 0f, bottom - top)
            c.drawRect(x + gap / 2, bottom - h, x + bw - gap / 2, bottom, barPaint)
        }
    }

    companion object {
        /** Chart windows, from the in-memory samples up to the 30-day tier. */
        val WINDOWS = longArrayOf(60_000, 300_000, 900_000, 3_600_000, 21_600_000, 86_400_000, 604_800_000, 2_592_000_000)
        val WINDOW_LABELS = arrayOf("1m", "5m", "15m", "1h", "6h", "24h", "7d", "30d")

        /** The metrics that have a chart line: the only ones worth keeping long-term. */
        val CHART_KEYS = listOf(
            "cpu.load", "mem.load", "gpu.load", "gpu.temp", "gpu.power",
            "net.rx", "net.tx", "disk.read", "disk.write", "phone.battery",
        )

        private const val RAW_MAX_MS = 900_000L
        private const val RAW_STEP_MS = 500L
        private const val GAP_MS = 3_000L
        private const val DOT = 0.05f
        private const val PEAK_MIN_MS = 3_000f
        private const val PEAK = 0xFF4A4A4A.toInt()

        fun pct(v: Float) = "%.0f%%".format(v)

        /** Agent sends KiB/s. */
        fun rate(kib: Float) = when {
            kib >= 1024 * 1024 -> "%.1f GB/s".format(kib / (1024 * 1024))
            kib >= 1024 -> "%.1f MB/s".format(kib / 1024)
            else -> "%.0f KB/s".format(kib)
        }
    }
}
