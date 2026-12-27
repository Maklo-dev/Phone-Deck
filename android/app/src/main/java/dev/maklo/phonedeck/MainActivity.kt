package dev.maklo.phonedeck

import android.app.Activity
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.SharedPreferences
import android.content.pm.ApplicationInfo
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
import android.widget.PopupMenu
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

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

    /** Shown over the charts until this phone has met an agent for the first time. */
    private lateinit var firstSteps: TextView
    private lateinit var deck: DeckView
    private lateinit var nowPlaying: NowPlayingView
    private lateinit var mixer: MixerView
    private lateinit var notifications: NotificationsView
    private lateinit var pages: List<View>
    private val tabs = ArrayList<TextView>()
    private lateinit var topBar: TopBar
    private lateinit var windowBar: LinearLayout
    private val windowTabs = ArrayList<TextView>()
    private var store: HistoryStore? = null
    private var storeError: String? = null
    private lateinit var prefs: SharedPreferences

    /** For each persisted chart key: its index in [historyKeys], or -1 if the PC lacks it. */
    private var persistIndex = IntArray(0)
    private val persistValues = FloatArray(Tiles.CHART_KEYS.size)

    // ---- PC off: only a power button (Wake-on-LAN). UI thread only. ----
    private lateinit var powerView: PowerView

    /** Where to send Wake-on-LAN: learned from the agent, kept across restarts. */
    private var wakeTarget: WakeTarget? = null

    /** The agent reported that the PC has no adapter that could wake it. */
    private var wakeNoAdapter = false

    /** Android's USB state: false once the PC's USB port goes quiet (PC off or asleep). */
    private var usbHost = true
    private var usbGoneAt = 0L
    private var pcOff = false
    private var wakeSentAt = 0L
    private var wakeNote = ""

    /** Debug builds only: `--ez demo_pc_off true` shows the button with the PC on, for testing. */
    private var demoPcOff = false

    private val usbReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val host = intent.getBooleanExtra("connected", false)
            val now = SystemClock.elapsedRealtime()
            if (host) {
                usbGoneAt = 0L
            } else if (usbGoneAt == 0L) {
                // The state at registration is not a flap: started with the PC off, go straight to the button.
                usbGoneAt = if (isInitialStickyBroadcast) now - PC_OFF_AFTER_MS else now
            }
            usbHost = host
            ui.removeCallbacks(pcOffCheck)
            if (!host) ui.postDelayed(pcOffCheck, PC_OFF_AFTER_MS)
            updatePcOff()
        }
    }
    private val pcOffCheck = Runnable { updatePcOff() }
    private val waitTick = Runnable { if (pcOff) showPowerStatus() }
    private val ui = Handler(Looper.getMainLooper())

    private val client = AgentClient(INTERVAL_MS, this) { nonce -> Pairing.proof(applicationContext, nonce) }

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
        topBar = TopBar().apply {
            for ((i, name) in TAB_NAMES.withIndex()) {
                val tab = TextView(this@MainActivity).apply {
                    text = name
                    letterSpacing = 0.04f
                    gravity = Gravity.CENTER_VERTICAL
                    setOnClickListener { showPage(i) }
                }
                tabs.add(tab)
                tabRow.addView(tab, LinearLayout.LayoutParams(-2, -1))
            }
            // Chart window selector, shown on the charts page only.
            windowBar = LinearLayout(this@MainActivity).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                for ((i, label) in ChartView.WINDOW_LABELS.withIndex()) {
                    val w = TextView(this@MainActivity).apply {
                        text = label
                        textSize = 13f
                        gravity = Gravity.CENTER
                        setPadding((6 * dp).toInt(), 0, (6 * dp).toInt(), 0)
                        setOnClickListener { v -> if (topBar.compact) showWindowMenu(v) else charts.windowIndex = i }
                    }
                    windowTabs.add(w)
                    addView(w, LinearLayout.LayoutParams(-2, -1))
                }
            }
            statusRow.addView(windowBar, LinearLayout.LayoutParams(-2, -1).apply { marginEnd = (14 * dp).toInt() })
            statusRow.addView(connection, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = (14 * dp).toInt() })
            statusRow.addView(phoneBattery)
        }

        // Long-term history on the phone: memory-mapped, opened once per process. Without
        // it (storage full or broken) the app still works, with the last 20 minutes only.
        val debug = (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0
        // Debug builds: `--ez demo true` keeps the made-up data of scripts/demo_agent.py
        // out of the real history and settings.
        val demo = debug && intent.getBooleanExtra("demo", false)
        store = HistoryStore.instance ?: try {
            val dir = if (demo) File(filesDir, "demo").apply { mkdirs() } else filesDir
            HistoryStore(dir, Tiles.CHART_KEYS).also { HistoryStore.instance = it }
        } catch (e: Exception) {
            storeError = e.message ?: e.javaClass.simpleName
            null
        }
        prefs = getSharedPreferences(if (demo) "demo" else "ui", MODE_PRIVATE)
        wakeTarget = Wake.load(prefs)
        demoPcOff = debug && intent.getBooleanExtra("demo_pc_off", false)
        powerView = PowerView(this).apply {
            visibility = View.GONE
            onPress = ::sendWake
        }
        charts = ChartView(this).apply {
            latest = ::latest
            store = this@MainActivity.store
            windowIndex = prefs.getInt(PREF_WINDOW, 1)
            onWindowChanged = { i ->
                styleWindows(i)
                prefs.edit().putInt(PREF_WINDOW, i).apply()
            }
            // The user's tiles and their order (hold a finger on the charts to edit).
            order = prefs.getString(PREF_TILES, null)?.split(',') ?: Tiles.DEFAULT_ORDER
            onOrderChanged = { prefs.edit().putString(PREF_TILES, it.joinToString(",")).apply() }
            setOnClickListener { cycleWindow() }
        }
        styleWindows(charts.windowIndex)
        firstSteps = TextView(this).apply {
            text = FIRST_STEPS
            textSize = 15f
            setTextColor(Theme.TEXT_2)
            setLineSpacing(0f, 1.35f)
            gravity = Gravity.CENTER_VERTICAL
            setPadding((12 * dp).toInt(), 0, (12 * dp).toInt(), 0)
            setBackgroundColor(Theme.BLACK)
            isClickable = true // nothing to press under it yet
            visibility = if (prefs.getBoolean(PREF_MET, false) || wakeTarget != null) View.GONE else View.VISIBLE
        }
        val chartsPage = FrameLayout(this).apply {
            addView(charts, FrameLayout.LayoutParams(-1, -1))
            addView(firstSteps, FrameLayout.LayoutParams(-1, -1))
        }
        nowPlaying = NowPlayingView(this)
        deck = DeckView(this).apply {
            onPress = { id -> client.send(Proto.invoke(id)) }
            // App tabs without media buttons (OBS, DaVinci...) get the card's room for their buttons.
            onMediaTab = { media -> nowPlaying.visibility = if (media) View.VISIBLE else View.GONE }
        }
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
        pages = listOf(chartsPage, deckPage, mixer, notifications, list)
        val content = FrameLayout(this).apply { pages.forEach { addView(it, FrameLayout.LayoutParams(-1, -1)) } }

        shell = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(topBar, LinearLayout.LayoutParams(-1, -2))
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
            addView(powerView, FrameLayout.LayoutParams(-1, -1).apply {
                setMargins(margin.toInt(), margin.toInt(), margin.toInt(), margin.toInt())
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
        // Sticky broadcasts: deliver the current state at once, then every change.
        registerReceiver(batteryReceiver, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        val usb = IntentFilter(USB_STATE)
        if (Build.VERSION.SDK_INT >= 33) registerReceiver(usbReceiver, usb, Context.RECEIVER_NOT_EXPORTED)
        else registerReceiver(usbReceiver, usb)
        if (pcOff) showPowerStatus() // restarts the countdown stopped in onStop
        if (mixer.visibility == View.VISIBLE) pollMixer.run()
        ui.postDelayed(pixelShift, SHIFT_EVERY_MS)
        wake()
    }

    override fun onStop() {
        ui.removeCallbacks(pollMixer)
        ui.removeCallbacks(pixelShift)
        ui.removeCallbacks(dimRunnable)
        ui.removeCallbacks(pcOffCheck)
        ui.removeCallbacks(waitTick)
        unregisterReceiver(batteryReceiver)
        unregisterReceiver(usbReceiver)
        client.stop()
        store?.flush() // the buckets in progress, before the app may be killed in the background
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
            for (v in arrayOf(shell, powerView)) {
                v.translationX = x * SHIFT_DP / 2 * dp
                v.translationY = y * SHIFT_DP / 2 * dp
            }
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

    /** Back closes the chart editor first. (No predictive back here, so Back still arrives this way.) */
    @Suppress("OVERRIDE_DEPRECATION")
    override fun onBackPressed() {
        if (charts.editing) charts.endEdit() else super.onBackPressed()
    }

    private fun showPage(index: Int) {
        if (index != 0) charts.endEdit() // leaving the charts closes their editor
        for ((i, p) in pages.withIndex()) p.visibility = if (i == index) View.VISIBLE else View.GONE
        for ((i, t) in tabs.withIndex()) {
            t.setTextColor(if (i == index) Theme.WHITE else Theme.TEXT_3)
            t.typeface = if (i == index) Theme.medium else Theme.regular
        }
        windowBar.visibility = if (index == 0) View.VISIBLE else View.GONE
        if (list.visibility == View.VISIBLE) renderList()
        if (notifications.visibility == View.VISIBLE) notifications.refreshAges()
        ui.removeCallbacks(pollMixer)
        if (mixer.visibility == View.VISIBLE) pollMixer.run()
    }

    private fun styleWindows(selected: Int) {
        val compact = topBar.compact
        for ((i, w) in windowTabs.withIndex()) {
            w.setTextColor(if (i == selected) Theme.WHITE else Theme.TEXT_3)
            w.typeface = if (i == selected) Theme.medium else Theme.regular
            w.visibility = if (compact && i != selected) View.GONE else View.VISIBLE
        }
    }

    private fun showWindowMenu(anchor: View) {
        PopupMenu(this, anchor).apply {
            for ((i, label) in ChartView.WINDOW_LABELS.withIndex()) menu.add(0, i, i, label)
            setOnMenuItemClickListener { item ->
                charts.windowIndex = item.itemId
                true
            }
            show()
        }
    }

    /**
     * Tabs on the left; the chart windows, the connection and the phone's battery on
     * the right. When the whole window selector does not fit next to them, it shows
     * only the chosen window, which opens a menu with all of them. When not even that
     * fits (a phone held upright), the bar takes two lines: the tabs, shrunk to the
     * width if they must, then the rest. Decided from natural widths, the selector's
     * included even while it is hidden, so the bar does not change between pages.
     */
    private inner class TopBar : LinearLayout(this@MainActivity) {
        val tabRow = LinearLayout(context).apply { gravity = Gravity.CENTER_VERTICAL }
        val statusRow = LinearLayout(context).apply { gravity = Gravity.CENTER_VERTICAL or Gravity.END }
        var compact = false
            private set
        private var twoLines = false
        private var tabScale = 0f
        private val rowHeight = (40 * resources.displayMetrics.density).toInt()

        init {
            addView(tabRow, LayoutParams(-2, rowHeight))
            addView(statusRow, LayoutParams(0, rowHeight, 1f))
        }

        override fun onMeasure(widthSpec: Int, heightSpec: Int) {
            val width = MeasureSpec.getSize(widthSpec) - paddingLeft - paddingRight
            val margin = (14 * resources.displayMetrics.density).toInt()
            scaleTabs(1f)
            val tabsWidth = tabs.sumOf { natural(it) }
            val status = natural(connection) + natural(phoneBattery) + 2 * margin
            val lines = tabsWidth + windowTabs.maxOf { natural(it) } + status > width
            val fold = (if (lines) 0 else tabsWidth) + windowTabs.sumOf { natural(it) } + status > width
            if (lines != twoLines) {
                twoLines = lines
                orientation = if (lines) VERTICAL else HORIZONTAL
                tabRow.layoutParams = LayoutParams(if (lines) -1 else -2, rowHeight)
                statusRow.layoutParams = if (lines) LayoutParams(-1, rowHeight) else LayoutParams(0, rowHeight, 1f)
            }
            if (lines && tabsWidth > width) scaleTabs(width.toFloat() / tabsWidth)
            if (fold != compact) {
                compact = fold
                styleWindows(charts.windowIndex)
            }
            super.onMeasure(widthSpec, heightSpec)
        }

        private fun natural(v: View): Int {
            val free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED)
            v.measure(free, free)
            return v.measuredWidth
        }

        private fun scaleTabs(scale: Float) {
            if (scale == tabScale) return
            tabScale = scale
            val pad = (11 * scale * resources.displayMetrics.density).toInt()
            for (t in tabs) {
                t.textSize = 14 * scale
                t.setPadding(pad, 0, pad, 0)
            }
        }
    }

    /** The PC reads its mixer only while this page is open: ask every 2 s, stop when it is hidden. */
    private val pollMixer = object : Runnable {
        override fun run() {
            client.send(Proto.getAudio())
            ui.postDelayed(this, 2_000)
        }
    }

    /** Connected: just a dot (the PC's name is on the Lista tab). Otherwise the reason, which matters then. */
    private fun setConnection(text: String, ok: Boolean) {
        connected = ok
        connection.text = if (ok) "●" else "○  $text"
        connection.contentDescription = text
        connection.setTextColor(if (ok) Theme.TEXT_2 else Theme.TEXT_3)
        if (ok) wakeSentAt = 0L
        updatePcOff()
    }

    // ---- PC off: one power button ----

    /**
     * The PC counts as off when the agent is unreachable and the USB port has
     * been quiet for a few seconds (shorter gaps are the PC re-detecting the
     * phone). Only with a wake target: without one the button could do nothing.
     */
    private fun updatePcOff() {
        val off = demoPcOff || (wakeTarget != null && !connected && usbGoneAt != 0L &&
            SystemClock.elapsedRealtime() - usbGoneAt >= PC_OFF_AFTER_MS)
        if (off == pcOff) return
        pcOff = off
        shell.visibility = if (off) View.INVISIBLE else View.VISIBLE
        powerView.visibility = if (off) View.VISIBLE else View.GONE
        if (off) showPowerStatus() else ui.removeCallbacks(waitTick)
        updateKeepScreenOn()
    }

    private fun showPowerStatus() {
        ui.removeCallbacks(waitTick)
        val sent = wakeSentAt
        if (sent == 0L) {
            powerView.status = "PC jest wyłączony"
            powerView.hint = ""
            return
        }
        val s = (SystemClock.elapsedRealtime() - sent) / 1000
        if (s * 1000 < WAKE_TIMEOUT_MS) {
            powerView.status = "Wysłano sygnał, czekam na PC… %d:%02d".format(s / 60, s % 60)
            powerView.hint = wakeNote
            ui.postDelayed(waitTick, 1000)
        } else {
            powerView.status = "PC się nie uruchomił"
            powerView.hint = wakeTarget?.let { Wake.hints(it) } ?: ""
        }
    }

    private fun sendWake() {
        val t = wakeTarget
        if (t == null) { // demo mode before the agent told us anything
            powerView.status = "Nie znam jeszcze karty sieciowej PC"
            return
        }
        powerView.status = "Wysyłam sygnał…"
        powerView.hint = ""
        val app = applicationContext
        Thread({
            val result = Wake.send(app, t)
            runOnUiThread { onWakeSent(result) }
        }, "wake-on-lan").start()
    }

    private fun onWakeSent(r: Wake.Result) {
        when (r) {
            is Wake.Result.Sent -> {
                wakeSentAt = SystemClock.elapsedRealtime()
                wakeNote = if (r.sameNetwork) "" else "Telefon jest w innej sieci Wi-Fi niż PC"
                showPowerStatus()
            }
            Wake.Result.NoWifi -> {
                powerView.status = "Włącz Wi-Fi w telefonie"
                powerView.hint = "Sygnał budzenia idzie przez Wi-Fi\nw tej samej sieci co PC"
            }
            is Wake.Result.Failed -> {
                powerView.status = "Nie udało się wysłać sygnału"
                powerView.hint = r.message
            }
        }
    }

    /** With the PC off and the phone on battery, let the screen sleep: a lit button would drain it. */
    private fun updateKeepScreenOn() {
        val keep = !pcOff || (battery?.plugged ?: 0) != 0
        if (keep) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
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
                text.startsWith("parowanie") -> setConnection("parowanie z PC…", false)
                else -> setConnection("brak połączenia", false)
            }
        }
    }

    override fun onHello(hello: ServerMsg.Hello) {
        battery?.let { client.send(Proto.battery(it)) } // the agent starts every session without it
        runOnUiThread {
            applyHello(hello)
            setConnection(host.ifEmpty { "PC" }, true)
            if (firstSteps.visibility == View.VISIBLE) {
                firstSteps.visibility = View.GONE
                prefs.edit().putBoolean(PREF_MET, true).apply()
            }
        }
    }

    override fun onFrame(frame: ServerMsg.Frame, wireBytes: Int) {
        runOnUiThread { applyFrame(frame, wireBytes) }
    }

    override fun onActions(actions: List<ActionDesc>) {
        runOnUiThread { deck.setButtons(actions) }
    }

    override fun onActionState(state: ServerMsg.ActionState) {
        runOnUiThread { deck.setState(state.id, state.active, state.state) }
    }

    override fun onSections(sections: List<SectionDesc>) {
        runOnUiThread { deck.setSections(sections) }
    }

    override fun onActiveSection(index: Int?) {
        // An app without a tab keeps the current one: a dialog or the taskbar must not flip it.
        if (index != null) runOnUiThread { deck.showSection(index) }
    }

    override fun onActionLabel(id: Int, label: String) {
        runOnUiThread { deck.setLabel(id, label) }
    }

    override fun onActionClock(id: Int, clock: Clock?) {
        // Taken now, on the network thread: the UI thread may run it a moment later.
        val at = SystemClock.uptimeMillis()
        runOnUiThread { deck.setClock(id, clock, at) }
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

    override fun onWake(target: WakeTarget?) {
        runOnUiThread {
            // None keeps what an earlier session found: the network may just be down right now.
            wakeNoAdapter = target == null
            if (target != null && target != wakeTarget) {
                wakeTarget = target
                Wake.save(prefs, target)
            }
        }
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
        persistIndex = IntArray(Tiles.CHART_KEYS.size) { historyKeys.indexOf(Tiles.CHART_KEYS[it]) }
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
        // Long-term: only the charted metrics, averaged into 10 s and 5 min buckets on disk.
        val st = store
        if (st != null) {
            for (i in persistIndex.indices) {
                val at = persistIndex[i]
                persistValues[i] = if (at >= 0) historyValues[at] else Float.NaN
            }
            st.record(System.currentTimeMillis(), persistValues)
        }

        val gap = if (lastFrameAt == 0L) 0 else now - lastFrameAt
        lastFrameAt = now
        frames++
        bytes += wireBytes
        if (list.visibility == View.VISIBLE) renderList(gap) else if (charts.isShown) charts.invalidate()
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
        phoneBattery.text = "%d%%%s  %.0f°%s".format(b.level, arrow, b.tempC10 / 10.0, if (hot) " !" else "")
        // Monochrome: attention means brighter, not red.
        phoneBattery.setTextColor(if (hot || high) Theme.WHITE else Theme.TEXT_3)
        updateKeepScreenOn()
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
            append('\n').append("historia na telefonie: ")
            val st = store
            if (st == null) {
                append("niedostępna")
                storeError?.let { append(" (").append(it).append(')') }
            } else {
                val time = SimpleDateFormat("dd.MM HH:mm", Locale.getDefault())
                for ((name, tier) in listOf("10 s" to st.fine, "5 min" to st.coarse)) {
                    val (rows, oldest) = tier.coverage()
                    append(name).append(" × ").append(rows)
                    if (rows > 0) append(" (od ").append(time.format(Date(oldest))).append(')')
                    append(" | ")
                }
                append("%.1f MB".format((st.fine.fileBytes() + st.coarse.fileBytes()) / 1_048_576.0))
            }
            append('\n').append("USB do PC: ").append(if (usbHost) "aktywne" else "brak (PC wyłączony?)")
            append('\n').append("budzenie PC: ").append(Wake.summary(this@MainActivity, wakeTarget, wakeNoAdapter))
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
        const val PREF_WINDOW = "chart_window"
        const val PREF_TILES = "chart_tiles"

        /** An agent has answered at least once: no first steps any more. */
        const val PREF_MET = "met_agent"
        const val FIRST_STEPS = "Pierwsze uruchomienie\n\n" +
            "1.  Na PC z Windows zainstaluj agenta:\n     maklo-dev.github.io/Phone-Deck\n" +
            "2.  W telefonie włącz debugowanie USB\n     (Opcje programisty)\n" +
            "3.  Podłącz telefon kablem do PC\n     i zezwól na debugowanie"

        /** `UsbManager.ACTION_USB_STATE` (hidden in the SDK, sticky, sent by the system). */
        const val USB_STATE = "android.hardware.usb.action.USB_STATE"

        /** USB quiet this long = PC off; re-detecting the phone takes well under a second. */
        const val PC_OFF_AFTER_MS = 3_000L

        /** After this long without the PC, say it did not start and what to check. */
        const val WAKE_TIMEOUT_MS = 120_000L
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
