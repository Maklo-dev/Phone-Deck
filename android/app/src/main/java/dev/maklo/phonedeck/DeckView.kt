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
import java.util.Locale

/**
 * Grid of deck buttons received from the agent, monochrome: dim outlines on
 * black, white labels. Pressing inverts the button (white with black text).
 * The agent's answer flashes the outline: solid white = done, dashed = failed.
 * A tap sends `Invoke(id)`. Columns are added until every button fits.
 *
 * Power buttons (lock, sleep, restart, shut down) sit in one low, dimmer row
 * along the bottom, apart from the rest. Buttons marked `confirm` need a second
 * tap: the first one turns the button white and asks "NA PEWNO?" for 3 s.
 *
 * A button with a live state from the PC (the microphone, OBS) shows that state
 * under its label, and an active one gets a white outline: an outline rather than
 * a white fill, because a muted microphone can stay on screen for hours (burn-in).
 * The PC can also rename a button (an OBS scene slot takes the scene's name) or
 * hide it with an empty label (a slot without a scene), and put a clock after the
 * state (OBS recording time), which ticks here: no message from the PC per second.
 *
 * The agent groups buttons into sections: "Ogólne" and one per app (Discord,
 * the browser, OBS...). They are tabs above the grid; the tab of the app in
 * front on the PC opens by itself, and a tap opens any other. The power row
 * stays in every tab. Only tabs with media buttons keep the "now playing" card
 * above the deck (see [onMediaTab]); the others use that room for buttons.
 */
class DeckView(context: Context) : View(context) {

    var onPress: (Int) -> Unit = {}

    /**
     * Whether the open tab has media buttons (play, next...): "Ogólne" and Spotify do,
     * OBS or DaVinci do not. The page shows what is playing only then, and gives its
     * room to the buttons otherwise. Called when that changes.
     */
    var onMediaTab: (Boolean) -> Unit = {}
    private var mediaTab: Boolean? = null

    private var buttons: List<ActionDesc> = emptyList()

    /** Per button, where it is drawn; null when its section is not the one shown. */
    private var cells: Array<RectF?> = emptyArray()
    private var pressed = -1

    /** Tabs from the agent; empty with an older agent (then every button is shown). */
    private var sections: List<SectionDesc> = emptyList()
    private var current = 0
    private var indexById: Map<Int, Int> = emptyMap()
    private var tabs: List<RectF> = emptyList()
    private var downTab = -1
    private val flashOk = HashMap<Int, Boolean>()
    private val flashUntil = HashMap<Int, Long>()

    /** Id of the button waiting for its confirming tap, and since when. */
    private var armed = -1
    private var armedAt = 0L

    private class State(val active: Boolean, val text: String)

    /** Live states by button id, from `ActionState`; reset with every new button list. */
    private val states = HashMap<Int, State>()

    /** Labels the agent changed since (OBS scene slots), by button id; "" hides the button. */
    private val labels = HashMap<Int, String>()

    /** A clock from the agent and when it arrived (uptime): a running one goes on from there. */
    private class Ticking(val clock: Clock, val at: Long)

    /** Clocks after the state text (OBS recording and stream time), by button id. */
    private val clocks = HashMap<Int, Ticking>()

