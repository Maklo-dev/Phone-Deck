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
 */
class DeckView(context: Context) : View(context) {

    var onPress: (Int) -> Unit = {}

    private var buttons: List<ActionDesc> = emptyList()
    private var cells: Array<RectF> = emptyArray()
    private var pressed = -1
    private val flashOk = HashMap<Int, Boolean>()
    private val flashUntil = HashMap<Int, Long>()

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
    private val dashed = DashPathEffect(floatArrayOf(6 * dp, 5 * dp), 0f)
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Theme.WHITE }
    private val label = Theme.textPaint(context, 18f, Theme.WHITE, Theme.regular).apply { textAlign = Paint.Align.CENTER }
    private val caption = Theme.textPaint(context, 10f, Theme.TEXT_3, Theme.medium).apply {
        textAlign = Paint.Align.CENTER
        letterSpacing = 0.12f
    }

    fun setButtons(list: List<ActionDesc>) {
        buttons = list
        layoutCells()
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
        val minH = 56 * dp
        // Start from a comfortable grid; add columns until every button fits on screen.
        var cols = if (width > height) 5 else 3
        while (cols < n && ((n + cols - 1) / cols) * (minH + gap) - gap > height) cols++
        val rows = (n + cols - 1) / cols
        val cw = (width - gap * (cols - 1)) / cols
        // Fill the height, but keep buttons button-sized when there are only a few.
        val ch = ((height - gap * (rows - 1)) / rows).coerceAtMost(cw * 0.7f)
        cells = Array(n) { i ->
            val l = (i % cols) * (cw + gap)
            val t = (i / cols) * (ch + gap)
            RectF(l + dp / 2, t + dp / 2, l + cw - dp / 2, t + ch - dp / 2)
        }
    }

    override fun onDraw(c: Canvas) {
        if (buttons.isEmpty()) {
            caption.textSize = 13 * dp
            c.drawText("brak przycisków: połącz telefon z agentem", width / 2f, height / 2f, caption)
            return
        }
        val now = SystemClock.uptimeMillis()
        val radius = 12 * dp
        for ((i, b) in buttons.withIndex()) {
            val r = cells.getOrNull(i) ?: continue
            val down = i == pressed
            if (down) c.drawRoundRect(r, radius, radius, fill) else c.drawRoundRect(r, radius, radius, outline)
            if ((flashUntil[b.id] ?: 0) > now) {
                flash.pathEffect = if (flashOk[b.id] == true) null else dashed
                c.drawRoundRect(r, radius, radius, flash)
            }
            label.color = if (down) Theme.BLACK else Theme.WHITE
            caption.color = if (down) Theme.BLACK else Theme.TEXT_3
            caption.textSize = (10 * dp).coerceAtMost(r.height() * 0.12f)
            drawLabel(c, b.label, r)
            c.drawText(kindName(b.kind), r.centerX(), r.bottom - r.height() * 0.12f, caption)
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
                if (i >= 0 && i == pressed) {
                    performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                    onPress(buttons[i].id)
                }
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

    private companion object {
        const val FLASH_MS = 700L

        fun kindName(k: ActionKind) = when (k) {
            ActionKind.Media -> "MULTIMEDIA"
            ActionKind.Volume -> "GŁOŚNOŚĆ"
            ActionKind.Hotkey -> "SKRÓT"
            ActionKind.Launch -> "URUCHOM"
        }
    }
}
