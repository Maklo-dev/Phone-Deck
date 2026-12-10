package dev.maklo.phonedeck

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.os.SystemClock
import android.text.TextPaint
import android.text.TextUtils
import android.view.View

/**
 * "Now playing" strip, monochrome: app label, title in white, artist in grey,
 * a hairline progress bar. The agent sends a message only on real changes;
 * while playing, this view advances the position itself and redraws once a
 * second, and only while it is visible.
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
    private val outline = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = dp
        color = Theme.LINE
    }
    private val app = TextPaint(Theme.textPaint(context, 10f, Theme.TEXT_3, Theme.medium)).apply { letterSpacing = 0.12f }
    private val title = TextPaint(Theme.textPaint(context, 19f, Theme.WHITE, Theme.regular))
    private val artist = TextPaint(Theme.textPaint(context, 14f, Theme.TEXT_2))
    private val time = Theme.textPaint(context, 11f, Theme.TEXT_3)
    private val track = Paint().apply { color = Theme.LINE }
    private val fill = Paint().apply { color = Theme.WHITE }
    private val rect = RectF()

    override fun onDraw(c: Canvas) {
        rect.set(dp / 2, dp / 2, width - dp / 2, height - dp / 2)
        c.drawRoundRect(rect, 10 * dp, 10 * dp, outline)
        val pad = 14 * dp
        val i = info
        if (i == null) {
            c.drawText("NIC NIE GRA", pad, height / 2f + app.textSize / 3, app)
            return
        }
        val pos = position(i)
        val label = if (i.durationMs > 0) "${clock(pos)} / ${clock(i.durationMs)}" else clock(pos)
        val labelW = time.measureText(label)
        val textW = width - 2 * pad

        var y = pad + app.textSize
        c.drawText(ellipsize("${if (i.playing) "▶" else "❚❚"}   ${i.app.uppercase()}", app, textW - labelW - pad), pad, y, app)
        c.drawText(label, width - pad - labelW, y, time)
        y += title.textSize + 6 * dp
        c.drawText(ellipsize(i.title, title, textW), pad, y, title)
        y += artist.textSize + 4 * dp
        c.drawText(ellipsize(i.artist, artist, textW), pad, y, artist)

        if (i.durationMs > 0) {
            val barY = height - 1.5f * dp
            c.drawRect(pad, barY - dp, width - pad, barY, track)
            c.drawRect(pad, barY - dp, pad + (width - 2 * pad) * (pos.toFloat() / i.durationMs).coerceIn(0f, 1f), barY, fill)
        }
        // Tick the clock locally, once a second, only while playing and on screen.
        if (i.playing && isShown) postInvalidateDelayed(1000 - pos % 1000)
    }

    private fun position(i: MediaInfo): Long {
        val p = if (i.playing) i.positionMs + (SystemClock.elapsedRealtime() - receivedAt) else i.positionMs
        return if (i.durationMs > 0) p.coerceAtMost(i.durationMs) else p
    }

    private fun ellipsize(s: String, p: TextPaint, w: Float) =
        TextUtils.ellipsize(s, p, w.coerceAtLeast(0f), TextUtils.TruncateAt.END).toString()

    private fun clock(ms: Long): String {
        val s = ms / 1000
        return if (s >= 3600) "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60) else "%d:%02d".format(s / 60, s % 60)
    }
}