    /** Redraws when a shown clock reaches its next second: one pending at a time. */
    private val tick = Runnable { invalidate() }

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
    private val activeOutline = Paint(Paint.ANTI_ALIAS_FLAG).apply {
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
    private val tabText = Theme.textPaint(context, 12f, Theme.TEXT_3, Theme.medium).apply {
        textAlign = Paint.Align.CENTER
        letterSpacing = 0.1f
    }
    private val tabLine = Paint().apply { color = Theme.LINE; strokeWidth = dp }

    fun setButtons(list: List<ActionDesc>) {
        buttons = list
        indexById = list.withIndex().associate { it.value.id to it.index }
        armed = -1
        states.clear()
        labels.clear()
        clocks.clear()
        layoutCells()
        reportMediaTab()
        invalidate()
    }

    /** The agent's tabs (sent after the buttons). The open one stays open if it still exists. */
    fun setSections(list: List<SectionDesc>) {
        sections = list
        if (current !in list.indices) current = 0
        layoutCells()
        reportMediaTab()
        invalidate()
    }

    /** Opens tab [index]: the agent says its app came to the front. */
    fun showSection(index: Int) {
        if (index !in sections.indices || index == current) return
        current = index
        armed = -1
        layoutCells()
        reportMediaTab()
        invalidate()
    }

    /** Without tabs (an older agent) every button is shown, the media ones too. */
    private fun reportMediaTab() {
        val media = sections.isEmpty() || shownMain().any { buttons[it].kind == ActionKind.Media }
        if (media != mediaTab) {
            mediaTab = media
            onMediaTab(media)
        }
    }

    fun setState(id: Int, active: Boolean, text: String) {
        states[id] = State(active, text)
        invalidate()
    }

    /** A new label for button [id] from the agent; "" hides the button until it gets one again. */
    fun setLabel(id: Int, text: String) {
        val wasHidden = labels[id] == ""
        labels[id] = text
        if (armed == id) armed = -1
        if (wasHidden != (text == "")) layoutCells()
        invalidate()
    }

    private fun labelOf(b: ActionDesc) = labels[b.id] ?: b.label

    /** A clock for button [id] that the agent sent at uptime [at]; null removes it. */
    fun setClock(id: Int, clock: Clock?, at: Long) {
        if (clock == null) clocks.remove(id) else clocks[id] = Ticking(clock, at)
        invalidate()
    }

    private fun elapsed(t: Ticking, now: Long): Long =
        t.clock.elapsedMs + if (t.clock.running) (now - t.at).coerceAtLeast(0) else 0

    override fun onDetachedFromWindow() {
        removeCallbacks(tick)
        super.onDetachedFromWindow()
    }

    fun showResult(id: Int, ok: Boolean) {
        flashOk[id] = ok
        flashUntil[id] = SystemClock.uptimeMillis() + FLASH_MS
        invalidate()
        postInvalidateDelayed(FLASH_MS + 20)
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) = layoutCells()

    /** Buttons of the open tab, in its order, power and hidden buttons aside; all of them without tabs. */
    private fun shownMain(): List<Int> {
        val main = if (sections.isEmpty()) {
            buttons.indices.toList()
        } else {
            sections[current.coerceIn(0, sections.size - 1)].buttons.mapNotNull { indexById[it] }
        }
        return main.filter { buttons[it].kind != ActionKind.Power && labels[buttons[it].id] != "" }
    }

    private fun layoutCells() {
        val n = buttons.size
        val out = arrayOfNulls<RectF>(n)
        cells = out
        tabs = emptyList()
        if (n == 0 || width == 0) return
        val gap = 10 * dp
        var gridTop = 0f
        var gridH = height.toFloat()

        // Tabs, when there is more than one section: as wide as their names, on as many
        // lines as they need (a phone held upright).
        if (sections.size > 1) {
            val h = TAB_H * dp
            tabText.textSize = 12 * dp
            var x = 0f
            var y = 0f
            tabs = sections.map {
                val w = (tabText.measureText(it.name.uppercase()) + 2 * TAB_PAD * dp).coerceAtMost(width.toFloat())
                if (x > 0f && x + w > width) {
                    x = 0f
                    y += h
                }
                RectF(x, y, x + w, y + h).also { x += w }
            }
            gridTop = y + h + gap
            gridH -= gridTop
        }

        // Power buttons: one low row along the bottom, kept apart from the rest, in every tab.
        val power = buttons.indices.filter { buttons[it].kind == ActionKind.Power }
        if (power.isNotEmpty()) {
            val h = (48 * dp).coerceAtMost(height * 0.3f)
            val w = (width - gap * (power.size - 1)) / power.size
            val top = height - h
            power.forEachIndexed { k, i ->
                val l = k * (w + gap)
                out[i] = RectF(l + dp / 2, top + dp / 2, l + w - dp / 2, height - dp / 2)
            }
            gridH = top - 2 * gap - gridTop
        }

        val main = shownMain()
        val m = main.size
        if (m > 0) {
            val minH = 56 * dp
            // Start from a comfortable grid; add columns until every button fits on screen.
            var cols = if (width > height) 5 else 3
            while (cols < m && ((m + cols - 1) / cols) * (minH + gap) - gap > gridH) cols++
            val rows = (m + cols - 1) / cols
            val cw = (width - gap * (cols - 1)) / cols
            // Fill the height, but keep buttons button-sized when there are only a few.
            val ch = ((gridH - gap * (rows - 1)) / rows).coerceAtMost(cw * 0.7f)
            main.forEachIndexed { k, i ->
                val l = (k % cols) * (cw + gap)
                val t = gridTop + (k / cols) * (ch + gap)
                out[i] = RectF(l + dp / 2, t + dp / 2, l + cw - dp / 2, t + ch - dp / 2)
            }
        }
    }

    private fun drawTabs(c: Canvas) {
        if (tabs.isEmpty()) return
        for ((i, r) in tabs.withIndex()) {
            val name = sections[i].name.uppercase()
            val open = i == current
            tabText.color = if (open) Theme.WHITE else Theme.TEXT_3
            tabText.typeface = if (open) Theme.medium else Theme.regular
            tabText.textSize = 12 * dp
            while (tabText.textSize > 8 * dp && tabText.measureText(name) > r.width() - 8 * dp) tabText.textSize -= dp / 2
            c.drawText(name, r.centerX(), r.centerY() + tabText.textSize * 0.36f, tabText)
        }
        val y = tabs.last().bottom
        c.drawLine(0f, y, width.toFloat(), y, tabLine)
    }

    private fun tabAt(x: Float, y: Float) = tabs.indexOfFirst { it.contains(x, y) }

    override fun onDraw(c: Canvas) {
        if (buttons.isEmpty()) {
            caption.textSize = 13 * dp
            caption.color = Theme.TEXT_3
            c.drawText("brak przycisków: połącz telefon z agentem", width / 2f, height / 2f, caption)
            return
        }
        drawTabs(c)
        val now = SystemClock.uptimeMillis()
        val radius = 12 * dp
        var nextTick = Long.MAX_VALUE
        for ((i, b) in buttons.withIndex()) {
            val r = cells.getOrNull(i) ?: continue
            val asking = b.id == armed && now - armedAt < CONFIRM_MS
            val inverted = i == pressed || asking
            if (inverted) c.drawRoundRect(r, radius, radius, fill) else c.drawRoundRect(r, radius, radius, outline)
            if ((flashUntil[b.id] ?: 0) > now) {
                flash.pathEffect = if (flashOk[b.id] == true) null else dashed
                c.drawRoundRect(r, radius, radius, flash)
            }
            when {
                asking -> drawConfirm(c, labelOf(b), r)
                b.kind == ActionKind.Power -> drawPower(c, labelOf(b), r, inverted)
                else -> {
                    val st = states[b.id]
                    val lit = st?.active == true && !inverted
                    if (lit) c.drawRoundRect(r, radius, radius, activeOutline)
                    label.color = if (inverted) Theme.BLACK else Theme.WHITE
                    caption.color = when {
                        inverted -> Theme.BLACK
                        lit -> Theme.WHITE
                        else -> Theme.TEXT_3
                    }
                    caption.textSize = (10 * dp).coerceAtMost(r.height() * 0.12f)
                    drawLabel(c, labelOf(b), r)
                    var text = st?.text ?: kindName(b.kind)
                    clocks[b.id]?.let { t ->
                        val ms = elapsed(t, now)
                        text = if (text.isEmpty()) clockText(ms) else "$text ${clockText(ms)}"
                        if (t.clock.running) nextTick = minOf(nextTick, 1000 - ms % 1000)
                    }
                    c.drawText(text, r.centerX(), r.bottom - r.height() * 0.12f, caption)
                }
            }
        }
        removeCallbacks(tick)
        if (nextTick != Long.MAX_VALUE) postDelayed(tick, nextTick + 5)
    }

    /**
     * One line if it fits, else two, split at the space that gives the narrower pair; shrink to
     * fit either way, and cut with "…" what still does not fit (long OBS source names).
     */
    private fun drawLabel(c: Canvas, text: String, r: RectF) {
        val maxW = r.width() - 20 * dp
        label.textSize = (18 * dp).coerceAtMost(r.height() * 0.22f)
        val cy = r.centerY() - r.height() * 0.04f
        if (label.measureText(text) <= maxW) {
            c.drawText(text, r.centerX(), cy + label.textSize / 3, label)
            return
        }
        val split = text.indices.filter { text[it] == ' ' }
            .minByOrNull { maxOf(label.measureText(text, 0, it), label.measureText(text, it + 1, text.length)) }
        if (split != null) {
            val a = text.substring(0, split)
            val b = text.substring(split + 1)
            while (label.textSize > 10 * dp && maxOf(label.measureText(a), label.measureText(b)) > maxW) label.textSize -= dp
            c.drawText(cut(a, maxW), r.centerX(), cy - label.textSize * 0.15f, label)
            c.drawText(cut(b, maxW), r.centerX(), cy + label.textSize * 0.95f, label)
        } else {
            while (label.textSize > 10 * dp && label.measureText(text) > maxW) label.textSize -= dp
            c.drawText(cut(text, maxW), r.centerX(), cy + label.textSize / 3, label)
        }
    }

    /** [text] as it is if it fits in [maxW] at the label's size, else its start and "…". */
    private fun cut(text: String, maxW: Float): String {
        if (label.measureText(text) <= maxW) return text
        val room = maxW - label.measureText("…")
        var n = text.length
        while (n > 1 && label.measureText(text, 0, n) > room) n--
        return text.substring(0, n).trimEnd() + "…"
    }

    /** Power row: grey rather than white, since these are rarely needed; two words may take two lines. */
    private fun drawPower(c: Canvas, text: String, r: RectF, inverted: Boolean) {
        label.color = if (inverted) Theme.BLACK else Theme.TEXT_2
        label.textSize = (15 * dp).coerceAtMost(r.height() * 0.34f)
        val maxW = r.width() - 16 * dp
        val split = text.indexOf(' ')
        if (split > 0 && label.measureText(text) > maxW) {
            val lines = listOf(text.substring(0, split), text.substring(split + 1))
            label.textSize = (13 * dp).coerceAtMost(r.height() * 0.3f)
            for (line in lines) fitWidth(line, maxW)
            c.drawText(lines[0], r.centerX(), r.centerY() - label.textSize * 0.2f, label)
            c.drawText(lines[1], r.centerX(), r.centerY() + label.textSize * 0.95f, label)
            return
        }
        fitWidth(text, maxW)
        c.drawText(text, r.centerX(), r.centerY() + label.textSize * 0.36f, label)
    }

    /** Waiting for the confirming tap: "NA PEWNO?" over the label, black on white. */
    private fun drawConfirm(c: Canvas, text: String, r: RectF) {
        caption.color = Theme.BLACK
        caption.textSize = (11 * dp).coerceAtMost(r.height() * 0.22f)
        label.color = Theme.BLACK
        label.textSize = (16 * dp).coerceAtMost(r.height() * 0.3f)
        fitWidth(text, r.width() - 16 * dp)
        // Cap heights (~0.72 of the size) and a half-line between the two.
        val capC = caption.textSize * 0.72f
        val capL = label.textSize * 0.72f
        val space = label.textSize * 0.5f
        val y = r.centerY() - (capC + space + capL) / 2 + capC
        c.drawText("NA PEWNO?", r.centerX(), y, caption)
        c.drawText(text, r.centerX(), y + space + capL, label)
    }

    private fun fitWidth(text: String, maxW: Float) {
        while (label.textSize > 9 * dp && label.measureText(text) > maxW) label.textSize -= dp
    }

    private fun hit(x: Float, y: Float): Int = cells.indexOfFirst { it != null && it.contains(x, y) }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downTab = tabAt(e.x, e.y)
                pressed = if (downTab >= 0) -1 else hit(e.x, e.y)
                invalidate()
            }
            MotionEvent.ACTION_UP -> {
                if (downTab >= 0) {
                    if (tabAt(e.x, e.y) == downTab && downTab != current) {
                        current = downTab
                        armed = -1
                        performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                        layoutCells()
                        reportMediaTab()
                    }
                    downTab = -1
                    invalidate()
                    return true
                }
                val i = hit(e.x, e.y)
                if (i >= 0 && i == pressed) tap(buttons[i]) else armed = -1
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

    /**
     * A button marked `confirm` sends only on a second tap within 3 s, and not
     * sooner than 0.4 s after the first: a bouncing finger is not a decision.
     */
    private fun tap(b: ActionDesc) {
        val now = SystemClock.uptimeMillis()
        if (b.confirm) {
            val since = now - armedAt
            if (b.id != armed || since >= CONFIRM_MS) {
                armed = b.id
                armedAt = now
                performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                postInvalidateDelayed(CONFIRM_MS + 20)
                return
            }
            if (since < CONFIRM_MIN_MS) return
        }
        armed = -1
        performHapticFeedback(
            if (b.confirm) HapticFeedbackConstants.LONG_PRESS else HapticFeedbackConstants.VIRTUAL_KEY,
        )
        onPress(b.id)
    }

    private companion object {
        const val FLASH_MS = 700L
        const val CONFIRM_MS = 3_000L
        const val CONFIRM_MIN_MS = 400L

        /** In dp: the tab row's height and the space around a tab's name. */
        const val TAB_H = 36f
        const val TAB_PAD = 14f

        /** 0:07, 12:34, 1:02:03. */
        fun clockText(ms: Long): String {
            val s = ms / 1000
            return if (s >= 3600) {
                String.format(Locale.ROOT, "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60)
            } else {
                String.format(Locale.ROOT, "%d:%02d", s / 60, s % 60)
            }
        }

        fun kindName(k: ActionKind) = when (k) {
            ActionKind.Media -> "MULTIMEDIA"
            ActionKind.Volume -> "GŁOŚNOŚĆ"
            ActionKind.Hotkey -> "SKRÓT"
            ActionKind.Launch -> "URUCHOM"
            ActionKind.Power -> "ZASILANIE"
        }
    }
}
