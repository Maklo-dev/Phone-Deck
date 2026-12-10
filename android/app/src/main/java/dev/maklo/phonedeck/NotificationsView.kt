package dev.maklo.phonedeck

import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

/**
 * Windows notifications from the PC, newest first. Long-press one to remove it
 * from the Windows action center. A short haptic tick when a new one arrives.
 */
class NotificationsView(context: Context) : ScrollView(context) {

    var onDismiss: (Long) -> Unit = {}

    /** Called with the number of notifications, e.g. for the tab title. */
    var onCount: (Int) -> Unit = {}

    private val column = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
    private var known: Set<Long>? = null
    private var state: NotificationsState? = null
    private var receivedAt = 0L

    init {
        addView(column)
        showMessage("łączenie…")
    }

    fun set(s: NotificationsState) {
        val ids = s.items.map { it.id }.toSet()
        val before = known
        if (before != null && (ids - before).isNotEmpty()) performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY) // CONFIRM needs API 30
        known = ids
        state = s
        receivedAt = SystemClock.elapsedRealtime()
        onCount(s.items.size)
        render()
    }

    /** Ages are relative; refresh them when the page is shown again. */
    fun refreshAges() = render()

    private fun render() {
        val s = state ?: return
        column.removeAllViews()
        when {
            !s.available -> showMessage("Powiadomienia niedostępne:\n${s.reason}")
            s.items.isEmpty() -> showMessage("Brak powiadomień w centrum akcji Windows")
            else -> {
                val elapsed = (SystemClock.elapsedRealtime() - receivedAt) / 1000
                s.items.forEach { column.addView(card(it, it.ageS + elapsed)) }
            }
        }
    }

    private fun showMessage(text: String) {
        column.removeAllViews()
        column.addView(TextView(context).apply {
            this.text = text
            setTextColor(Color.GRAY)
            textSize = 15f
            setPadding(8, 24, 8, 24)
        })
    }

    private fun card(n: NotificationInfo, ageS: Long): LinearLayout {
        val dp = resources.displayMetrics.density
        fun line(text: String, size: Float, color: Int, bold: Boolean = false) = TextView(context).apply {
            this.text = text
            textSize = size
            setTextColor(color)
            if (bold) typeface = Typeface.DEFAULT_BOLD
        }
        return LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(0xFF151515.toInt())
            setPadding((14 * dp).toInt(), (10 * dp).toInt(), (14 * dp).toInt(), (10 * dp).toInt())
            layoutParams = LinearLayout.LayoutParams(-1, -2).apply { bottomMargin = (8 * dp).toInt() }
            addView(line("${n.app.ifEmpty { "?" }} · ${age(ageS)}", 12f, 0xFF9E9E9E.toInt()))
            if (n.title.isNotEmpty()) addView(line(n.title, 16f, Color.WHITE, bold = true))
            if (n.body.isNotEmpty()) addView(line(n.body, 14f, 0xFFBDBDBD.toInt()))
            setOnLongClickListener {
                performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                alpha = 0.4f
                onDismiss(n.id)
                true
            }
        }
    }

    private fun age(s: Long) = when {
        s < 60 -> "teraz"
        s < 3600 -> "${s / 60} min temu"
        s < 86_400 -> "${s / 3600} godz. temu"
        else -> "${s / 86_400} d temu"
    }
}
