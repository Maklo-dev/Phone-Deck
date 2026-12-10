package dev.maklo.phonedeck

import android.content.Context
import android.os.SystemClock
import android.text.TextUtils
import android.view.HapticFeedbackConstants
import android.view.View
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

/**
 * Windows notifications from the PC, newest first, monochrome: app and age in
 * dim caps, title in white, two lines of body in grey, hairline separators.
 * Long-press one to remove it from the Windows action center.
 */
class NotificationsView(context: Context) : ScrollView(context) {

    var onDismiss: (Long) -> Unit = {}

    /** Called with the number of notifications, e.g. for the tab title. */
    var onCount: (Int) -> Unit = {}

    /** Called when a notification arrives that was not there before (wakes a dimmed screen). */
    var onNew: () -> Unit = {}

    private val dp = resources.displayMetrics.density
    private val column = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
    private var known: Set<Long>? = null
    private var state: NotificationsState? = null
    private var receivedAt = 0L

    init {
        isVerticalScrollBarEnabled = false
        addView(column)
        showMessage("łączenie…")
    }

    fun set(s: NotificationsState) {
        val ids = s.items.map { it.id }.toSet()
        val before = known
        if (before != null && (ids - before).isNotEmpty()) {
            performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY) // CONFIRM needs API 30
            onNew()
        }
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
            !s.available -> showMessage("Powiadomienia niedostępne\n${s.reason}")
            s.items.isEmpty() -> showMessage("Brak powiadomień")
            else -> {
                val elapsed = (SystemClock.elapsedRealtime() - receivedAt) / 1000
                s.items.forEachIndexed { i, n ->
                    if (i > 0) column.addView(View(context).apply { setBackgroundColor(Theme.LINE) }, LinearLayout.LayoutParams(-1, dp.toInt().coerceAtLeast(1)))
                    column.addView(item(n, n.ageS + elapsed))
                }
            }
        }
    }

    private fun showMessage(text: String) {
        column.removeAllViews()
        column.addView(TextView(context).apply {
            this.text = text
            setTextColor(Theme.TEXT_3)
            textSize = 14f
            setPadding(0, (24 * dp).toInt(), 0, 0)
        })
    }

    private fun item(n: NotificationInfo, ageS: Long): LinearLayout {
        fun text(t: String, size: Float, color: Int, lines: Int) = TextView(context).apply {
            text = t
            textSize = size
            setTextColor(color)
            maxLines = lines
            ellipsize = TextUtils.TruncateAt.END
        }
        return LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(0, (10 * dp).toInt(), 0, (10 * dp).toInt())
            addView(text("${n.app.ifEmpty { "?" }.uppercase()}  ·  ${age(ageS)}", 10f, Theme.TEXT_3, 1).apply {
                typeface = Theme.medium
                letterSpacing = 0.1f
            })
            if (n.title.isNotEmpty()) addView(text(n.title, 16f, Theme.WHITE, 1).apply { setPadding(0, (3 * dp).toInt(), 0, 0) })
            if (n.body.isNotEmpty()) addView(text(n.body, 14f, Theme.TEXT_2, 2))
            setOnLongClickListener {
                performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                alpha = 0.3f
                onDismiss(n.id)
                true
            }
        }
    }

    private fun age(s: Long) = when {
        s < 60 -> "teraz"
        s < 3600 -> "${s / 60} min"
        s < 86_400 -> "${s / 3600} godz."
        else -> "${s / 86_400} d"
    }
}
