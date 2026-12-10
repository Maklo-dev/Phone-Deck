package dev.maklo.phonedeck

import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Typeface
import android.graphics.drawable.ColorDrawable
import android.os.BatteryManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.text.TextUtils
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast

/**
 * Full-screen, monochrome dashboard for an always-on OLED phone.
 *
 * Layout: one thin top bar (tabs on the left, PC and phone status on the
 * right) over one page. OLED care: pure black, system bars hidden, everything
 * greyscale, the content shifts a few pixels every minute, and the screen dims
 * after a while without touch (the first touch only wakes it).
 * All agent data is applied on the UI thread.
 */
class MainActivity : Activity(), AgentClient.Listener {

    private lateinit var shell: LinearLayout
    private lateinit var connection: TextView
    private lateinit var phoneBattery: TextView
    private lateinit var listInfo: TextView
    private lateinit var values: TextView
    private lateinit var list: ScrollView
    private lateinit var charts: ChartView
    private lateinit var deck: DeckView
    private lateinit var nowPlaying: NowPlayingView
    private lateinit var mixer: MixerView
    private lateinit var notifications: NotificationsView
    private lateinit var pages: List<View>
    private val tabs = ArrayList<TextView>()
    private val ui = Handler(Looper.getMainLooper())

    private val client = AgentClient(INTERVAL_MS, this)

