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

    /** Must equal `PROTOCOL_VERSION` in crates/proto; an agent with another one is refused. */
    const val VERSION = 4
    const val MAX_FRAME = 1 shl 20

    /** ClientMsg::Subscribe { interval_ms } */
    fun subscribe(intervalMs: Int): ByteArray = frame(byteArrayOf(0) + varint(intervalMs.toLong()))

    /** ClientMsg::Pause */
    fun pause(): ByteArray = frame(byteArrayOf(1))

    /**
     * ClientMsg::Battery(BatteryInfo). postcard: u8 is one raw byte, i16/i32 are
     * zigzag varints, u16 a plain varint. Must match the golden bytes in
     * crates/proto `battery_wire_format_matches_android`.
     */
    fun battery(b: PhoneBattery): ByteArray = frame(
        byteArrayOf(2, b.level.coerceIn(0, 100).toByte(), b.status.toByte(), b.plugged.toByte()) +
            varint(zigzag(b.tempC10.coerceIn(Short.MIN_VALUE.toInt(), Short.MAX_VALUE.toInt()))) +
            varint(b.voltageMv.coerceIn(0, 0xFFFF).toLong()) +
            varint(zigzag(b.currentMa)),
    )

    private fun zigzag(v: Int): Long = ((v shl 1) xor (v shr 31)).toLong() and 0xFFFF_FFFFL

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
            2 -> ServerMsg.Actions(
                List(r.int()) {
                    ActionDesc(id = r.int(), label = r.string(), kind = ActionKind.entries[r.int()], confirm = r.bool())
                },
            )
            3 -> ServerMsg.ActionDone(id = r.int(), ok = r.bool(), error = r.string())
            4 -> ServerMsg.Media(
                if (!r.bool()) null // postcard Option: 0 = None, 1 = Some + value
                else MediaInfo(
                    app = r.string(),
                    title = r.string(),
                    artist = r.string(),
                    playing = r.bool(),
                    positionMs = r.varint(),
                    durationMs = r.varint(),
                ),
            )
            7 -> ServerMsg.NotificationActionDone(id = r.varint(), ok = r.bool(), message = r.string())
            8 -> ServerMsg.Wake(
                if (!r.bool()) null
                else WakeTarget(
                    adapter = r.string(),
                    mac = r.raw(6), // [u8; 6]: six raw bytes, no length
                    ipv4 = r.raw(4).toInt(),
                    prefix = r.u8(),
                    wired = r.bool(),
                    armed = if (!r.bool()) null else r.bool(),
                ),
            )
            9 -> ServerMsg.ActionState(id = r.int(), active = r.bool(), state = r.string())
            10 -> ServerMsg.Sections(List(r.int()) { SectionDesc(name = r.string(), buttons = List(r.int()) { r.int() }) })
            11 -> ServerMsg.ActiveSection(if (!r.bool()) null else r.int())
            12 -> ServerMsg.ActionLabel(id = r.int(), label = r.string())
            13 -> ServerMsg.ActionClock(
                id = r.int(),
                clock = if (!r.bool()) null else Clock(elapsedMs = r.varint(), running = r.bool()),
            )
            14 -> ServerMsg.Challenge(version = r.int(), nonce = ByteArray(16) { r.u8().toByte() })
            6 -> ServerMsg.Notifications(
                NotificationsState(
                    available = r.bool(),
                    reason = r.string(),
                    items = List(r.int()) {
                        NotificationInfo(
                            id = r.varint(),
                            app = r.string(),
                            title = r.string(),
                            body = r.string(),
                            ageS = r.varint(),
                            actions = List(r.int()) {
                                NotificationAction(kind = NotificationActionKind.entries[r.int()], label = r.string())
                            },
                        )
                    },
                ),
            )
            5 -> ServerMsg.Audio(
                AudioState(
                    master = r.u8(),
                    masterMuted = r.bool(),
                    apps = List(r.int()) {
                        AudioApp(pid = r.varint(), name = r.string(), volume = r.u8(), muted = r.bool(), active = r.bool())
                    },
                ),
            )
            // A newer agent: the frame was read whole, so it is safe to skip.
            else -> ServerMsg.Unknown(tag)
        }
    }

    /** ClientMsg::Invoke { id } */
    fun invoke(id: Int): ByteArray = frame(byteArrayOf(3) + varint(id.toLong()))

    /** `pid` meaning the master volume (u32::MAX in Rust). */
    const val MASTER_VOLUME = 0xFFFF_FFFFL

    /** ClientMsg::GetAudio */
    fun getAudio(): ByteArray = frame(byteArrayOf(4))

    /** ClientMsg::SetVolume { pid, volume } (volume is a u8: one raw byte). */
    fun setVolume(pid: Long, volume: Int): ByteArray =
        frame(byteArrayOf(5) + varint(pid) + byteArrayOf(volume.coerceIn(0, 100).toByte()))

    /** ClientMsg::DismissNotification { id } */
    fun dismissNotification(id: Long): ByteArray = frame(byteArrayOf(7) + varint(id))

    /** ClientMsg::NotificationAction { id, index } (index is a u8: one raw byte). */
    fun notificationAction(id: Long, index: Int): ByteArray =
        frame(byteArrayOf(8) + varint(id) + byteArrayOf(index.coerceIn(0, 255).toByte()))

    /** ClientMsg::ClearNotifications */
    fun clearNotifications(): ByteArray = frame(byteArrayOf(9))

    /** ClientMsg::Auth { proof } ([u8; 32]: 32 raw bytes, no length). */
    fun auth(proof: ByteArray): ByteArray {
        require(proof.size == Pairing.KEY_BYTES) { "a proof is ${Pairing.KEY_BYTES} bytes" }
        return frame(byteArrayOf(10) + proof)
    }

    /** ClientMsg::SetMute { pid, muted } */
    fun setMute(pid: Long, muted: Boolean): ByteArray =
        frame(byteArrayOf(6) + varint(pid) + byteArrayOf(if (muted) 1 else 0))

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

        /** postcard u8: one raw byte (not a varint). */
        fun u8(): Int {
            check(pos < len) { "truncated message" }
            return buf[pos++].toInt() and 0xFF
        }

        /** postcard bool: one byte, 0 or 1. */
        fun bool(): Boolean {
            check(pos < len) { "truncated message" }
            return when (buf[pos++].toInt()) {
                0 -> false
                1 -> true
                else -> error("bad bool")
            }
        }

        fun zigzag(): Long {
            val z = varint()
            return (z ushr 1) xor -(z and 1)
        }

        /** A fixed-size byte array ([u8; n] in Rust: no length on the wire), big-endian into a Long. */
        fun raw(n: Int): Long {
            var v = 0L
            repeat(n) { v = (v shl 8) or u8().toLong() }
            return v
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

/** Mirrors `BatteryInfo` in crates/proto. */
data class PhoneBattery(
    val level: Int,
    val status: Int,
    val plugged: Int,
    val tempC10: Int,
    val voltageMv: Int,
    val currentMa: Int,
)

sealed interface ServerMsg {
    data class Hello(val version: Int, val host: String, val metrics: List<MetricDesc>) : ServerMsg

    /** `ids[i]` changed to `values[i]` (raw; real value = raw / scale). */
    class Frame(val tMs: Long, val ids: IntArray, val values: LongArray) : ServerMsg

    /** Deck buttons defined on the PC. */
    data class Actions(val actions: List<ActionDesc>) : ServerMsg

    data class ActionDone(val id: Int, val ok: Boolean, val error: String) : ServerMsg

    /** What the PC plays; null when nothing does. */
    data class Media(val info: MediaInfo?) : ServerMsg

    data class Audio(val state: AudioState) : ServerMsg

    data class Notifications(val state: NotificationsState) : ServerMsg

    /** Result of a notification action; `message` is ready to show. */
    data class NotificationActionDone(val id: Long, val ok: Boolean, val message: String) : ServerMsg

    /** Where to send Wake-on-LAN once the PC is off; null: the PC has no adapter for it. */
    data class Wake(val target: WakeTarget?) : ServerMsg

    /** Live state of deck button [id] (e.g. the microphone): highlighted when [active], [state] under the label. */
    data class ActionState(val id: Int, val active: Boolean, val state: String) : ServerMsg

    /** Deck tabs: "Ogólne" first, then one per app; each lists its buttons by id. */
    data class Sections(val sections: List<SectionDesc>) : ServerMsg

    /** The tab of the app in front on the PC; null when that app has none. */
    data class ActiveSection(val index: Int?) : ServerMsg

    /** Deck button [id] has a new label (e.g. an OBS scene slot); an empty one hides the button. */
    data class ActionLabel(val id: Int, val label: String) : ServerMsg

    /** A clock after button [id]'s state text (OBS recording time); null removes it. */
    data class ActionClock(val id: Int, val clock: Clock?) : ServerMsg

    /** The agent's first message: sign [nonce] to prove this is the paired app (see [Pairing]). */
    class Challenge(val version: Int, val nonce: ByteArray) : ServerMsg

    /** A message from a newer agent; ignored. */
    data class Unknown(val tag: Int) : ServerMsg
}

/**
 * Mirrors `WakeTarget`: the PC's network adapter that a magic packet wakes.
 * [mac] holds the 6 bytes in its low 48 bits, [ipv4] the address big-endian.
 */
data class WakeTarget(
    val adapter: String,
    val mac: Long,
    val ipv4: Int,
    val prefix: Int,
    val wired: Boolean,
    /** Windows lets the adapter wake the PC; null: the agent could not tell. */
    val armed: Boolean?,
)

/** Order must match `ActionKind` in crates/proto: the variant index is on the wire. */
enum class ActionKind { Media, Volume, Hotkey, Launch, Power }

/** A deck tab and its buttons' ids, in order. */
data class SectionDesc(val name: String, val buttons: List<Int>)

/** [elapsedMs] on the clock when the agent sent it; a running clock goes on from there. */
data class Clock(val elapsedMs: Long, val running: Boolean)

/** [confirm]: ask for a second tap before sending (sleep, restart, shutdown). */
data class ActionDesc(val id: Int, val label: String, val kind: ActionKind, val confirm: Boolean = false)

/** Mirrors `MediaInfo`; while `playing` the phone advances `positionMs` itself. */
data class MediaInfo(
    val app: String,
    val title: String,
    val artist: String,
    val playing: Boolean,
    val positionMs: Long,
    val durationMs: Long,
)

data class AudioState(val master: Int, val masterMuted: Boolean, val apps: List<AudioApp>)

/** `available` false: the agent cannot read notifications and `reason` says why. */
data class NotificationsState(val available: Boolean, val reason: String, val items: List<NotificationInfo>)

/** `ageS`: seconds since it arrived, as of when the message was built. */
data class NotificationInfo(
    val id: Long,
    val app: String,
    val title: String,
    val body: String,
    val ageS: Long,
    /** Worked out by the agent; the phone answers with an index into this list. */
    val actions: List<NotificationAction> = emptyList(),
)

data class NotificationAction(val kind: NotificationActionKind, val label: String)

/** Order must match `NotificationActionKind` in crates/proto. */
enum class NotificationActionKind { OpenApp, CopyCode, OpenLink, CopyText }

/** `pid` 0 is Windows system sounds. */
data class AudioApp(val pid: Long, val name: String, val volume: Int, val muted: Boolean, val active: Boolean)
