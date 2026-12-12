package dev.maklo.phonedeck

import java.io.File
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.MappedByteBuffer
import java.nio.channels.FileChannel

/**
 * Long-term chart history kept on the phone, across app restarts and updates.
 *
 * Two tiers, each a fixed-size ring of time buckets in a memory-mapped file:
 * - [fine]:   10 s buckets for 24 hours (8640 rows)
 * - [coarse]: 5 min buckets for 30 days (8640 rows)
 * Every row holds the average and the peak of each charted metric over its bucket,
 * so a long chart still shows short spikes.
 *
 * The 20 minutes of 500 ms samples stay in memory ([History]); this is what
 * survives the app.
 */
class HistoryStore(dir: File, val keys: List<String>) {
    val fine = Tier(File(dir, "history-10s.bin"), 10_000, 8_640, keys)
    val coarse = Tier(File(dir, "history-5min.bin"), 300_000, 8_640, keys)
    private val recorders = listOf(BucketRecorder(fine), BucketRecorder(coarse))

    /** One sample per key (NaN = not reported), at wall-clock time [nowMs]. */
    fun record(nowMs: Long, values: FloatArray) = recorders.forEach { it.add(nowMs, values) }

    /** Persist the buckets in progress, e.g. when the app goes to the background. */
    fun flush() {
        recorders.forEach { it.writeCurrent() }
        fine.flush()
        coarse.flush()
    }

    companion object {
        /** One store per process: both files are mapped once. */
        @Volatile var instance: HistoryStore? = null
    }
}

/**
 * A fixed-size ring of time buckets in a memory-mapped file.
 *
 * - Fixed size: the file never grows (8 bytes + 8 per key, per row).
 * - Row-major: one tick writes one contiguous row, so it dirties a single 4 KB
 *   page instead of one per metric: little flash wear while recording all day.
 * - Memory-mapped: the kernel writes pages back by itself, even if the app is
 *   killed; charts read straight from the mapping, without copies on the heap.
 * - A row lives at slot `bucket % capacity` and stores its own bucket start, so
 *   a stale row from an earlier lap, a gap or a clock jump is simply skipped.
 * - The header holds the layout (bucket, capacity, keys), so a file is never
 *   misread. When only the keys change (a new chart tile), the rows are carried
 *   over by key name; another bucket size or length starts the file over.
 */
class Tier(file: File, val bucketMs: Long, val capacity: Int, val keys: List<String>) {
    private val cols = keys.size
    private val rowSize = 8 + cols * 8
    private val buf: MappedByteBuffer = open(file)

    /** Bumped on every row write, so views can cache what they computed from it. */
    var version = 0L
        private set

    val spanMs: Long get() = bucketMs * capacity

    private fun open(file: File): MappedByteBuffer {
        val size = HEADER + capacity.toLong() * rowSize
        val signature = "PDH1|$bucketMs|$capacity|${keys.joinToString(",")}".toByteArray(Charsets.UTF_8)
        require(signature.size + 4 <= HEADER) { "too many keys for the header" }
        RandomAccessFile(file, "rw").use { raf ->
            val old = readSignature(raf)
            val same = raf.length() == size && old?.contentEquals(signature) == true
            if (!same) {
                // When only the set of metrics changed, the ones still charted keep their history.
                val rows = old?.let { carryOver(raf, String(it, Charsets.UTF_8)) }
                raf.setLength(0) // otherwise: start over
                zeroFill(raf, size) // a row time of 0 means "empty"
                if (rows != null) {
                    raf.seek(HEADER.toLong())
                    raf.write(rows)
                }
            }
            // The mapping stays valid after the file is closed.
            val b = raf.channel.map(FileChannel.MapMode.READ_WRITE, 0, size)
            b.order(ByteOrder.LITTLE_ENDIAN)
            if (!same) {
                b.putInt(0, signature.size)
                signature.forEachIndexed { i, x -> b.put(4 + i, x) }
            }
            return b
        }
    }

    fun column(key: String) = keys.indexOf(key)

    fun write(bucket: Long, avg: FloatArray, peak: FloatArray) {
        val off = offset(bucket)
        buf.putLong(off, 0L) // invalid while it changes
        for (c in 0 until cols) {
            buf.putFloat(off + 8 + c * 8, avg[c])
            buf.putFloat(off + 12 + c * 8, peak[c])
        }
        buf.putLong(off, bucket * bucketMs)
        version++
    }

    /** Visits the stored buckets of column [col] that overlap [fromMs, toMs), oldest first. */
    fun forEach(col: Int, fromMs: Long, toMs: Long, visit: (startMs: Long, avg: Float, peak: Float) -> Unit) {
        if (toMs <= fromMs || col !in 0 until cols) return
        var b = Math.floorDiv(fromMs, bucketMs)
        val last = Math.floorDiv(toMs - 1, bucketMs)
        if (last - b >= capacity) b = last - capacity + 1
        while (b <= last) {
            val off = offset(b)
            val start = b * bucketMs
            if (buf.getLong(off) == start) visit(start, buf.getFloat(off + 8 + col * 8), buf.getFloat(off + 12 + col * 8))
            b++
        }
    }

