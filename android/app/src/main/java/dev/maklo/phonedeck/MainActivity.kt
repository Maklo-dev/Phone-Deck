package dev.maklo.phonedeck

import android.app.Activity
import android.graphics.Color
import android.graphics.Typeface
import android.os.Bundle
import android.os.SystemClock
import android.view.WindowManager
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

/** Bare-bones screen: connection status, wire stats and every metric as text. */
class MainActivity : Activity(), AgentClient.Listener {

    private lateinit var status: TextView
    private lateinit var stats: TextView
    private lateinit var values: TextView

    private val client = AgentClient(INTERVAL_MS, this)

    // Touched only on the client thread.
    private var host = ""
    private var metrics: List<MetricDesc> = emptyList()
    private var raw = LongArray(0)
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
            setPadding(0, 0, 0, 16)
        }
        status = text(14f, Color.YELLOW)
        stats = text(12f, Color.GRAY)
        values = text(14f, Color.WHITE)

        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(32, 32, 32, 32)
            addView(status)
            addView(stats)
            addView(values)
        }
        setContentView(ScrollView(this).apply {
            setBackgroundColor(Color.BLACK)
            // Android 15+ draws apps edge-to-edge: keep text clear of the status/nav bars.
            fitsSystemWindows = true
            addView(column)
        })
    }

    override fun onStart() {
        super.onStart()
        client.start()
    }

    override fun onStop() {
        client.stop()
        super.onStop()
    }

    override fun onStatus(text: String) {
        runOnUiThread { status.text = text }
    }

    override fun onHello(hello: ServerMsg.Hello) {
        host = hello.host
        metrics = hello.metrics
        raw = LongArray(hello.metrics.size)
        frames = 0
        bytes = 0
    }

    override fun onFrame(frame: ServerMsg.Frame, wireBytes: Int) {
        for (i in frame.ids.indices) {
            val id = frame.ids[i]
            if (id in raw.indices) raw[id] = frame.values[i]
        }
        val now = SystemClock.elapsedRealtime()
        val gap = if (lastFrameAt == 0L) 0 else now - lastFrameAt
        lastFrameAt = now
        frames++
        bytes += wireBytes

        val statsText = "PC: $host | ${metrics.size} metryk | co $INTERVAL_MS ms\n" +
            "ramek: $frames | ostatnia: $wireBytes B, ${frame.ids.size} zmian | " +
            "śr. ${bytes / frames} B/ramkę | odstęp $gap ms"
        val valuesText = render()
        runOnUiThread {
            stats.text = statsText
            values.text = valuesText
        }
    }

    private fun render(): String {
        val sb = StringBuilder()
        val cores = ArrayList<String>()
        for (m in metrics) {
            val v = format(raw[m.id], m.scale)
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
    }
}
