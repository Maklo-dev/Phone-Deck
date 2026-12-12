package dev.maklo.phonedeck

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import kotlin.math.ceil
import kotlin.math.hypot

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
 *
 * Which tiles, and in what order, is the user's choice ([Tiles]): holding a
 * finger on the charts opens the editor, where every tile of the catalog is a
 * card. A shown card is dragged to another place or removed with ✕; a dashed
 * one is added with a tap. The grid picks its columns for however many tiles
 * there are.
 */
class ChartView(context: Context) : View(context) {

    /** Latest real value of a metric (raw / scale), or null if the PC does not report it. */
    var latest: Lookup = { null }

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

    /** Ids of the shown tiles, in order (see [Tiles]). */
    var order: List<String> = Tiles.DEFAULT_ORDER
        set(value) {
            field = Tiles.clean(value)
            invalidate()
        }

    /** The user changed the tiles or their order: save it. */
    var onOrderChanged: (List<String>) -> Unit = {}

    /** The editor opened (true) or closed: while it is open, Back closes it. */
    var onEditChanged: (Boolean) -> Unit = {}

    var editing = false
        private set

    fun endEdit() = setEditing(false)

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

    /** Two per catalog tile (by its place in [Tiles.ALL]), so reordering keeps each tile's cache. */
    private val aggs = Array(Tiles.ALL.size * 2) { Agg() }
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

    // ---- editor ----

