package dev.maklo.phonedeck

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View

/**
 * Grid of deck buttons received from the agent. Drawn on a Canvas like the
 * charts; a tap sends `Invoke(id)`, and the agent's `ActionDone` flashes the
 * button green or red.
 */
class DeckView(context: Context) : View(context) {

    var onPress: (Int) -> Unit = {}

    private var buttons: List<ActionDesc> = emptyList()
    private var cells: Array<RectF> = emptyArray()
    private var pressed = -1
    private val flashColor = HashMap<Int, Int>()
    private val flashUntil = HashMap<Int, Long>()

    private val dp = resources.displayMetrics.density
    private val bg = Paint(Paint.ANTI_ALIAS_FLAG)
    private val border = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 3 * dp
    }
    private val label = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFFFFFFFF.toInt()
        textAlign = Paint.Align.CENTER
    }
    private val caption = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0x99FFFFFF.toInt()
        textAlign = Paint.Align.CENTER
        textSize = 11 * dp
    }

    fun setButtons(list: List<ActionDesc>) {
        buttons = list
        layoutCells()
        invalidate()
    }

    fun showResult(id: Int, ok: Boolean) {
        flashColor[id] = if (ok) 0xFF66BB6A.toInt() else 0xFFEF5350.toInt()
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
        val gap = 8 * dp
        val minH = 56 * dp
        // Start from a comfortable grid; add columns until every button fits on screen.
        var cols = if (width > height) 5 else 3
        while (cols < n && ((n + cols - 1) / cols) * (minH + gap) - gap > height) cols++
        val rows = (n + cols - 1) / cols
        val cw = (width - gap * (cols - 1)) / cols
        // Fill the height, but keep buttons button-sized when there are only a few.
        val ch = ((height - gap * (rows - 1)) / rows).coerceAtMost(cw * 0.75f)
        cells = Array(n) { i ->
            val l = (i % cols) * (cw + gap)
            val t = (i / cols) * (ch + gap)
            RectF(l, t, l + cw, t + ch)
        }
    }

    override fun onDraw(c: Canvas) {
        if (buttons.isEmpty()) {
            caption.textSize = 14 * dp
            c.drawText("brak przycisków: połącz telefon z agentem", width / 2f, height / 2f, caption)
            caption.textSize = 11 * dp
            return
        }
        val now = SystemClock.uptimeMillis()
        val radius = 12 * dp
        for ((i, b) in buttons.withIndex()) {
            val r = cells.getOrNull(i) ?: continue
            bg.color = if (i == pressed) lighter(kindColor(b.kind)) else kindColor(b.kind)
            c.drawRoundRect(r, radius, radius, bg)
            if ((flashUntil[b.id] ?: 0) > now) {
                border.color = flashColor[b.id] ?: 0
                c.drawRoundRect(r, radius, radius, border)
            }
            drawLabel(c, b.label, r)
            c.drawText(kindName(b.kind), r.centerX(), r.bottom - 8 * dp, caption)
        }
    }

    /** One line if it fits, else split at the space nearest the middle, else shrink. */
    private fun drawLabel(c: Canvas, text: String, r: RectF) {
        val maxW = r.width() - 16 * dp
        label.textSize = 18 * dp
        if (label.measureText(text) <= maxW) {
            c.drawText(text, r.centerX(), r.centerY() + label.textSize / 3, label)
            return
        }
        val mid = text.length / 2
        val split = (0 until text.length).filter { text[it] == ' ' }.minByOrNull { kotlin.math.abs(it - mid) }
        if (split != null) {
            val a = text.substring(0, split)
            val b = text.substring(split + 1)
            while (label.textSize > 10 * dp && maxOf(label.measureText(a), label.measureText(b)) > maxW) label.textSize -= dp
            c.drawText(a, r.centerX(), r.centerY() - 2 * dp, label)
            c.drawText(b, r.centerX(), r.centerY() + label.textSize, label)
        } else {
            while (label.textSize > 10 * dp && label.measureText(text) > maxW) label.textSize -= dp
            c.drawText(text, r.centerX(), r.centerY() + label.textSize / 3, label)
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

        fun kindColor(k: ActionKind) = when (k) {
            ActionKind.Media -> 0xFF1E3A5F.toInt()
            ActionKind.Volume -> 0xFF1B4D4A.toInt()
            ActionKind.Hotkey -> 0xFF3F2A5C.toInt()
            ActionKind.Launch -> 0xFF5C3A1E.toInt()
        }

        fun kindName(k: ActionKind) = when (k) {
            ActionKind.Media -> "multimedia"
            ActionKind.Volume -> "głośność"
            ActionKind.Hotkey -> "skrót"
            ActionKind.Launch -> "uruchom"
        }

        fun lighter(c: Int): Int {
            fun ch(shift: Int) = (((c shr shift) and 0xFF) + 0x30).coerceAtMost(0xFF) shl shift
            return (0xFF shl 24) or ch(16) or ch(8) or ch(0)
        }
    }
}
