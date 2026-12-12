package dev.maklo.phonedeck

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.RectF
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View

/**
 * Grid of deck buttons received from the agent, monochrome: dim outlines on
 * black, white labels. Pressing inverts the button (white with black text).
 * The agent's answer flashes the outline: solid white = done, dashed = failed.
 * A tap sends `Invoke(id)`. Columns are added until every button fits.
 *
 * Power buttons (lock, sleep, restart, shut down) sit in one low, dimmer row
 * along the bottom, apart from the rest. Buttons marked `confirm` need a second
 * tap: the first one turns the button white and asks "NA PEWNO?" for 3 s.
 *
 * A button with a live state from the PC (the microphone) shows that state under
 * its label, and an active one gets a white outline: an outline rather than a
 * white fill, because a muted microphone can stay on screen for hours (burn-in).
 */
class DeckView(context: Context) : View(context) {

    var onPress: (Int) -> Unit = {}

    private var buttons: List<ActionDesc> = emptyList()
    private var cells: Array<RectF> = emptyArray()
    private var pressed = -1
    private val flashOk = HashMap<Int, Boolean>()
    private val flashUntil = HashMap<Int, Long>()

    /** Id of the button waiting for its confirming tap, and since when. */
    private var armed = -1
    private var armedAt = 0L

    private class State(val active: Boolean, val text: String)

    /** Live states by button id, from `ActionState`; reset with every new button list. */
    private val states = HashMap<Int, State>()