    private val dash = DashPathEffect(floatArrayOf(5 * dp, 4 * dp), 0f)
    private fun stroke(width: Float, c: Int, dashed: Boolean = false) = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = width
        color = c
        if (dashed) pathEffect = dash
    }
    private val cardOutline = stroke(dp, Theme.TEXT_3)
    private val hiddenOutline = stroke(dp, 0xFF3A3A3A.toInt(), dashed = true)
    private val placeholder = stroke(dp, Theme.LINE, dashed = true)
    private val liftedOutline = stroke(2 * dp, Theme.WHITE)
    private val doneOutline = stroke(dp, Theme.TEXT_2)
    private val badgeRing = stroke(dp, Theme.TEXT_3)
    private val badgeX = stroke(1.5f * dp, Theme.TEXT_2).apply { strokeCap = Paint.Cap.ROUND }
    private val blackFill = Paint().apply { color = Theme.BLACK }
    private val cardTitle = Theme.textPaint(context, 12f, Theme.WHITE, Theme.medium).apply { letterSpacing = 0.08f }
    private val cardValue = Theme.textPaint(context, 20f, Theme.TEXT_2, Theme.light)
    private val stripText = Theme.textPaint(context, 12f, Theme.WHITE, Theme.medium).apply {
        letterSpacing = 0.12f
        textAlign = Paint.Align.CENTER
    }
    private val hintPaint = Theme.textPaint(context, 11f, Theme.TEXT_3).apply { textAlign = Paint.Align.CENTER }

    private val longPressMs = ViewConfiguration.getLongPressTimeout().toLong()
    private val slop = ViewConfiguration.get(context).scaledTouchSlop.toFloat()
    private var downX = 0f
    private var downY = 0f

    /** The touch that opened the editor: its release must not press anything in it. */
    private var ignoreRest = false
    private var downCard = -1
    private var downStrip = NONE
    private var dragId: String? = null
    private var dragFrom: List<String> = emptyList()
    private var dragX = 0f
    private var dragY = 0f
    private var grabX = 0f
    private var grabY = 0f

    /** Editor grid: columns and card size, for the whole catalog above the button strip. */
    private var eCols = 1
    private var eW = 0f
    private var eH = 0f

    private val longPress = Runnable {
        ignoreRest = true
        performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
        setEditing(true)
    }

    override fun onDraw(canvas: Canvas) {
        if (editing) {
            drawEditor(canvas)
            return
        }
        val n = order.size
        val gap = GAP * dp
        val cols = Tiles.gridColumns(n, width.toFloat(), height.toFloat(), gap)
        val rows = (n + cols - 1) / cols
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
        for ((i, id) in order.withIndex()) {
            val t = Tiles.byId(id) ?: continue
            drawTile(canvas, t, (i % cols) * (tw + gap), (i / cols) * (th + gap), tw, th, wallNow, elapsedNow)
        }
    }

    private fun drawTile(c: Canvas, t: Tile, left: Float, top: Float, w: Float, h: Float, wallNow: Long, elapsedNow: Long) {
        rect.set(left + dp / 2, top + dp / 2, left + w - dp / 2, top + h - dp / 2)
        c.drawRoundRect(rect, 10 * dp, 10 * dp, outline)
        val pad = 12 * dp
        var y = top + pad + titlePaint.textSize
        c.drawText(t.title, left + pad, y, titlePaint)
        y += valuePaint.textSize * 1.05f
        c.drawText(latest(t.lines[0].key)?.let(t.value) ?: "–", left + pad - 1.5f * dp, y, valuePaint)
        y += detailPaint.textSize + 4 * dp
        t.detail?.invoke(latest)?.let { c.drawText(it, left + pad, y, detailPaint) }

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

        val slot = Tiles.indexOf(t.id) * 2
        val window = WINDOWS[windowIndex]
        val cols = ((chartRight - chartLeft) / dp).toInt().coerceIn(16, 1024)
        val msPerCol = window.toFloat() / cols
        var visible = 0f
        // A peak line only when a column spans several samples: below that it just doubles the average.
        val peaks = msPerCol >= PEAK_MIN_MS
        for ((j, line) in t.lines.withIndex()) {
            val a = aggs[slot + j]
            steps[j] = aggregate(a, line.key, cols, wallNow, elapsedNow, window)
            for (x in 0 until a.n) {
                if (a.cnt[x] == 0) continue
                val v = if (peaks && line.primary) a.peak[x] else a.avg(x)
                if (v > visible) visible = v
            }
        }
        val max = t.fixedMax ?: t.maxOf?.invoke(latest) ?: (visible * 1.15f).coerceAtLeast(t.minMax)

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
                val a = aggs[slot + j]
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

    // ---- editor: drawing ----

    private fun setEditing(on: Boolean) {
        if (editing == on) return
        editing = on
        dragId = null
        onEditChanged(on)
        invalidate()
    }

    private fun changeOrder(list: List<String>) {
        order = list
        onOrderChanged(order)
    }

    /** Ids in the editor: the shown tiles in order, then the rest of the catalog. */
    private fun cards(): List<String> = order + Tiles.IDS.filter { it !in order }

    /** The whole catalog as cards above the button strip: a fixed count, so nothing jumps while editing. */
    private fun measureEditor() {
        val gap = GAP * dp
        val areaH = height - STRIP * dp - gap
        val n = Tiles.ALL.size
        eCols = Tiles.gridColumns(n, width.toFloat(), areaH, gap)
        val rows = (n + eCols - 1) / eCols
        eW = (width - gap * (eCols - 1)) / eCols
        eH = (areaH - gap * (rows - 1)) / rows
    }

    private fun cardLeft(i: Int) = (i % eCols) * (eW + GAP * dp)
    private fun cardTop(i: Int) = (i / eCols) * (eH + GAP * dp)

    private fun drawEditor(c: Canvas) {
        measureEditor()
        for ((i, id) in cards().withIndex()) {
            val l = cardLeft(i)
            val t = cardTop(i)
            rect.set(l + dp / 2, t + dp / 2, l + eW - dp / 2, t + eH - dp / 2)
            if (id == dragId) {
                c.drawRoundRect(rect, RADIUS * dp, RADIUS * dp, placeholder)
            } else {
                drawCard(c, id, i < order.size, rect, lifted = false)
            }
        }
        dragId?.let {
            val l = dragX - grabX
            val t = dragY - grabY
            rect.set(l, t, l + eW, t + eH)
            drawCard(c, it, shown = true, r = rect, lifted = true)
        }
        drawStrip(c)
    }

    /** Title and live value; a shown card has ✕, one that is not is dashed with "+". */
    private fun drawCard(c: Canvas, id: String, shown: Boolean, r: RectF, lifted: Boolean) {
        val tile = Tiles.byId(id) ?: return
        val radius = RADIUS * dp
        if (lifted) {
            c.drawRoundRect(r, radius, radius, blackFill) // covers the cards it is dragged over
            c.drawRoundRect(r, radius, radius, liftedOutline)
        } else {
            c.drawRoundRect(r, radius, radius, if (shown) cardOutline else hiddenOutline)
        }
        val pad = 10 * dp
        val title = if (shown) tile.title else "+ ${tile.title}"
        cardTitle.color = if (shown) Theme.WHITE else Theme.TEXT_3
        cardTitle.textSize = (12 * dp).coerceAtMost(r.height() * 0.17f)
        val maxW = r.width() - 2 * pad - (if (shown) 2 * BADGE * dp else 0f)
        // Too long for one line ("+ TELEFON · TEMPERATURA"): break after the dot rather than shrink it away.
        val split = title.indexOf(" · ")
        val lines = if (cardTitle.measureText(title) > maxW && split > 0) {
            listOf(title.substring(0, split + 2), title.substring(split + 3))
        } else {
            listOf(title)
        }
        for (line in lines) fit(cardTitle, line, maxW)
        var y = r.top + pad
        for (line in lines) {
            y += cardTitle.textSize
            c.drawText(line, r.left + pad, y, cardTitle)
            y += cardTitle.textSize * 0.3f
        }
        cardValue.color = if (shown) Theme.TEXT_2 else Theme.TEXT_3
        cardValue.textSize = (20 * dp).coerceAtMost(r.height() * 0.28f)
        y += cardValue.textSize * 1.3f
        if (y < r.bottom - 4 * dp) {
            c.drawText(latest(tile.lines[0].key)?.let(tile.value) ?: "–", r.left + pad, y, cardValue)
        }
        if (shown && !lifted && order.size > 1) {
            val cx = r.right - BADGE * dp
            val cy = r.top + BADGE * dp
            val a = 3.5f * dp
            c.drawCircle(cx, cy, 9 * dp, badgeRing)
            c.drawLine(cx - a, cy - a, cx + a, cy + a, badgeX)
            c.drawLine(cx - a, cy + a, cx + a, cy - a, badgeX)
        }
    }

    private fun stripButtonWidth() = (width * 0.18f).coerceAtLeast(110 * dp)

    /** DOMYŚLNE on the left, GOTOWE on the right, what to do in between. */
    private fun drawStrip(c: Canvas) {
        val top = height - STRIP * dp
        val bw = stripButtonWidth()
        val radius = RADIUS * dp
        rect.set(dp / 2, top + dp / 2, bw - dp / 2, height - dp / 2)
        c.drawRoundRect(rect, radius, radius, cardOutline)
        stripText.color = Theme.TEXT_3
        c.drawText("DOMYŚLNE", rect.centerX(), rect.centerY() + stripText.textSize * 0.36f, stripText)
        rect.set(width - bw + dp / 2, top + dp / 2, width - dp / 2, height - dp / 2)
        c.drawRoundRect(rect, radius, radius, doneOutline)
        stripText.color = Theme.WHITE
        c.drawText("GOTOWE", rect.centerX(), rect.centerY() + stripText.textSize * 0.36f, stripText)
        val hint = "przeciągnij kafelek, by go przestawić  ·  ✕ usuwa  ·  dotknij +, by dodać"
        hintPaint.textSize = 11 * dp
        fit(hintPaint, hint, width - 2 * bw - 24 * dp)
        c.drawText(hint, width / 2f, top + STRIP * dp / 2 + hintPaint.textSize * 0.36f, hintPaint)
    }

    private fun fit(p: Paint, text: String, maxW: Float) {
        while (p.textSize > 8 * dp && p.measureText(text) > maxW) p.textSize -= dp / 2
    }

    // ---- editor: touch ----

    /** The card under (x, y), or -1 (a gap or the strip). */
    private fun cardAt(x: Float, y: Float): Int {
        for (i in Tiles.ALL.indices) {
            val l = cardLeft(i)
            val t = cardTop(i)
            if (x >= l && x < l + eW && y >= t && y < t + eH) return i
        }
        return -1
    }

    /** Where a dragged card goes: the shown place nearest to (x, y). */
    private fun nearestShown(x: Float, y: Float): Int {
        val gap = GAP * dp
        val col = (x / (eW + gap)).toInt().coerceIn(0, eCols - 1)
        val row = (y / (eH + gap)).toInt().coerceAtLeast(0)
        return (row * eCols + col).coerceIn(0, order.size - 1)
    }

    private fun onBadge(i: Int, x: Float, y: Float) =
        hypot(x - (cardLeft(i) + eW - BADGE * dp), y - (cardTop(i) + BADGE * dp)) <= 2 * BADGE * dp

    private fun stripButton(x: Float, y: Float): Int {
        if (y < height - STRIP * dp) return NONE
        val bw = stripButtonWidth()
        return when {
            x < bw -> DEFAULTS
            x > width - bw -> DONE
            else -> NONE
        }
    }

    /**
     * Outside the editor: a tap steps the time window (the click listener), a
     * long press opens the editor. Inside it: drag a shown card, tap ✕ or a card
     * with "+", or a button of the strip.
     */
    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downX = e.x
                downY = e.y
                ignoreRest = false
                if (editing) editDown(e.x, e.y) else postDelayed(longPress, longPressMs)
            }
            MotionEvent.ACTION_MOVE -> {
                if (dragId != null) {
                    dragTo(e.x, e.y)
                } else if (!editing && hypot(e.x - downX, e.y - downY) > slop) {
                    removeCallbacks(longPress)
                }
            }
            MotionEvent.ACTION_UP -> {
                removeCallbacks(longPress)
                when {
                    ignoreRest -> {}
                    dragId != null -> drop()
                    editing -> editUp(e.x, e.y)
                    hypot(e.x - downX, e.y - downY) <= slop -> performClick()
                }
            }
            MotionEvent.ACTION_CANCEL -> {
                removeCallbacks(longPress)
                if (dragId != null) drop()
            }
        }
        return true
    }

    private fun editDown(x: Float, y: Float) {
        measureEditor()
        downStrip = stripButton(x, y)
        downCard = cardAt(x, y)
        if (downCard !in order.indices) return
        val id = order[downCard]
        if (order.size > 1 && onBadge(downCard, x, y)) {
            changeOrder(order - id)
            performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
            ignoreRest = true
            return
        }
        // Picked up: it follows the finger, the others make room as it passes.
        dragId = id
        dragFrom = order
        grabX = x - cardLeft(downCard)
        grabY = y - cardTop(downCard)
        dragX = x
        dragY = y
        invalidate()
    }

    private fun dragTo(x: Float, y: Float) {
        dragX = x
        dragY = y
        val id = dragId ?: return
        val from = order.indexOf(id)
        val to = nearestShown(x, y)
        if (from >= 0 && to != from) order = order.toMutableList().apply {
            removeAt(from)
            add(to, id)
        }
        invalidate()
    }

    private fun drop() {
        dragId = null
        if (order != dragFrom) onOrderChanged(order)
        invalidate()
    }

    private fun editUp(x: Float, y: Float) {
        val card = cardAt(x, y)
        if (card == downCard && card >= order.size) {
            changeOrder(order + cards()[card])
            performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
            return
        }
        val strip = stripButton(x, y)
        if (strip == NONE || strip != downStrip) return
        when (strip) {
            DEFAULTS -> changeOrder(Tiles.DEFAULT_ORDER)
            DONE -> setEditing(false)
        }
    }

    companion object {
        /** Chart windows, from the in-memory samples up to the 30-day tier. */
        val WINDOWS = longArrayOf(60_000, 300_000, 900_000, 3_600_000, 21_600_000, 86_400_000, 604_800_000, 2_592_000_000)
        val WINDOW_LABELS = arrayOf("1m", "5m", "15m", "1h", "6h", "24h", "7d", "30d")

        private const val RAW_MAX_MS = 900_000L
        private const val RAW_STEP_MS = 500L
        private const val GAP_MS = 3_000L
        private const val DOT = 0.05f
        private const val PEAK_MIN_MS = 3_000f
        private const val PEAK = 0xFF4A4A4A.toInt()

        /** In dp: space between tiles, the editor's button strip, corner radius, ✕ inset. */
        private const val GAP = 8f
        private const val STRIP = 44f
        private const val RADIUS = 10f
        private const val BADGE = 15f

        private const val NONE = 0
        private const val DEFAULTS = 1
        private const val DONE = 2
    }
}
