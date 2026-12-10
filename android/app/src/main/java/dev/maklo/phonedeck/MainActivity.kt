package dev.maklo.phonedeck

import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Color
import android.graphics.Typeface
import android.os.BatteryManager
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast

/**
 * Header (connection, phone battery, wire stats), tabs, and one page: chart
 * tiles (tap to change the time window), deck buttons, or the plain text list.
 * All agent data is applied on the UI thread.
 */
class MainActivity : Activity(), AgentClient.Listener {

    private lateinit var status: TextView
    private lateinit var batteryView: TextView
    private lateinit var stats: TextView
    private lateinit var values: TextView
    private lateinit var list: ScrollView
    private lateinit var charts: ChartView
    private lateinit var deck: DeckView
    private lateinit var nowPlaying: NowPlayingView
    private lateinit var mixer: MixerView
    private lateinit var notifications: NotificationsView
    private lateinit var pages: List<View>
    private val ui = Handler(Looper.getMainLooper())
    private val tabs = ArrayList<TextView>()

    private val client = AgentClient(INTERVAL_MS, this)

    @Volatile private var battery: PhoneBattery? = null
    private val batteryReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = onBattery(readBattery(intent))
    }

    // UI thread only.
    private var host = ""
    private var metrics: List<MetricDesc> = emptyList()
    private var raw = LongArray(0)
    private val indexByKey = HashMap<String, Int>()
    private var historyKeys: Array<String> = emptyArray()
    private var historyValues = FloatArray(0)
    private var frames = 0L
    private var bytes = 0L
    private var lastFrameAt = 0L

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)

        fun text(size: Float, color: Int) = TextView(this).apply {
            textSize = size
            setTextColor(color)
            typeface = Typeface.MONOSPACE
            setPadding(0, 0, 0, 6)
        }
        status = text(13f, Color.YELLOW)
        batteryView = text(13f, Color.GREEN)
        stats = text(11f, Color.GRAY)
        values = text(14f, Color.WHITE)

        val header = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(status)
            addView(batteryView)
            addView(stats)
        }
        charts = ChartView(this).apply {
            latest = ::latest
            setOnClickListener { cycleWindow() }
        }
        deck = DeckView(this).apply {
            onPress = { id -> client.send(Proto.invoke(id)) }
        }
        nowPlaying = NowPlayingView(this)
        val deckPage = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            val dp = resources.displayMetrics.density
            addView(nowPlaying, LinearLayout.LayoutParams(-1, (108 * dp).toInt()).apply { bottomMargin = (8 * dp).toInt() })
            addView(deck, LinearLayout.LayoutParams(-1, 0, 1f))
        }
        mixer = MixerView(this).apply {
            onVolume = { pid, v -> client.send(Proto.setVolume(pid, v)) }
            onMute = { pid, m -> client.send(Proto.setMute(pid, m)) }
        }
        notifications = NotificationsView(this).apply {
            onDismiss = { id -> client.send(Proto.dismissNotification(id)) }
            onCount = { n -> tabs.getOrNull(PAGE_NOTIFICATIONS)?.text = if (n > 0) "Powiadomienia ($n)" else "Powiadomienia" }
        }
        list = ScrollView(this).apply { addView(values) }
        pages = listOf(charts, deckPage, mixer, notifications, list)
        val content = FrameLayout(this).apply {
            pages.forEach { addView(it, FrameLayout.LayoutParams(-1, -1)) }
        }
        val tabBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, 4, 0, 12)
            for ((i, name) in listOf("Wykresy", "Deck", "Głośność", "Powiadomienia", "Lista").withIndex()) {
                val tab = TextView(this@MainActivity).apply {
                    text = name
                    textSize = 15f
                    setPadding(36, 14, 36, 14)
                    setOnClickListener { showPage(i) }
                }
                tabs.add(tab)
                addView(tab)
            }
        }
        setContentView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.BLACK)
            setPadding(24, 16, 24, 24)
            // Android 15+ draws apps edge-to-edge: keep content clear of the status/nav bars.
            fitsSystemWindows = true
            addView(header)
            addView(tabBar)
            addView(content, LinearLayout.LayoutParams(-1, 0, 1f))
        })
        showPage(0)
    }

    override fun onStart() {
        super.onStart()
        client.start()
        // Sticky broadcast: delivers the current state at once, then every change.
        registerReceiver(batteryReceiver, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        if (mixer.visibility == View.VISIBLE) pollMixer.run()
    }

    override fun onStop() {
        ui.removeCallbacks(pollMixer)
        unregisterReceiver(batteryReceiver)
        client.stop()
        super.onStop()
    }

    private fun showPage(index: Int) {
        for ((i, p) in pages.withIndex()) p.visibility = if (i == index) View.VISIBLE else View.GONE
        for ((i, t) in tabs.withIndex()) {
            t.setTextColor(if (i == index) Color.WHITE else Color.GRAY)
            t.setBackgroundColor(if (i == index) 0xFF2A2A2A.toInt() else Color.TRANSPARENT)
        }
        if (list.visibility == View.VISIBLE) values.text = render()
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
        runOnUiThread { status.text = text }
    }

    override fun onHello(hello: ServerMsg.Hello) {
        battery?.let { client.send(Proto.battery(it)) } // the agent starts every session without it
        runOnUiThread { applyHello(hello) }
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
        stats.text = "PC: $host | ${metrics.size} metryk co $INTERVAL_MS ms | ramek $frames, " +
            "śr. ${bytes / frames} B, odstęp $gap ms"

        if (list.visibility == View.VISIBLE) values.text = render() else charts.invalidate()
    }

    // ---- phone battery (UI thread: receiver runs on the main looper) ----

    private fun onBattery(b: PhoneBattery) {
        battery = b
        client.send(Proto.battery(b))
        val color = when {
            b.tempC10 >= 400 -> Color.RED // heat is what wears a battery out fastest
            b.status == BatteryManager.BATTERY_STATUS_CHARGING && b.level >= 80 -> Color.YELLOW
            else -> Color.GREEN
        }
        batteryView.setTextColor(color)
        batteryView.text = "telefon: %d%% | %.1f °C | %s%s | %.2f V | %d mA".format(
            b.level,
            b.tempC10 / 10.0,
            statusText(b),
            pluggedText(b.plugged),
            b.voltageMv / 1000.0,
            b.currentMa,
        )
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

    private fun pluggedText(p: Int) = when {
        p and BatteryManager.BATTERY_PLUGGED_USB != 0 -> " (USB)"
        p and BatteryManager.BATTERY_PLUGGED_AC != 0 -> " (ładowarka)"
        p and BatteryManager.BATTERY_PLUGGED_WIRELESS != 0 -> " (bezprzewodowo)"
        else -> ""
    }

    // ---- text list ----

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
        val PHONE_KEYS = arrayOf("phone.battery", "phone.temp")
    }
}
