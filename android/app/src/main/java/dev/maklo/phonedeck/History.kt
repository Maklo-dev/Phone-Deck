package dev.maklo.phonedeck

/**
 * Last [CAPACITY] samples of every metric, keyed by metric key (not id), so it
 * survives reconnects even when the agent's catalog changes. One shared time
 * ring; a metric missing from a frame (or added later) holds NaN there, which
 * the charts draw as a gap. Process-wide, so rotating the screen keeps it.
 * Touched only on the UI thread.
 */
object History {
    /** 20 minutes at the default 500 ms interval. ~10 KB per metric. */
    const val CAPACITY = 2400

    val times = LongArray(CAPACITY)
    private val series = HashMap<String, FloatArray>()

    /** Next slot to write. */
    var head = 0
        private set

    /** Filled slots, up to [CAPACITY]. */
    var count = 0
        private set

    fun series(key: String): FloatArray? = series[key]

    /** Index of the oldest stored sample. */
    fun start(): Int = (head - count + CAPACITY) % CAPACITY

    fun push(timeMs: Long, keys: Array<String>, values: FloatArray) {
        val i = head
        times[i] = timeMs
        for (s in series.values) s[i] = Float.NaN
        for (k in keys.indices) {
            series.getOrPut(keys[k]) { FloatArray(CAPACITY) { Float.NaN } }[i] = values[k]
        }
        head = (head + 1) % CAPACITY
        if (count < CAPACITY) count++
    }
}