    private val dp = resources.displayMetrics.density
    private val outline = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = dp
        color = 0xFF333333.toInt()
    }
    private val flash = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2 * dp
        color = Theme.WHITE
    }
    private val activeOutline = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2 * dp
        color = Theme.WHITE
    }
    private val dashed = DashPathEffect(floatArrayOf(6 * dp, 5 * dp), 0f)
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Theme.WHITE }
    private val label = Theme.textPaint(context, 18f, Theme.WHITE, Theme.regular).apply { textAlign = Paint.Align.CENTER }
    private val caption = Theme.textPaint(context, 10f, Theme.TEXT_3, Theme.medium).apply {
        textAlign = Paint.Align.CENTER
        letterSpacing = 0.12f
    }

    fun setButtons(list: List<ActionDesc>) {
        buttons = list
        armed = -1
        states.clear()
        layoutCells()
        invalidate()
    }

    fun setState(id: Int, active: Boolean, text: String) {
        states[id] = State(active, text)
        invalidate()
    }

    fun showResult(id: Int, ok: Boolean) {
        flashOk[id] = ok
        flashUntil[id] = SystemClock.uptimeMillis() + FLASH_MS
        invalidate()
        postInvalidateDelayed(FLASH_MS + 20)
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) = layoutCells()

    private fun layoutCells() {
        val n = buttons.size
        if (n == 0 || width == 0) {
            cells = emptyArray()
            return
        }
        val gap = 10 * dp
        val out = arrayOfNulls<RectF>(n)
        var gridH = height.toFloat()

        // Power buttons: one low row along the bottom, kept apart from the rest.
        val power = buttons.indices.filter { buttons[it].kind == ActionKind.Power }
        if (power.isNotEmpty()) {
            val h = (48 * dp).coerceAtMost(height * 0.3f)
            val w = (width - gap * (power.size - 1)) / power.size
            val top = height - h
            power.forEachIndexed { k, i ->
                val l = k * (w + gap)
                out[i] = RectF(l + dp / 2, top + dp / 2, l + w - dp / 2, height - dp / 2)
            }
            gridH = top - 2 * gap
        }

        val main = buttons.indices.filter { buttons[it].kind != ActionKind.Power }
        val m = main.size
        if (m > 0) {
            val minH = 56 * dp
            // Start from a comfortable grid; add columns until every button fits on screen.
            var cols = if (width > height) 5 else 3
            while (cols < m && ((m + cols - 1) / cols) * (minH + gap) - gap > gridH) cols++
            val rows = (m + cols - 1) / cols
            val cw = (width - gap * (cols - 1)) / cols
            // Fill the height, but keep buttons button-sized when there are only a few.
            val ch = ((gridH - gap * (rows - 1)) / rows).coerceAtMost(cw * 0.7f)
            main.forEachIndexed { k, i ->
                val l = (k % cols) * (cw + gap)
                val t = (k / cols) * (ch + gap)
                out[i] = RectF(l + dp / 2, t + dp / 2, l + cw - dp / 2, t + ch - dp / 2)
            }
        }
        cells = Array(n) { out[it]!! }
    }

    override fun onDraw(c: Canvas) {
        if (buttons.isEmpty()) {
            caption.textSize = 13 * dp
            caption.color = Theme.TEXT_3
            c.drawText("brak przycisków: połącz telefon z agentem", width / 2f, height / 2f, caption)
            return
        }
        val now = SystemClock.uptimeMillis()
        val radius = 12 * dp
        for ((i, b) in buttons.withIndex()) {
            val r = cells.getOrNull(i) ?: continue
            val asking = b.id == armed && now - armedAt < CONFIRM_MS
            val inverted = i == pressed || asking
            if (inverted) c.drawRoundRect(r, radius, radius, fill) else c.drawRoundRect(r, radius, radius, outline)
            if ((flashUntil[b.id] ?: 0) > now) {
                flash.pathEffect = if (flashOk[b.id] == true) null else dashed
                c.drawRoundRect(r, radius, radius, flash)
            }
            when {
                asking -> drawConfirm(c, b.label, r)
                b.kind == ActionKind.Power -> drawPower(c, b.label, r, inverted)
                else -> {
                    val st = states[b.id]
                    val lit = st?.active == true && !inverted
                    if (lit) c.drawRoundRect(r, radius, radius, activeOutline)
                    label.color = if (inverted) Theme.BLACK else Theme.WHITE
                    caption.color = when {
                        inverted -> Theme.BLACK
                        lit -> Theme.WHITE
                        else -> Theme.TEXT_3
                    }
                    caption.textSize = (10 * dp).coerceAtMost(r.height() * 0.12f)
                    drawLabel(c, b.label, r)
                    c.drawText(st?.text ?: kindName(b.kind), r.centerX(), r.bottom - r.height() * 0.12f, caption)
                }
            }
        }
    }

    /** One line if it fits, else split at the space nearest the middle; shrink to fit either way. */
    private fun drawLabel(c: Canvas, text: String, r: RectF) {
        val maxW = r.width() - 20 * dp
        label.textSize = (18 * dp).coerceAtMost(r.height() * 0.22f)
        val cy = r.centerY() - r.height() * 0.04f
        if (label.measureText(text) <= maxW) {
            c.drawText(text, r.centerX(), cy + label.textSize / 3, label)
            return
        }
        val mid = text.length / 2
        val split = (text.indices).filter { text[it] == ' ' }.minByOrNull { kotlin.math.abs(it - mid) }
        if (split != null) {
            val a = text.substring(0, split)
            val b = text.substring(split + 1)
            while (label.textSize > 10 * dp && maxOf(label.measureText(a), label.measureText(b)) > maxW) label.textSize -= dp
            c.drawText(a, r.centerX(), cy - label.textSize * 0.15f, label)
            c.drawText(b, r.centerX(), cy + label.textSize * 0.95f, label)
        } else {
            while (label.textSize > 10 * dp && label.measureText(text) > maxW) label.textSize -= dp
            c.drawText(text, r.centerX(), cy + label.textSize / 3, label)
        }
    }

    /** Power row: one line, grey rather than white, since these are rarely needed. */
    private fun drawPower(c: Canvas, text: String, r: RectF, inverted: Boolean) {
        label.color = if (inverted) Theme.BLACK else Theme.TEXT_2
        label.textSize = (15 * dp).coerceAtMost(r.height() * 0.34f)
        fitWidth(text, r.width() - 16 * dp)
        c.drawText(text, r.centerX(), r.centerY() + label.textSize * 0.36f, label)
    }

    /** Waiting for the confirming tap: "NA PEWNO?" over the label, black on white. */
    private fun drawConfirm(c: Canvas, text: String, r: RectF) {
        caption.color = Theme.BLACK
        caption.textSize = (11 * dp).coerceAtMost(r.height() * 0.22f)
        label.color = Theme.BLACK
        label.textSize = (16 * dp).coerceAtMost(r.height() * 0.3f)
        fitWidth(text, r.width() - 16 * dp)
        // Cap heights (~0.72 of the size) and a half-line between the two.
        val capC = caption.textSize * 0.72f
        val capL = label.textSize * 0.72f
        val space = label.textSize * 0.5f
        val y = r.centerY() - (capC + space + capL) / 2 + capC
        c.drawText("NA PEWNO?", r.centerX(), y, caption)
        c.drawText(text, r.centerX(), y + space + capL, label)
    }

    private fun fitWidth(text: String, maxW: Float) {
        while (label.textSize > 9 * dp && label.measureText(text) > maxW) label.textSize -= dp
    }

    private fun hit(x: Float, y: Float): Int = cells.indexOfFirst { it.contains(x, y) }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                pressed = hit(e.x, e.y)
                invalidate()
            }
            MotionEvent.ACTION_UP -> {
                val i = hit(e.x, e.y)
                if (i >= 0 && i == pressed) tap(buttons[i]) else armed = -1
                pressed = -1
                invalidate()
            }
            MotionEvent.ACTION_CANCEL -> {
                pressed = -1
                invalidate()
            }
        }
        return true
    }

    /**
     * A button marked `confirm` sends only on a second tap within 3 s, and not
     * sooner than 0.4 s after the first: a bouncing finger is not a decision.
     */
    private fun tap(b: ActionDesc) {
        val now = SystemClock.uptimeMillis()
        if (b.confirm) {
            val since = now - armedAt
            if (b.id != armed || since >= CONFIRM_MS) {
                armed = b.id
                armedAt = now
                performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                postInvalidateDelayed(CONFIRM_MS + 20)
                return
            }
            if (since < CONFIRM_MIN_MS) return
        }
        armed = -1
        performHapticFeedback(
            if (b.confirm) HapticFeedbackConstants.LONG_PRESS else HapticFeedbackConstants.VIRTUAL_KEY,
        )
        onPress(b.id)
    }

    private companion object {
        const val FLASH_MS = 700L
        const val CONFIRM_MS = 3_000L
        const val CONFIRM_MIN_MS = 400L

        fun kindName(k: ActionKind) = when (k) {
            ActionKind.Media -> "MULTIMEDIA"
            ActionKind.Volume -> "GŁOŚNOŚĆ"
            ActionKind.Hotkey -> "SKRÓT"
            ActionKind.Launch -> "URUCHOM"
            ActionKind.Power -> "ZASILANIE"
        }
    }
}
