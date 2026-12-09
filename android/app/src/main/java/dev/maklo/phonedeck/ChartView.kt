package dev.maklo.phonedeck

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Typeface
import android.os.SystemClock
import android.view.View

/**
 * Grid of metric tiles: title, current value, a detail line and a line chart
 * of the last 1/5/15 minutes from [History]. Drawn by hand on a Canvas with
 * preallocated paints and one reused Path: no allocations per point.
 * Tap cycles the time window.
 */
class ChartView(context: Context) : View(context) {

    /** Latest real value of a metric (raw / scale), or null if the PC does not report it. */
    var latest: (String) -> Float? = { null }

    private val windows = longArrayOf(60_000, 5 * 60_000, 15 * 60_000)
    private val windowLabels = arrayOf("1 min", "5 min", "15 min")
    private var windowIdx = 1

    fun cycleWindow() {
        windowIdx = (windowIdx + 1) % windows.size
        invalidate()
    }

    private class Line(val key: String, val color: Int)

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
    )

    private val dp = resources.displayMetrics.density
    private val coreKeys = Array(128) { "cpu.core$it.load" }

    private val tiles = listOf(
        Tile("CPU", listOf(Line("cpu.load", CYAN)), 0f, 100f, 100f, { pct(it) }, coreBars = true),
        Tile("RAM", listOf(Line("mem.load", PURPLE)), 0f, 100f, 100f, { pct(it) }, detail = {
            val used = latest("mem.used")
            val total = latest("mem.total")
            if (used != null && total != null) "%.1f / %.0f GB".format(used / 1024, total / 1024) else null
        }),
        Tile("GPU", listOf(Line("gpu.load", GREEN)), 0f, 100f, 100f, { pct(it) }, detail = {
            latest("gpu.clock")?.let { "%.0f MHz".format(it) }
        }),
        Tile("GPU temperatura", listOf(Line("gpu.temp", ORANGE)), 20f, null, 80f, { "%.0f °C".format(it) }, detail = {
            latest("gpu.fan")?.let { "wentylator %.0f%%".format(it) }
        }),
        Tile("GPU moc", listOf(Line("gpu.power", RED)), 0f, null, 100f, { "%.0f W".format(it) }, detail = {
            val used = latest("gpu.mem.used")
            val total = latest("gpu.mem.total")
            if (used != null && total != null) "VRAM %.1f / %.0f GB".format(used / 1024, total / 1024) else null
        }),
        Tile("Sieć ↓ ↑", listOf(Line("net.rx", CYAN), Line("net.tx", PINK)), 0f, null, 64f, { rate(it) },
            detail = { latest("net.tx")?.let { "↑ " + rate(it) } }),
        Tile("Dysk R / W", listOf(Line("disk.read", GREEN), Line("disk.write", ORANGE)), 0f, null, 1024f, { rate(it) },
            detail = {
                val w = latest("disk.write")
                val busy = latest("disk.busy")
                if (w != null && busy != null) "zapis ${rate(w)} | zajętość ${pct(busy)}" else null
            }),
        Tile("Telefon: bateria", listOf(Line("phone.battery", GREEN)), 0f, 100f, 100f, { pct(it) }, detail = {
            latest("phone.temp")?.let { "%.1f °C".format(it) }
        }),
    )

    private val tileBg = Paint().apply { color = 0xFF151515.toInt() }
    private val gridPaint = Paint().apply { color = 0xFF2C2C2C.toInt(); strokeWidth = dp }
    private val titlePaint = text(12f, 0xFF9E9E9E.toInt())
    private val valuePaint = text(22f, Color.WHITE).apply { typeface = Typeface.DEFAULT_BOLD }
    private val detailPaint = text(11f, 0xFFBDBDBD.toInt())
    private val labelPaint = text(10f, 0xFF757575.toInt())
    private val linePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2 * dp
        strokeJoin = Paint.Join.ROUND
    }
    private val barPaint = Paint()
    private val path = Path()
    private val rect = RectF()

    private fun text(sizeDp: Float, c: Int) = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = sizeDp * dp
        color = c
    }

    override fun onDraw(canvas: Canvas) {
        val cols = if (width > height) 4 else 2
        val rows = (tiles.size + cols - 1) / cols
        val gap = 6 * dp
        val tw = (width - gap * (cols - 1)) / cols
        val th = (height - gap * (rows - 1)) / rows
        val now = SystemClock.elapsedRealtime()
        for ((i, t) in tiles.withIndex()) {
            drawTile(canvas, t, (i % cols) * (tw + gap), (i / cols) * (th + gap), tw, th, now)
        }
    }

    private fun drawTile(c: Canvas, t: Tile, left: Float, top: Float, w: Float, h: Float, now: Long) {
        rect.set(left, top, left + w, top + h)
        c.drawRoundRect(rect, 8 * dp, 8 * dp, tileBg)
        val pad = 10 * dp
        var y = top + pad + titlePaint.textSize
        c.drawText(t.title, left + pad, y, titlePaint)
        val label = windowLabels[windowIdx]
        c.drawText(label, left + w - pad - labelPaint.measureText(label), y, labelPaint)

        y += valuePaint.textSize + 4 * dp
        valuePaint.color = t.lines[0].color
        c.drawText(latest(t.lines[0].key)?.let(t.value) ?: "–", left + pad, y, valuePaint)
        y += detailPaint.textSize + 4 * dp
        t.detail?.invoke()?.let { c.drawText(it, left + pad, y, detailPaint) }

        val chartTop = y + 8 * dp
        var chartBottom = top + h - pad
        if (t.coreBars) {
            val barsH = (chartBottom - chartTop) * 0.25f
            drawCoreBars(c, left + pad, chartBottom - barsH, left + w - pad, chartBottom)
            chartBottom -= barsH + 6 * dp
        }
        if (chartBottom - chartTop < 12 * dp) return

        val window = windows[windowIdx]
        val from = now - window
        val max = t.fixedMax ?: (visibleMax(t, from) * 1.15f).coerceAtLeast(t.minMax)
        val mid = (chartTop + chartBottom) / 2
        c.drawLine(left + pad, chartTop, left + w - pad, chartTop, gridPaint)
        c.drawLine(left + pad, mid, left + w - pad, mid, gridPaint)
        c.drawLine(left + pad, chartBottom, left + w - pad, chartBottom, gridPaint)
        if (t.fixedMax == null) {
            val scaleTop = t.value(max)
            // Inside the chart, under the top grid line: the detail line above may be long.
            c.drawText(scaleTop, left + w - pad - labelPaint.measureText(scaleTop), chartTop + labelPaint.textSize + 2 * dp, labelPaint)
        }
        for (line in t.lines) {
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
        linePaint.color = line.color
        c.drawPath(path, linePaint)
    }

    private fun drawCoreBars(c: Canvas, left: Float, top: Float, right: Float, bottom: Float) {
        var n = 0
        while (n < coreKeys.size && latest(coreKeys[n]) != null) n++
        if (n == 0) return
        val bw = (right - left) / n
        val gap = if (bw > 4 * dp) dp else 0f
        for (i in 0 until n) {
            val v = latest(coreKeys[i]) ?: 0f
            val x = left + i * bw
            barPaint.color = 0xFF262626.toInt()
            c.drawRect(x + gap, top, x + bw - gap, bottom, barPaint)
            barPaint.color = when {
                v >= 80 -> RED
                v >= 50 -> ORANGE
                else -> GREEN
            }
            c.drawRect(x + gap, bottom - (bottom - top) * (v / 100f).coerceIn(0f, 1f), x + bw - gap, bottom, barPaint)
        }
    }

    private companion object {
        const val GAP_MS = 3_000L
        val CYAN = 0xFF26C6DA.toInt()
        val PURPLE = 0xFFAB47BC.toInt()
        val GREEN = 0xFF66BB6A.toInt()
        val ORANGE = 0xFFFFA726.toInt()
        val RED = 0xFFEF5350.toInt()
        val PINK = 0xFFEC407A.toInt()

        fun pct(v: Float) = "%.0f%%".format(v)

        /** Agent sends KiB/s. */
        fun rate(kib: Float) = when {
            kib >= 1024 * 1024 -> "%.1f GB/s".format(kib / (1024 * 1024))
            kib >= 1024 -> "%.1f MB/s".format(kib / 1024)
            else -> "%.0f KB/s".format(kib)
        }
    }
}
