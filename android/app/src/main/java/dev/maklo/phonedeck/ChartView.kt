package dev.maklo.phonedeck

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.os.SystemClock
import android.view.View

/**
 * Grid of metric tiles, monochrome: a dim outline, an uppercase label, the
 * live value in white and a thin white line chart of the last 1/5/15 minutes
 * (a second series in grey). Text scales with the tile so the grid fits any
 * screen. Paints and the Path are reused: no allocations per point.
 * Tap cycles the time window.
 */
class ChartView(context: Context) : View(context) {

    /** Latest real value of a metric (raw / scale), or null if the PC does not report it. */
    var latest: (String) -> Float? = { null }

    private val windows = longArrayOf(60_000, 5 * 60_000, 15 * 60_000)
    private val windowLabels = arrayOf("1 MIN", "5 MIN", "15 MIN")
    private var windowIdx = 1

    fun cycleWindow() {
        windowIdx = (windowIdx + 1) % windows.size
        invalidate()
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
        linePaint.strokeWidth = 1.6f * dp
        val now = SystemClock.elapsedRealtime()
        for ((i, t) in tiles.withIndex()) {
            drawTile(canvas, t, i == 0, (i % cols) * (tw + gap), (i / cols) * (th + gap), tw, th, now)
        }
    }

    private fun drawTile(c: Canvas, t: Tile, first: Boolean, left: Float, top: Float, w: Float, h: Float, now: Long) {
        rect.set(left + dp / 2, top + dp / 2, left + w - dp / 2, top + h - dp / 2)
        c.drawRoundRect(rect, 10 * dp, 10 * dp, outline)
        val pad = 12 * dp
        var y = top + pad + titlePaint.textSize
        c.drawText(t.title, left + pad, y, titlePaint)
        if (first) {
            // The time window is the same for all tiles: label it once.
            val label = windowLabels[windowIdx]
            c.drawText(label, left + w - pad - labelPaint.measureText(label), y, labelPaint)
        }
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

        val window = windows[windowIdx]
        val from = now - window
        val max = t.fixedMax ?: (visibleMax(t, from) * 1.15f).coerceAtLeast(t.minMax)
        c.drawLine(left + pad, chartBottom, left + w - pad, chartBottom, gridPaint)
        c.drawLine(left + pad, (chartTop + chartBottom) / 2, left + w - pad, (chartTop + chartBottom) / 2, gridPaint)
        if (t.fixedMax == null) {
            val scaleTop = (t.scale ?: t.value)(max)
            c.drawText(scaleTop, left + w - pad - labelPaint.measureText(scaleTop), chartTop + labelPaint.textSize, labelPaint)
        }
        // Grey series first, so the white one stays on top.
        for (line in t.lines.sortedBy { it.primary }) {
            drawLine(c, line, left + pad, chartTop, left + w - pad, chartBottom, from, window, t.min, max)
        }
    }

    private fun visibleMax(t: Tile, from: Long): Float {
        var m = 0f
        val n = History.count
        val start = History.start()
        for (line in t.lines) {
            val s = History.series(line.key) ?: continue
            for (j in 0 until n) {
                val i = (start + j) % History.CAPACITY
                if (History.times[i] < from) continue
                val v = s[i]
                if (!v.isNaN() && v > m) m = v
            }
        }
        return m
    }

    private fun drawLine(
        c: Canvas, line: Line, left: Float, top: Float, right: Float, bottom: Float,
        from: Long, window: Long, min: Float, max: Float,
    ) {
        val s = History.series(line.key) ?: return
        path.reset()
        var pen = false
        var prevT = 0L
        val n = History.count
        val start = History.start()
        val span = (max - min).coerceAtLeast(1e-6f)
        for (j in 0 until n) {
            val i = (start + j) % History.CAPACITY
            val t = History.times[i]
            if (t < from) continue
            val v = s[i]
            if (v.isNaN()) {
                pen = false
                continue
            }
            if (pen && t - prevT > GAP_MS) pen = false // disconnected or app was in the background
            val x = left + (t - from).toFloat() / window * (right - left)
            val y = bottom - ((v - min) / span).coerceIn(0f, 1f) * (bottom - top)
            if (pen) path.lineTo(x, y) else path.moveTo(x, y)
            pen = true
            prevT = t
        }
        linePaint.color = if (line.primary) Theme.WHITE else Theme.SERIES_2
        c.drawPath(path, linePaint)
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

    private companion object {
        const val GAP_MS = 3_000L

        fun pct(v: Float) = "%.0f%%".format(v)

        /** Agent sends KiB/s. */
        fun rate(kib: Float) = when {
            kib >= 1024 * 1024 -> "%.1f GB/s".format(kib / (1024 * 1024))
            kib >= 1024 -> "%.1f MB/s".format(kib / 1024)
            else -> "%.0f KB/s".format(kib)
        }
    }
}