    @Volatile private var battery: PhoneBattery? = null
    private val batteryReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = onBattery(readBattery(intent))
    }

    // UI thread only.
    private var host = ""
    private var connected = false
    private var lastStatus = ""
    private var metrics: List<MetricDesc> = emptyList()
    private var raw = LongArray(0)
    private val indexByKey = HashMap<String, Int>()
    private var historyKeys: Array<String> = emptyArray()
    private var historyValues = FloatArray(0)
    private var frames = 0L
    private var bytes = 0L
    private var lastFrameAt = 0L
    private var shiftStep = 0
    private var dimmed = false
    private var swallowGesture = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        // Pure black window and bars: the theme's #212121 would flash and light pixels.
        window.setBackgroundDrawable(ColorDrawable(Theme.BLACK))
        @Suppress("DEPRECATION")
        window.statusBarColor = Theme.BLACK
        @Suppress("DEPRECATION")
        window.navigationBarColor = Theme.BLACK
        val dp = resources.displayMetrics.density

        connection = barText(Theme.TEXT_3)
        phoneBattery = barText(Theme.TEXT_3)
        val topBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            for ((i, name) in TAB_NAMES.withIndex()) {
                val tab = TextView(this@MainActivity).apply {
                    text = name
                    textSize = 14f
                    letterSpacing = 0.04f
                    setPadding((14 * dp).toInt(), 0, (14 * dp).toInt(), 0)
                    gravity = Gravity.CENTER_VERTICAL
                    setOnClickListener { showPage(i) }
                }
                tabs.add(tab)
                addView(tab, LinearLayout.LayoutParams(-2, -1))
            }
            addView(View(this@MainActivity), LinearLayout.LayoutParams(0, 1, 1f))
            addView(connection, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = (18 * dp).toInt() })
            addView(phoneBattery)
        }

        charts = ChartView(this).apply {
            latest = ::latest
            setOnClickListener { cycleWindow() }
        }
        deck = DeckView(this).apply { onPress = { id -> client.send(Proto.invoke(id)) } }
        nowPlaying = NowPlayingView(this)
        val deckPage = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(nowPlaying, LinearLayout.LayoutParams(-1, (88 * dp).toInt()).apply { bottomMargin = (10 * dp).toInt() })
            addView(deck, LinearLayout.LayoutParams(-1, 0, 1f))
        }
        mixer = MixerView(this).apply {
            onVolume = { pid, v -> client.send(Proto.setVolume(pid, v)) }
            onMute = { pid, m -> client.send(Proto.setMute(pid, m)) }
        }
        notifications = NotificationsView(this).apply {
            onDismiss = { id -> client.send(Proto.dismissNotification(id)) }
            onAction = { id, index -> client.send(Proto.notificationAction(id, index)) }
            onClearAll = { client.send(Proto.clearNotifications()) }
            onCount = { n -> tabs.getOrNull(PAGE_NOTIFICATIONS)?.text = if (n > 0) "Powiadomienia $n" else "Powiadomienia" }
            onNew = { wake() }
        }
        listInfo = TextView(this).apply {
            textSize = 12f
            setTextColor(Theme.TEXT_3)
            typeface = Typeface.MONOSPACE
            setPadding(0, 0, 0, (12 * dp).toInt())
        }
        values = TextView(this).apply {
            textSize = 14f
            setTextColor(Theme.TEXT_2)
            typeface = Typeface.MONOSPACE
        }
        list = ScrollView(this).apply {
            addView(LinearLayout(this@MainActivity).apply {
                orientation = LinearLayout.VERTICAL
                addView(listInfo)
                addView(values)
            })
        }
        pages = listOf(charts, deckPage, mixer, notifications, list)
        val content = FrameLayout(this).apply { pages.forEach { addView(it, FrameLayout.LayoutParams(-1, -1)) } }

        shell = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(topBar, LinearLayout.LayoutParams(-1, (40 * dp).toInt()))
            addView(content, LinearLayout.LayoutParams(-1, 0, 1f).apply { topMargin = (6 * dp).toInt() })
        }
        val margin = (SHIFT_DP + 8) * dp
        val root = FrameLayout(this).apply {
            setBackgroundColor(Theme.BLACK)
            // Everything greyscale, colour emoji from the PC included.
            setLayerType(View.LAYER_TYPE_HARDWARE, Theme.grayscale)
            addView(shell, FrameLayout.LayoutParams(-1, -1).apply {
                setMargins(margin.toInt(), ((SHIFT_DP + 2) * dp).toInt(), margin.toInt(), margin.toInt())
            })
            // Full screen: keep content out of the camera cutout only.
            setOnApplyWindowInsetsListener { v, insets ->
                if (Build.VERSION.SDK_INT >= 28) {
                    val c = insets.displayCutout
                    // Same inset on both sides, so the layout stays centred around the camera hole.
                    val side = maxOf(c?.safeInsetLeft ?: 0, c?.safeInsetRight ?: 0)
                    v.setPadding(side, c?.safeInsetTop ?: 0, side, c?.safeInsetBottom ?: 0)
                }
                insets
            }
        }
        setContentView(root)
        showPage(0)
        setConnection("łączenie…", false)
    }

    private fun barText(color: Int) = TextView(this).apply {
        textSize = 13f
        setTextColor(color)
        maxLines = 1
        ellipsize = TextUtils.TruncateAt.END
    }

    override fun onStart() {
        super.onStart()
        client.start()
        // Sticky broadcast: delivers the current state at once, then every change.
        registerReceiver(batteryReceiver, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        if (mixer.visibility == View.VISIBLE) pollMixer.run()
        ui.postDelayed(pixelShift, SHIFT_EVERY_MS)
        wake()
    }

    override fun onStop() {
        ui.removeCallbacks(pollMixer)
        ui.removeCallbacks(pixelShift)
        ui.removeCallbacks(dimRunnable)
        unregisterReceiver(batteryReceiver)
        client.stop()
        super.onStop()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) hideSystemBars()
    }

    /** Status and navigation bars are static bright pixels: hide them, swipe from an edge shows them. */
    @Suppress("DEPRECATION")
    private fun hideSystemBars() {
        if (Build.VERSION.SDK_INT >= 30) {
            window.insetsController?.apply {
                hide(WindowInsets.Type.systemBars())
                systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            }
        } else {
            window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or
                View.SYSTEM_UI_FLAG_FULLSCREEN or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
                View.SYSTEM_UI_FLAG_LAYOUT_STABLE or View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or
                View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
        }
    }

    // ---- OLED care: pixel shift and dimming ----

    /** Moves all content by a few pixels once a minute so no pixel shows the same thing forever. */
    private val pixelShift = object : Runnable {
        override fun run() {
            val dp = resources.displayMetrics.density
            val (x, y) = SHIFT_PATTERN[shiftStep++ % SHIFT_PATTERN.size]
            shell.translationX = x * SHIFT_DP / 2 * dp
            shell.translationY = y * SHIFT_DP / 2 * dp
            ui.postDelayed(this, SHIFT_EVERY_MS)
        }
    }

    private val dimRunnable = Runnable { setDimmed(true) }

    private fun wake() {
        setDimmed(false)
        ui.removeCallbacks(dimRunnable)
        ui.postDelayed(dimRunnable, DIM_AFTER_MS)
    }

    private fun setDimmed(dim: Boolean) {
        if (dim == dimmed) return
        dimmed = dim
        window.attributes = window.attributes.apply {
            screenBrightness = if (dim) DIM_BRIGHTNESS else WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
        }
    }

    /** While dimmed, the first touch only wakes the screen; it never presses anything. */
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        if (ev.actionMasked == MotionEvent.ACTION_DOWN) {
            swallowGesture = dimmed
            wake()
        }
        if (swallowGesture) return true
        return super.dispatchTouchEvent(ev)
    }

    // ---- pages ----

    private fun showPage(index: Int) {
        for ((i, p) in pages.withIndex()) p.visibility = if (i == index) View.VISIBLE else View.GONE
        for ((i, t) in tabs.withIndex()) {
            t.setTextColor(if (i == index) Theme.WHITE else Theme.TEXT_3)
            t.typeface = if (i == index) Theme.medium else Theme.regular
        }
        if (list.visibility == View.VISIBLE) renderList()
        if (notifications.visibility == View.VISIBLE) notifications.refreshAges()
        ui.removeCallbacks(pollMixer)
        if (mixer.visibility == View.VISIBLE) pollMixer.run()
    }

    /** The PC reads its mixer only while this page is open: ask every 2 s, stop when it is hidden. */
    private val pollMixer = object : Runnable {
        override fun run() {
            client.send(Proto.getAudio())
            ui.postDelayed(this, 2_000)
        }
    }

    private fun setConnection(text: String, ok: Boolean) {
        connected = ok
        connection.text = if (ok) "●  $text" else "○  $text"
        connection.setTextColor(if (ok) Theme.TEXT_2 else Theme.TEXT_3)
    }

    /** Latest real value (raw / scale) by metric key; phone.* keys come from the phone itself. */
    private fun latest(key: String): Float? {
        indexByKey[key]?.let { return raw[it].toFloat() / metrics[it].scale }
        val b = battery ?: return null
        return when (key) {
            "phone.battery" -> b.level.toFloat()
            "phone.temp" -> b.tempC10 / 10f
            else -> null
        }
    }

    // ---- agent callbacks (client thread) -> UI thread ----

    override fun onStatus(text: String) {
        runOnUiThread {
            lastStatus = text
            when {
                text.startsWith("połączono") -> setConnection(host.ifEmpty { "PC" }, true)
                text.startsWith("łączenie") -> if (!connected) setConnection("łączenie…", false)
                text.startsWith("niezgodna") -> setConnection("zaktualizuj agenta lub apkę", false)
                else -> setConnection("brak połączenia", false)
            }
        }
    }

    override fun onHello(hello: ServerMsg.Hello) {
        battery?.let { client.send(Proto.battery(it)) } // the agent starts every session without it
        runOnUiThread {
            applyHello(hello)
            setConnection(host.ifEmpty { "PC" }, true)
        }
    }

    override fun onFrame(frame: ServerMsg.Frame, wireBytes: Int) {
        runOnUiThread { applyFrame(frame, wireBytes) }
    }

    override fun onActions(actions: List<ActionDesc>) {
        runOnUiThread { deck.setButtons(actions) }
    }

    override fun onActionDone(done: ServerMsg.ActionDone) {
        runOnUiThread {
            deck.showResult(done.id, done.ok)
            if (!done.ok) Toast.makeText(this, done.error, Toast.LENGTH_LONG).show()
        }
    }

    override fun onMedia(info: MediaInfo?) {
        runOnUiThread { nowPlaying.set(info) }
    }

    override fun onAudio(state: AudioState) {
        runOnUiThread { mixer.set(state) }
    }

    override fun onNotifications(state: NotificationsState) {
        runOnUiThread { notifications.set(state) }
    }

    override fun onNotificationActionDone(done: ServerMsg.NotificationActionDone) {
        runOnUiThread { notifications.showResult(done.ok, done.message) }
    }

    private fun applyHello(hello: ServerMsg.Hello) {
        host = hello.host
        metrics = hello.metrics
        raw = LongArray(hello.metrics.size)
        indexByKey.clear()
        hello.metrics.forEachIndexed { i, m -> indexByKey[m.key] = i }
        historyKeys = Array(metrics.size + PHONE_KEYS.size) { i ->
            if (i < metrics.size) metrics[i].key else PHONE_KEYS[i - metrics.size]
        }
        historyValues = FloatArray(historyKeys.size)
        frames = 0
        bytes = 0
        lastFrameAt = 0
    }

    private fun applyFrame(frame: ServerMsg.Frame, wireBytes: Int) {
        for (i in frame.ids.indices) {
            val id = frame.ids[i]
            if (id in raw.indices) raw[id] = frame.values[i]
        }
        val now = SystemClock.elapsedRealtime()
        for (i in metrics.indices) historyValues[i] = raw[i].toFloat() / metrics[i].scale
        for ((k, key) in PHONE_KEYS.withIndex()) historyValues[metrics.size + k] = latest(key) ?: Float.NaN
        History.push(now, historyKeys, historyValues)

        val gap = if (lastFrameAt == 0L) 0 else now - lastFrameAt
        lastFrameAt = now
        frames++
        bytes += wireBytes
        if (list.visibility == View.VISIBLE) renderList(gap) else if (charts.visibility == View.VISIBLE) charts.invalidate()
    }

    // ---- phone battery (UI thread: receiver runs on the main looper) ----

    private fun onBattery(b: PhoneBattery) {
        battery = b
        client.send(Proto.battery(b))
        val arrow = when (b.status) {
            BatteryManager.BATTERY_STATUS_CHARGING -> " ↑"
            BatteryManager.BATTERY_STATUS_NOT_CHARGING -> if (b.plugged != 0) " =" else ""
            else -> ""
        }
        val hot = b.tempC10 >= 400 // heat wears a battery out fastest
        val high = b.status == BatteryManager.BATTERY_STATUS_CHARGING && b.level >= 80
        phoneBattery.text = "%d%%%s   %.0f°%s".format(b.level, arrow, b.tempC10 / 10.0, if (hot) " !" else "")
        // Monochrome: attention means brighter, not red.
        phoneBattery.setTextColor(if (hot || high) Theme.WHITE else Theme.TEXT_3)
    }

    private fun readBattery(i: Intent): PhoneBattery {
        val level = i.getIntExtra(BatteryManager.EXTRA_LEVEL, 0)
        val scale = i.getIntExtra(BatteryManager.EXTRA_SCALE, 100).coerceAtLeast(1)
        val bm = getSystemService(Context.BATTERY_SERVICE) as BatteryManager
        val currentUa = bm.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW)
        return PhoneBattery(
            level = level * 100 / scale,
            status = i.getIntExtra(BatteryManager.EXTRA_STATUS, BatteryManager.BATTERY_STATUS_UNKNOWN),
            plugged = i.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0),
            tempC10 = i.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0),
            voltageMv = i.getIntExtra(BatteryManager.EXTRA_VOLTAGE, 0),
            currentMa = if (currentUa == Int.MIN_VALUE) 0 else currentUa / 1000,
        )
    }

    private fun statusText(b: PhoneBattery) = when (b.status) {
        BatteryManager.BATTERY_STATUS_CHARGING -> "ładuje"
        BatteryManager.BATTERY_STATUS_DISCHARGING -> "rozładowuje"
        BatteryManager.BATTERY_STATUS_NOT_CHARGING -> if (b.plugged != 0) "ładowanie wstrzymane" else "nie ładuje"
        BatteryManager.BATTERY_STATUS_FULL -> "pełna"
        else -> "?"
    }

    // ---- text list (diagnostics) ----

    private fun renderList(gap: Long = 0) {
        val b = battery
        listInfo.text = buildString {
            append("PC: ").append(host.ifEmpty { "–" }).append(" | ").append(metrics.size).append(" metryk co ")
                .append(INTERVAL_MS).append(" ms | ramek ").append(frames)
            if (frames > 0) append(", śr. ").append(bytes / frames).append(" B, odstęp ").append(gap).append(" ms")
            append('\n').append("łącze: ").append(lastStatus)
            if (b != null) {
                append('\n').append("telefon: %d%% | %.1f °C | %s | %.2f V | %d mA".format(
                    b.level, b.tempC10 / 10.0, statusText(b), b.voltageMv / 1000.0, b.currentMa,
                ))
            }
        }
        values.text = render()
    }

    private fun render(): String {
        val sb = StringBuilder()
        val cores = ArrayList<String>()
        for ((i, m) in metrics.withIndex()) {
            val v = format(raw[i], m.scale)
            if (m.key.startsWith("cpu.core")) {
                cores.add(v)
                continue
            }
            sb.append(m.key.padEnd(14)).append(v).append(m.unit.suffix).append('\n')
        }
        if (cores.isNotEmpty()) {
            sb.append("\nrdzenie CPU (%):\n")
            cores.chunked(6).forEachIndexed { row, chunk ->
                sb.append("%2d-%-2d ".format(row * 6, row * 6 + chunk.size - 1))
                chunk.forEach { sb.append(it.padStart(6)) }
                sb.append('\n')
            }
        }
        return sb.toString()
    }

    private fun format(raw: Long, scale: Int): String =
        if (scale <= 1) raw.toString() else "%.1f".format(raw.toDouble() / scale)

    private companion object {
        const val INTERVAL_MS = 500
        const val PAGE_NOTIFICATIONS = 3
        val TAB_NAMES = listOf("Wykresy", "Deck", "Głośność", "Powiadomienia", "Lista")
        val PHONE_KEYS = arrayOf("phone.battery", "phone.temp")

        /** Maximum content shift; the layout keeps this much margin so nothing gets clipped. */
        const val SHIFT_DP = 4f
        const val SHIFT_EVERY_MS = 60_000L
        val SHIFT_PATTERN = listOf(0 to 0, 1 to 0, 1 to 1, 0 to 1, -1 to 1, -1 to 0, -1 to -1, 0 to -1, 1 to -1)

        const val DIM_AFTER_MS = 120_000L
        const val DIM_BRIGHTNESS = 0.02f
    }
}
