package dev.maklo.phonedeck

import android.content.Context
import android.graphics.drawable.GradientDrawable
import android.os.SystemClock
import android.text.TextUtils
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

/**
 * Windows notifications from the PC, newest first, monochrome: app and age in
 * dim caps, title in white, body in grey, hairline separators.
 *
 * Tap one to expand it: the whole text and its actions (open the app on the
 * PC, copy a code or the text to the PC clipboard, open a link on the PC,
 * close it). The agent worked out which actions apply; a button only sends
 * the action's index. Nothing is removed without an explicit button, and
 * "Clear all" needs a second tap within 3 s.
 */
class NotificationsView(context: Context) : ScrollView(context) {

    var onDismiss: (Long) -> Unit = {}

    /** Notification id, index into its `actions`. */
    var onAction: (Long, Int) -> Unit = { _, _ -> }
    var onClearAll: () -> Unit = {}

    /** Called with the number of notifications, e.g. for the tab title. */
    var onCount: (Int) -> Unit = {}

    /** Called when a notification arrives that was not there before (wakes a dimmed screen). */
    var onNew: () -> Unit = {}

    private val dp = resources.displayMetrics.density
    private val column = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
    private val list = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
    private val result = TextView(context).apply {
        textSize = 13f
        maxLines = 1
        ellipsize = TextUtils.TruncateAt.END
        setTextColor(Theme.TEXT_2)
    }
    private val clearAll = pill("WYCZYŚĆ WSZYSTKIE")
    private val header = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        setPadding(0, (4 * dp).toInt(), 0, (6 * dp).toInt())
        addView(result, LinearLayout.LayoutParams(0, -2, 1f))
        addView(clearAll)
    }

    private var known: Set<Long>? = null
    private var state: NotificationsState? = null
    private var receivedAt = 0L
    private val expanded = HashSet<Long>()
    private var confirmUntil = 0L
    private val clearResult = Runnable { result.text = "" }
    private val resetClear = Runnable { styleClear(confirm = false) }

    init {
        isVerticalScrollBarEnabled = false
        addView(column)
        column.addView(header)
        column.addView(list)
        clearAll.setOnClickListener {
            val now = SystemClock.uptimeMillis()
            if (now < confirmUntil) {
                confirmUntil = 0
                styleClear(confirm = false)
                performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                onClearAll()
            } else {
                confirmUntil = now + CONFIRM_MS
                styleClear(confirm = true)
                removeCallbacks(resetClear)
                postDelayed(resetClear, CONFIRM_MS)
            }
        }
        styleClear(confirm = false)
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
        expanded.retainAll(ids)
        state = s
        receivedAt = SystemClock.elapsedRealtime()
        onCount(s.items.size)
        renderWhenSettled()
    }

    /**
     * A new notification inserts a row at the top and pushes the rest down. Doing
     * that while a finger is on the list (or just lifted) makes the next tap land
     * on the wrong row, so wait until touches have settled.
     */
    private fun renderWhenSettled() {
        removeCallbacks(deferredRender)
        val now = SystemClock.uptimeMillis()
        // A finger that seems to rest for 10 s is more likely a lost "up" event: stop waiting.
        val held = touching && now - lastTouchAt < 10_000
        val wait = if (held) SETTLE_MS else lastTouchAt + SETTLE_MS - now
        if (wait > 0) postDelayed(deferredRender, wait) else render()
    }

    private var touching = false
    private var lastTouchAt = 0L
    private val deferredRender = Runnable { renderWhenSettled() }

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN -> touching = true
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> touching = false
        }
        lastTouchAt = SystemClock.uptimeMillis()
        return super.dispatchTouchEvent(ev)
    }

    /** The agent's answer to an action, shown above the list for a few seconds. */
    fun showResult(ok: Boolean, message: String) {
        result.text = if (ok) "✓  $message" else "✕  $message"
        result.setTextColor(if (ok) Theme.TEXT_2 else Theme.WHITE)
        removeCallbacks(clearResult)
        postDelayed(clearResult, RESULT_MS)
    }

    /** Ages are relative; refresh them when the page is shown again. */
    fun refreshAges() = render()

    private fun render() {
        val s = state ?: return
        list.removeAllViews()
        clearAll.visibility = if (s.available && s.items.isNotEmpty()) View.VISIBLE else View.GONE
        when {
            !s.available -> showMessage("Powiadomienia niedostępne\n${s.reason}")
            s.items.isEmpty() -> showMessage("Brak powiadomień")
            else -> {
                val elapsed = (SystemClock.elapsedRealtime() - receivedAt) / 1000
                s.items.forEachIndexed { i, n ->
                    if (i > 0) list.addView(View(context).apply { setBackgroundColor(Theme.LINE) }, LinearLayout.LayoutParams(-1, dp.toInt().coerceAtLeast(1)))
                    list.addView(item(n, n.ageS + elapsed))
                }
            }
        }
    }

    private fun showMessage(text: String) {
        list.removeAllViews()
        list.addView(TextView(context).apply {
            this.text = text
            setTextColor(Theme.TEXT_3)
            textSize = 14f
            setPadding(0, (16 * dp).toInt(), 0, 0)
        })
    }

    private fun item(n: NotificationInfo, ageS: Long): LinearLayout {
        val open = n.id in expanded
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
            if (n.title.isNotEmpty()) addView(text(n.title, 16f, Theme.WHITE, if (open) 3 else 1).apply { setPadding(0, (3 * dp).toInt(), 0, 0) })
            if (n.body.isNotEmpty()) addView(text(n.body, 14f, Theme.TEXT_2, if (open) 12 else 2))
            if (open) addView(actionsRow(n))
            // No long-press-to-close: a resting thumb would silently remove a
            // notification from Windows. Closing is the explicit ZAMKNIJ button.
            setOnClickListener {
                if (!expanded.add(n.id)) expanded.remove(n.id)
                render()
            }
        }
    }

    private fun actionsRow(n: NotificationInfo): View {
        val row = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, (10 * dp).toInt(), 0, 0)
        }
        n.actions.forEachIndexed { i, a ->
            row.addView(pill(actionText(a)).apply {
                setOnClickListener {
                    performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                    onAction(n.id, i)
                }
            }, gap())
        }
        row.addView(pill("ZAMKNIJ").apply {
            setOnClickListener {
                performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                onDismiss(n.id)
            }
        }, gap())
        return HorizontalScrollView(context).apply {
            isHorizontalScrollBarEnabled = false
            addView(row)
        }
    }

    private fun gap() = LinearLayout.LayoutParams(-2, -2).apply { marginEnd = (10 * dp).toInt() }

    private fun pill(label: String) = TextView(context).apply {
        text = label
        textSize = 12f
        typeface = Theme.medium
        letterSpacing = 0.08f
        gravity = Gravity.CENTER
        maxLines = 1
        setTextColor(Theme.TEXT_2)
        setPadding((14 * dp).toInt(), (9 * dp).toInt(), (14 * dp).toInt(), (9 * dp).toInt())
        background = GradientDrawable().apply {
            cornerRadius = 8 * dp
            setStroke(dp.toInt().coerceAtLeast(1), 0xFF3A3A3A.toInt())
        }
    }

    /** Waiting for the confirming second tap: inverted, like a pressed button. */
    private fun styleClear(confirm: Boolean) {
        val count = state?.items?.size ?: 0
        clearAll.text = if (confirm) "NA PEWNO? USUŃ $count" else "WYCZYŚĆ WSZYSTKIE"
        clearAll.setTextColor(if (confirm) Theme.BLACK else Theme.TEXT_3)
        clearAll.background = GradientDrawable().apply {
            cornerRadius = 8 * dp
            if (confirm) setColor(Theme.WHITE) else setStroke(dp.toInt().coerceAtLeast(1), Theme.LINE)
        }
    }

    private fun actionText(a: NotificationAction) = when (a.kind) {
        NotificationActionKind.OpenApp -> "OTWÓRZ NA PC"
        NotificationActionKind.CopyCode -> "KOPIUJ KOD ${a.label}"
        NotificationActionKind.OpenLink -> "OTWÓRZ ${a.label.uppercase()}"
        NotificationActionKind.CopyText -> "KOPIUJ TEKST"
    }

    private fun age(s: Long) = when {
        s < 60 -> "teraz"
        s < 3600 -> "${s / 60} min"
        s < 86_400 -> "${s / 3600} godz."
        else -> "${s / 86_400} d"
    }

    private companion object {
        const val CONFIRM_MS = 3_000L
        const val RESULT_MS = 4_000L
        const val SETTLE_MS = 1_500L
    }
}
