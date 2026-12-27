package dev.maklo.phonedeck

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.drawable.GradientDrawable
import android.text.TextUtils
import android.view.Gravity
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.TextView

/**
 * Volume mixer page, monochrome: master volume plus one row per app, each a
 * white slider and a text mute toggle (inverted when muted). Rows are rebuilt
 * only when the set of apps changes; a row the user is dragging is not
 * overwritten by updates from the PC.
 */
class MixerView(context: Context) : ScrollView(context) {

    /** pid (or [Proto.MASTER_VOLUME]), percent. */
    var onVolume: (Long, Int) -> Unit = { _, _ -> }
    var onMute: (Long, Boolean) -> Unit = { _, _ -> }

    private class Row(val name: TextView, val seek: SeekBar, val value: TextView, val mute: TextView) {
        var dragging = false
        var muted = false
        var lastSentAt = 0L
    }

    private val dp = resources.displayMetrics.density
    private val column = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
    private val rows = LinkedHashMap<Long, Row>()
    private var shownPids: List<Long> = emptyList()

    /** Too narrow for name, slider, value and mute on one line (a phone held upright). */
    private var narrow = false

    init {
        isVerticalScrollBarEnabled = false
        addView(column)
        column.addView(label("łączenie…"))
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        val now = w < 520 * dp
        if (now != narrow) {
            narrow = now
            shownPids = emptyList() // the next state from the PC builds the rows anew
        }
    }

    private fun label(text: String) = TextView(context).apply {
        this.text = text
        setTextColor(Theme.TEXT_3)
        typeface = Theme.medium
        textSize = 11f
        letterSpacing = 0.12f
        setPadding(0, (14 * dp).toInt(), 0, (2 * dp).toInt())
    }

    fun set(state: AudioState) {
        val pids = listOf(Proto.MASTER_VOLUME) + state.apps.map { it.pid }
        if (pids != shownPids) rebuild(pids)
        update(Proto.MASTER_VOLUME, "Główna", state.master, state.masterMuted, active = false)
        for (a in state.apps) update(a.pid, a.name, a.volume, a.muted, a.active)
    }

    private fun rebuild(pids: List<Long>) {
        column.removeAllViews()
        rows.clear()
        shownPids = pids
        column.addView(label("GŁOŚNOŚĆ"))
        for (pid in pids) {
            if (pid != Proto.MASTER_VOLUME && rows.size == 1) column.addView(label("APLIKACJE"))
            rows[pid] = makeRow(pid)
        }
    }

    private fun makeRow(pid: Long): Row {
        val name = TextView(context).apply {
            textSize = 15f
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        }
        val value = TextView(context).apply {
            setTextColor(Theme.TEXT_2)
            typeface = Theme.light
            textSize = 15f
            gravity = Gravity.END
        }
        val mute = TextView(context).apply {
            textSize = 11f
            typeface = Theme.medium
            letterSpacing = 0.1f
            gravity = Gravity.CENTER
            setPadding((12 * dp).toInt(), (8 * dp).toInt(), (12 * dp).toInt(), (8 * dp).toInt())
        }
        val seek = SeekBar(context).apply {
            max = 100
            progressTintList = ColorStateList.valueOf(Theme.WHITE)
            progressBackgroundTintList = ColorStateList.valueOf(Theme.TEXT_3)
            thumbTintList = ColorStateList.valueOf(Theme.WHITE)
            splitTrack = false
        }
        val row = Row(name, seek, value, mute)
        seek.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
            override fun onProgressChanged(s: SeekBar, progress: Int, fromUser: Boolean) {
                if (!fromUser) return
                value.text = "$progress"
                // Follow the finger, but no more than ~12 messages a second.
                val now = System.currentTimeMillis()
                if (now - row.lastSentAt >= 80) {
                    row.lastSentAt = now
                    onVolume(pid, progress)
                }
            }

            override fun onStartTrackingTouch(s: SeekBar) {
                row.dragging = true
            }

            override fun onStopTrackingTouch(s: SeekBar) {
                row.dragging = false
                onVolume(pid, s.progress) // the final value always goes out
            }
        })
        mute.setOnClickListener { onMute(pid, !row.muted) }
        if (narrow) column.addView(name, LinearLayout.LayoutParams(-1, -2).apply { topMargin = (10 * dp).toInt() })
        column.addView(LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = (52 * dp).toInt()
            if (!narrow) addView(name, LinearLayout.LayoutParams((190 * dp).toInt(), -2))
            addView(seek, LinearLayout.LayoutParams(0, -2, 1f))
            addView(value, LinearLayout.LayoutParams((44 * dp).toInt(), -2))
            addView(mute, LinearLayout.LayoutParams((104 * dp).toInt(), -2).apply { marginStart = (12 * dp).toInt() })
        })
        return row
    }

    private fun update(pid: Long, label: String, volume: Int, muted: Boolean, active: Boolean) {
        val row = rows[pid] ?: return
        row.name.text = if (active) "♪  $label" else label
        row.name.setTextColor(if (active) Theme.WHITE else Theme.TEXT_2)
        row.name.typeface = if (active) Theme.medium else Theme.regular
        row.muted = muted
        row.mute.text = if (muted) "WYCISZONE" else "WYCISZ"
        row.mute.setTextColor(if (muted) Theme.BLACK else Theme.TEXT_3)
        row.mute.background = GradientDrawable().apply {
            cornerRadius = 6 * dp
            if (muted) setColor(Theme.WHITE) else setStroke(dp.toInt().coerceAtLeast(1), Theme.LINE)
        }
        row.seek.alpha = if (muted) 0.35f else 1f
        if (!row.dragging) {
            row.seek.progress = volume
            row.value.text = "$volume"
        }
    }
}
