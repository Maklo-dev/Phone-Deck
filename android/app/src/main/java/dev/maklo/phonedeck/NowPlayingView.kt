package dev.maklo.phonedeck

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.os.SystemClock
import android.text.TextUtils
import android.text.TextPaint
import android.view.View

/**
 * "Now playing" strip: app, title, artist, play state and a progress bar.
 * The agent sends a message only on real changes; while playing, this view
 * advances the position itself and redraws once a second, and only while it
 * is visible.
 */
class NowPlayingView(context: Context) : View(context) {

    private var info: MediaInfo? = null
    private var receivedAt = 0L

    fun set(i: MediaInfo?) {
        info = i
        receivedAt = SystemClock.elapsedRealtime()
        invalidate()
    }

    private val dp = resources.displayMetrics.density
    private val bg = Paint().apply { color = 0xFF151515.toInt() }
    private val app = TextPaint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xFF9E9E9E.toInt(); textSize = 12 * dp }
    private val title = TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFFFFFFFF.toInt()
        textSize = 18 * dp
        typeface = Typeface.DEFAULT_BOLD
    }
    private val artist = TextPaint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xFFBDBDBD.toInt(); textSize = 14 * dp }
    private val time = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xFF9E9E9E.toInt(); textSize = 12 * dp }
    private val track = Paint().apply { color = 0xFF2C2C2C.toInt() }
    private val fill = Paint().apply { color = 0xFF66BB6A.toInt() }
    private val rect = RectF()

    override fun onDraw(c: Canvas) {
        rect.set(0f, 0f, width.toFloat(), height.toFloat())
        c.drawRoundRect(rect, 10 * dp, 10 * dp, bg)
        val pad = 12 * dp
        val i = info
        if (i == null) {
            c.drawText("Nic nie gra", pad, height / 2f + app.textSize / 3, app)
            return
        }
        val textW = width - 2 * pad
        var y = pad + app.textSize
        c.drawText(ellipsize("${if (i.playing) "▶" else "⏸"}  ${i.app}", app, textW), pad, y, app)
        y += title.textSize + 4 * dp
        c.drawText(ellipsize(i.title, title, textW), pad, y, title)
        y += artist.textSize + 4 * dp
        c.drawText(ellipsize(i.artist, artist, textW), pad, y, artist)

        val pos = position(i)
        val barTop = height - pad - 4 * dp
        val label = if (i.durationMs > 0) "${clock(pos)} / ${clock(i.durationMs)}" else clock(pos)
        val labelW = time.measureText(label)
        c.drawText(label, width - pad - labelW, barTop + 4 * dp, time)
        if (i.durationMs > 0) {
            val right = width - pad - labelW - 10 * dp
            rect.set(pad, barTop, right, barTop + 4 * dp)
            c.drawRoundRect(rect, 2 * dp, 2 * dp, track)
            rect.right = pad + (right - pad) * (pos.toFloat() / i.durationMs).coerceIn(0f, 1f)
            c.drawRoundRect(rect, 2 * dp, 2 * dp, fill)
        }
        // Tick the clock locally, once a second, only while playing and on screen.
        if (i.playing && isShown) postInvalidateDelayed(1000 - pos % 1000)
    }

    private fun position(i: MediaInfo): Long {
        val p = if (i.playing) i.positionMs + (SystemClock.elapsedRealtime() - receivedAt) else i.positionMs
        return if (i.durationMs > 0) p.coerceAtMost(i.durationMs) else p
    }

    private fun ellipsize(s: String, p: TextPaint, w: Float) = TextUtils.ellipsize(s, p, w, TextUtils.TruncateAt.END).toString()

    private fun clock(ms: Long): String {
        val s = ms / 1000
        return if (s >= 3600) "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60) else "%d:%02d".format(s / 60, s % 60)
    }
}
