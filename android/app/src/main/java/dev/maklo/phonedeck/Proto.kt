package dev.maklo.phonedeck

/**
 * Hand-written decoder for crates/proto (postcard).
 *
 * postcard rules used here: u16/u32/u64 are LEB128 varints, i64 is a zigzag
 * varint, enums are a varint variant index followed by fields in order,
 * String and Vec are a varint length followed by the items.
 * Framing: u32 little-endian length + body.
 */
object Proto {
    const val PORT = 47800
    const val MAX_FRAME = 1 shl 20

    /** ClientMsg::Subscribe { interval_ms } */
    fun subscribe(intervalMs: Int): ByteArray = frame(byteArrayOf(0) + varint(intervalMs.toLong()))

    /** ClientMsg::Pause */
    fun pause(): ByteArray = frame(byteArrayOf(1))

    fun decodeServer(buf: ByteArray, len: Int): ServerMsg {
        val r = Reader(buf, len)
        return when (val tag = r.int()) {
            0 -> ServerMsg.Hello(
                version = r.int(),
                host = r.string(),
                metrics = List(r.int()) {
                    MetricDesc(id = r.int(), key = r.string(), unit = MetricUnit.entries[r.int()], scale = r.int())
                },
            )
            1 -> {
                val tMs = r.varint()
                val n = r.int()
                val ids = IntArray(n)
                val values = LongArray(n)
                for (i in 0 until n) {
                    ids[i] = r.int()
                    values[i] = r.zigzag()
                }
                ServerMsg.Frame(tMs, ids, values)
            }
            else -> error("unknown ServerMsg variant $tag")
        }
    }

    private fun frame(body: ByteArray): ByteArray {
        val n = body.size
        return byteArrayOf(n.toByte(), (n ushr 8).toByte(), (n ushr 16).toByte(), (n ushr 24).toByte()) + body
    }

    private fun varint(value: Long): ByteArray {
        val out = ArrayList<Byte>(10)
        var v = value
        do {
            var b = (v and 0x7F).toInt()
            v = v ushr 7
            if (v != 0L) b = b or 0x80
            out.add(b.toByte())
        } while (v != 0L)
        return out.toByteArray()
    }

    private class Reader(private val buf: ByteArray, private val len: Int) {
        private var pos = 0

        fun varint(): Long {
            var result = 0L
            var shift = 0
            while (true) {
                check(pos < len) { "truncated message" }
                val b = buf[pos++].toInt() and 0xFF
                result = result or ((b and 0x7F).toLong() shl shift)
                if (b and 0x80 == 0) return result
                shift += 7
                check(shift < 70) { "varint too long" }
            }
        }

        fun int(): Int = varint().toInt()

        fun zigzag(): Long {
            val z = varint()
            return (z ushr 1) xor -(z and 1)
        }

        fun string(): String {
            val n = int()
            check(pos + n <= len) { "truncated string" }
            return String(buf, pos, n, Charsets.UTF_8).also { pos += n }
        }
    }
}

/** Order must match `Unit` in crates/proto: the variant index is on the wire. */
enum class MetricUnit(val suffix: String) {
    Percent("%"),
    MiB(" MiB"),
    KiBps(" KiB/s"),
    Celsius(" °C"),
    Watt(" W"),
    MHz(" MHz"),
}

data class MetricDesc(val id: Int, val key: String, val unit: MetricUnit, val scale: Int)

sealed interface ServerMsg {
    data class Hello(val version: Int, val host: String, val metrics: List<MetricDesc>) : ServerMsg

    /** `ids[i]` changed to `values[i]` (raw; real value = raw / scale). */
    class Frame(val tMs: Long, val ids: IntArray, val values: LongArray) : ServerMsg
}
