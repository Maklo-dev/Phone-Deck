package dev.maklo.phonedeck

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.view.MotionEvent
import android.view.View
import kotlin.math.hypot
import kotlin.math.min

/**
 * What the phone shows while the PC is off: one power button on black, its
 * label and a line of status. Dim while idle, since static pixels burn in;
 * white while pressed.
 */
class PowerView(context: Context) : View(context) {

    var onPress: () -> Unit = {}

    /** What the phone knows, e.g. "PC jest wyłączony". */
    var status = ""
        set(value) {
            if (field == value) return
            field = value
            invalidate()
        }

    /** Smaller lines under the status, e.g. what to check; "\n" breaks lines. */
    var hint = ""
        set(value) {
            if (field == value) return
            field = value
            invalidate()
        }

    private val dp = resources.displayMetrics.density
    private var pressed = false
    private var cx = 0f
    private var cy = 0f
    private var r = 0f
    private val arc = RectF()

    private val ring = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 2 * dp
    }
    private val icon = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 3 * dp
        strokeCap = Paint.Cap.ROUND
    }
    private val labelPaint = Theme.textPaint(context, 15f, Theme.TEXT_2, Theme.medium).apply {
        letterSpacing = 0.2f
        textAlign = Paint.Align.CENTER
    }
    private val statusPaint = Theme.textPaint(context, 13f, Theme.TEXT_3).apply { textAlign = Paint.Align.CENTER }
    private val hintPaint = Theme.textPaint(context, 12f, Theme.TEXT_3).apply { textAlign = Paint.Align.CENTER }

    init {
        contentDescription = "Uruchom PC"
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        r = min(w, h) * 0.17f
        cx = w / 2f
        cy = h * 0.4f
    }

    override fun onDraw(c: Canvas) {
        val color = if (pressed) Theme.WHITE else Theme.TEXT_3
        ring.color = color
        c.drawCircle(cx, cy, r, ring)
        // The power symbol: a ring open at the top, a stroke through the gap.
        icon.color = if (pressed) Theme.WHITE else Theme.TEXT_2
        val ir = r * 0.42f
        arc.set(cx - ir, cy - ir, cx + ir, cy + ir)
        c.drawArc(arc, -60f, 300f, false, icon)
        c.drawLine(cx, cy - ir * 1.2f, cx, cy - ir * 0.2f, icon)

        var y = cy + r + 36 * dp
        c.drawText("URUCHOM PC", cx, y, labelPaint)
        if (status.isNotEmpty()) {
            y += 28 * dp
            c.drawText(status, cx, y, statusPaint)
        }
        for (line in hint.split('\n')) {
            if (line.isEmpty()) continue
            y += 19 * dp
            c.drawText(line, cx, y, hintPaint)
        }
    }

    /** The whole area around the ring presses it: easy to hit on a dark screen. */
    override fun onTouchEvent(e: MotionEvent): Boolean {
        val inside = hypot(e.x - cx, e.y - cy) <= r * 1.4f
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                if (!inside) return false
                pressed = true
                invalidate()
            }
            MotionEvent.ACTION_MOVE -> if (pressed && !inside) {
                pressed = false
                invalidate()
            }
            MotionEvent.ACTION_UP -> {
                if (pressed && inside) performClick()
                pressed = false
                invalidate()
            }
            MotionEvent.ACTION_CANCEL -> {
                pressed = false
                invalidate()
            }
        }
        return true
    }

    override fun performClick(): Boolean {
        super.performClick()
        onPress()
        return true
    }
}