    /** Number of filled rows and the start of the oldest one (0 when empty). */
    fun coverage(): Pair<Int, Long> {
        var n = 0
        var oldest = Long.MAX_VALUE
        for (slot in 0 until capacity) {
            val t = buf.getLong(HEADER + slot * rowSize)
            if (t != 0L) {
                n++
                if (t < oldest) oldest = t
            }
        }
        return n to (if (n == 0) 0L else oldest)
    }

    fun fileBytes(): Long = HEADER + capacity.toLong() * rowSize

    /** Ask the kernel to write dirty pages now (it would anyway, within ~30 s). */
    fun flush() {
        buf.force()
    }

    private fun offset(bucket: Long) = HEADER + Math.floorMod(bucket, capacity.toLong()).toInt() * rowSize

    /**
     * Real zeros, not a sparse file: the first write to a hole through the mapping
     * needs a free block, and on a full phone that kills the app (SIGBUS). Written
     * blocks are only ever overwritten, so a full disk cannot break recording later.
     */
    private fun zeroFill(raf: RandomAccessFile, size: Long) {
        val zeros = ByteArray(64 * 1024)
        raf.seek(0)
        var left = size
        while (left > 0) {
            val n = minOf(left, zeros.size.toLong()).toInt()
            raf.write(zeros, 0, n)
            left -= n
        }
    }

    /**
     * The rows of a file with the same bucket and length but other metrics, laid
     * out for [keys]: a metric added since reads NaN in them (not 0), a dropped one
     * is left out. Slots stay where they are, as the bucket size is the same.
     * Null when there is nothing to keep.
     */
    private fun carryOver(raf: RandomAccessFile, signature: String): ByteArray? {
        val parts = signature.split('|')
        if (parts.size != 4 || parts[0] != "PDH1") return null
        if (parts[1].toLongOrNull() != bucketMs || parts[2].toIntOrNull() != capacity) return null
        val oldKeys = if (parts[3].isEmpty()) emptyList() else parts[3].split(',')
        val from = IntArray(cols) { oldKeys.indexOf(keys[it]) }
        if (from.all { it < 0 }) return null
        val oldRow = 8 + oldKeys.size * 8
        if (raf.length() != HEADER + capacity.toLong() * oldRow) return null
        val bytes = ByteArray(capacity * oldRow)
        raf.seek(HEADER.toLong())
        raf.readFully(bytes)
        val src = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        val out = ByteBuffer.allocate(capacity * rowSize).order(ByteOrder.LITTLE_ENDIAN)
        for (slot in 0 until capacity) {
            val s = slot * oldRow
            val time = src.getLong(s)
            if (time == 0L) continue
            val d = slot * rowSize
            out.putLong(d, time)
            for (c in 0 until cols) {
                val k = from[c]
                out.putFloat(d + 8 + c * 8, if (k >= 0) src.getFloat(s + 8 + k * 8) else Float.NaN)
                out.putFloat(d + 12 + c * 8, if (k >= 0) src.getFloat(s + 12 + k * 8) else Float.NaN)
            }
        }
        return out.array()
    }

    private fun readSignature(raf: RandomAccessFile): ByteArray? {
        if (raf.length() < HEADER) return null
        val head = ByteArray(HEADER)
        raf.seek(0)
        raf.readFully(head)
        val n = ByteBuffer.wrap(head).order(ByteOrder.LITTLE_ENDIAN).getInt(0)
        if (n !in 0..HEADER - 4) return null
        return head.copyOfRange(4, 4 + n)
    }

    companion object {
        const val HEADER = 4096
    }
}

/**
 * Turns samples into bucket rows: average and peak per key over the bucket. A
 * row is written when its bucket ends, or on [writeCurrent] (app to background),
 * which keeps accumulating, so the final row still covers the whole bucket.
 */
class BucketRecorder(private val tier: Tier) {
    private val n = tier.keys.size
    private var bucket = Long.MIN_VALUE
    private val sum = DoubleArray(n)
    private val cnt = IntArray(n)
    private val peak = FloatArray(n)
    private val outAvg = FloatArray(n)
    private val outPeak = FloatArray(n)

    fun add(nowMs: Long, values: FloatArray) {
        val b = Math.floorDiv(nowMs, tier.bucketMs)
        if (b != bucket) {
            writeCurrent()
            sum.fill(0.0)
            cnt.fill(0)
            bucket = b
        }
        for (c in 0 until n) {
            val v = values[c]
            if (v.isNaN()) continue
            sum[c] += v
            if (cnt[c] == 0 || v > peak[c]) peak[c] = v
            cnt[c]++
        }
    }

    fun writeCurrent() {
        if (bucket == Long.MIN_VALUE || cnt.all { it == 0 }) return
        for (c in 0 until n) {
            outAvg[c] = if (cnt[c] > 0) (sum[c] / cnt[c]).toFloat() else Float.NaN
            outPeak[c] = if (cnt[c] > 0) peak[c] else Float.NaN
        }
        tier.write(bucket, outAvg, outPeak)
    }
}
