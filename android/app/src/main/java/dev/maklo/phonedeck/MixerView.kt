package dev.maklo.phonedeck

import android.content.Context
import android.graphics.Color
import android.view.Gravity
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.TextView

/**
 * Volume mixer page: master volume plus one row per app, each with a slider
 * and a mute toggle. Rows are rebuilt only when the set of apps changes; a row
 * the user is dragging is not overwritten by updates from the PC.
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

    private val column = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
    private val rows = LinkedHashMap<Long, Row>()
    private var shownPids: List<Long> = emptyList()

    init {
        addView(column)
        column.addView(TextView(context).apply {
            text = "łączenie…"
            setTextColor(Color.GRAY)
        })
    }

    fun set(state: AudioState) {
        val pids = listOf(Proto.MASTER_VOLUME) + state.apps.map { it.pid }
        if (pids != shownPids) rebuild(state, pids)
        update(Proto.MASTER_VOLUME, "Głośność główna", state.master, state.masterMuted, active = false)
        for (a in state.apps) update(a.pid, a.name, a.volume, a.muted, a.active)
    }

    private fun rebuild(state: AudioState, pids: List<Long>) {
        column.removeAllViews()
        rows.clear()
        shownPids = pids
        for (pid in pids) {
            val row = makeRow(pid)
            rows[pid] = row
            if (pid == Proto.MASTER_VOLUME && state.apps.isNotEmpty()) {
                column.addView(TextView(context).apply {
                    text = "Aplikacje"
                    setTextColor(Color.GRAY)
                    setPadding(0, 24, 0, 4)
                }, 1.coerceAtMost(column.childCount))
            }
        }
    }

    private fun makeRow(pid: Long): Row {
        val dp = resources.displayMetrics.density
        val name = TextView(context).apply {
            setTextColor(Color.WHITE)
            textSize = 15f
            width = (160 * dp).toInt()
            maxLines = 1
        }
        val value = TextView(context).apply {
            setTextColor(Color.LTGRAY)
            textSize = 14f
            width = (48 * dp).toInt()
            gravity = Gravity.END
        }
        val mute = TextView(context).apply {
            textSize = 22f
            setPadding((12 * dp).toInt(), 0, (12 * dp).toInt(), 0)
        }
        val seek = SeekBar(context).apply { max = 100 }
        val row = Row(name, seek, value, mute)
        seek.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
            override fun onProgressChanged(s: SeekBar, progress: Int, fromUser: Boolean) {
                if (!fromUser) return
                value.text = "$progress%"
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
        column.addView(LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, (6 * dp).toInt(), 0, (6 * dp).toInt())
            addView(name)
            addView(seek, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
            addView(value)
            addView(mute)
        })
        return row
    }

    private fun update(pid: Long, label: String, volume: Int, muted: Boolean, active: Boolean) {
        val row = rows[pid] ?: return
        row.name.text = if (active) "♪ $label" else label
        row.name.setTextColor(if (active) 0xFF66BB6A.toInt() else Color.WHITE)
        row.muted = muted
        row.mute.text = if (muted) "🔇" else "🔊"
        row.seek.alpha = if (muted) 0.4f else 1f
        if (!row.dragging) {
            row.seek.progress = volume
            row.value.text = "$volume%"
        }
    }
}
