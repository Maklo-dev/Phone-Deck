package dev.maklo.phonedeck

import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * Checks the hand-written Kotlin codec against the golden files that the Rust
 * protocol crate generates (proto-vectors/, see crates/proto/tests/vectors.rs).
 * Server messages must decode to the values Rust encoded; client messages must
 * encode to exactly the bytes Rust produces.
 */
class ProtoVectorsTest {

    private fun vector(name: String): ByteArray =
        javaClass.classLoader!!.getResourceAsStream("$name.bin")?.use { it.readBytes() }
            ?: error("proto-vectors/$name.bin missing: run `cargo test -p deck-proto` with UPDATE_VECTORS=1")

    private fun decode(name: String): ServerMsg {
        val v = vector(name)
        val len = ByteBuffer.wrap(v, 0, 4).order(ByteOrder.LITTLE_ENDIAN).int
        assertEquals("length prefix of $name", v.size - 4, len)
        return Proto.decodeServer(v.copyOfRange(4, v.size), len)
    }

    @Test
    fun hello() {
        val h = decode("server_hello") as ServerMsg.Hello
        // The vector is built with Rust's PROTOCOL_VERSION: this catches a forgotten bump on either side.
        assertEquals(Proto.VERSION, h.version)
        assertEquals("PC-ŁÓDŹ", h.host)
        assertEquals(
            listOf(
                MetricDesc(0, "cpu.load", MetricUnit.Percent, 10),
                MetricDesc(1, "mem.used", MetricUnit.MiB, 1),
                MetricDesc(2, "net.rx", MetricUnit.KiBps, 1),
                MetricDesc(3, "gpu.temp", MetricUnit.Celsius, 1),
                MetricDesc(4, "gpu.power", MetricUnit.Watt, 10),
                MetricDesc(5, "gpu.clock", MetricUnit.MHz, 1),
                MetricDesc(200, "cpu.core199.load", MetricUnit.Percent, 10),
            ),
            h.metrics,
        )
    }

    @Test
    fun frame() {
        val f = decode("server_frame") as ServerMsg.Frame
        assertEquals(123_456L, f.tMs)
        assertArrayEquals(intArrayOf(0, 1, 3, 4, 5, 300), f.ids)
        assertArrayEquals(longArrayOf(523, 16_384, -5, Long.MAX_VALUE, Long.MIN_VALUE, 0), f.values)
    }

    @Test
    fun emptyFrameWithMaxTimestamp() {
        val f = decode("server_frame_empty") as ServerMsg.Frame
        assertEquals(4_294_967_295L, f.tMs)
        assertEquals(0, f.ids.size)
    }

    @Test
    fun actions() {
        val a = decode("server_actions") as ServerMsg.Actions
        assertEquals(
            listOf(
                ActionDesc(0, "⏯ Play/Pauza", ActionKind.Media, confirm = false),
                ActionDesc(1, "🔊 Głośniej", ActionKind.Volume, confirm = false),
                ActionDesc(2, "Menedżer zadań", ActionKind.Hotkey, confirm = false),
                ActionDesc(300, "Kalkulator", ActionKind.Launch, confirm = true),
                ActionDesc(301, "Wyłącz", ActionKind.Power, confirm = true),
            ),
            a.actions,
        )
    }

    @Test
    fun actionDone() {
        assertEquals(ServerMsg.ActionDone(2, true, ""), decode("server_action_done_ok"))
        assertEquals(
            ServerMsg.ActionDone(300, false, "nie można uruchomić: brak pliku"),
            decode("server_action_done_error"),
        )
    }

    @Test
    fun media() {
        assertEquals(
            ServerMsg.Media(MediaInfo("Spotify", "Żółta łódź", "Zespół", true, 83_500, 245_000)),
            decode("server_media"),
        )
        assertEquals(ServerMsg.Media(null), decode("server_media_none"))
    }

    @Test
    fun sections() {
        assertEquals(
            ServerMsg.Sections(
                listOf(
                    SectionDesc("Ogólne", listOf(0, 1, 2)),
                    SectionDesc("Przeglądarka", listOf(300, 7)),
                    SectionDesc("Pusta", emptyList()),
                ),
            ),
            decode("server_sections"),
        )
        assertEquals(ServerMsg.ActiveSection(1), decode("server_active_section"))
        assertEquals(ServerMsg.ActiveSection(null), decode("server_active_section_none"))
    }

    @Test
    fun actionState() {
        assertEquals(ServerMsg.ActionState(7, true, "WYCISZONY"), decode("server_action_state"))
        assertEquals(ServerMsg.ActionState(300, false, "WŁĄCZONY"), decode("server_action_state_off"))
    }

    @Test
    fun actionLabel() {
        assertEquals(ServerMsg.ActionLabel(12, "Gra — ekran 2"), decode("server_action_label"))
        assertEquals(ServerMsg.ActionLabel(300, ""), decode("server_action_label_hidden"))
    }

    @Test
    fun challengeAndAuth() {
        val c = decode("server_challenge") as ServerMsg.Challenge
        assertEquals(Proto.VERSION, c.version)
        assertArrayEquals(ByteArray(16) { (0xa0 + it).toByte() }, c.nonce)
        assertArrayEquals(vector("client_auth"), Proto.auth(ByteArray(32) { (0xff - it).toByte() }))
    }

    @Test
    fun actionClock() {
        assertEquals(ServerMsg.ActionClock(5, Clock(3_723_000, true)), decode("server_action_clock"))
        assertEquals(ServerMsg.ActionClock(300, Clock(59_999, false)), decode("server_action_clock_stopped"))
        assertEquals(ServerMsg.ActionClock(5, null), decode("server_action_clock_none"))
    }

    @Test
    fun wake() {
        assertEquals(
            ServerMsg.Wake(
                WakeTarget(
                    adapter = "Intel(R) Ethernet Controller (3) I225-V",
                    mac = 0x02005EABCDEFL,
                    ipv4 = (192 shl 24) or (168 shl 16) or (0 shl 8) or 42,
                    prefix = 24,
                    wired = true,
                    armed = false,
                ),
            ),
            decode("server_wake"),
        )
        // All-ones bytes: the raw bytes must not be sign-extended.
        assertEquals(
            ServerMsg.Wake(
                WakeTarget(
                    adapter = "Karta sieciowa Wi-Fi ż",
                    mac = 0xFFFFFFFFFFFEL,
                    ipv4 = (10 shl 24) or (1 shl 16) or (255 shl 8) or 254,
                    prefix = 16,
                    wired = false,
                    armed = null,
                ),
            ),
            decode("server_wake_unknown_armed"),
        )
        assertEquals(ServerMsg.Wake(null), decode("server_wake_none"))
    }

    @Test
    fun audio() {
        assertEquals(
            ServerMsg.Audio(
                AudioState(
                    master = 42,
                    masterMuted = false,
                    apps = listOf(
                        AudioApp(0, "Dźwięki systemowe", 100, muted = false, active = false),
                        AudioApp(31_337, "Spotify", 65, muted = true, active = true),
                    ),
                ),
            ),
            decode("server_audio"),
        )
    }

    @Test
    fun notifications() {
        assertEquals(
            ServerMsg.Notifications(
                NotificationsState(
                    available = true,
                    reason = "",
                    items = listOf(
                        NotificationInfo(
                            4_000_000_001, "Discord", "Kuba", "gramy dziś? 🎮", 75,
                            listOf(
                                NotificationAction(NotificationActionKind.OpenApp, "Discord"),
                                NotificationAction(NotificationActionKind.CopyText, ""),
                            ),
                        ),
                        NotificationInfo(
                            7, "Outlook", "Kod logowania", "Twój kod: 123456, https://example.com/x", 0,
                            listOf(
                                NotificationAction(NotificationActionKind.CopyCode, "123456"),
                                NotificationAction(NotificationActionKind.OpenLink, "example.com"),
                            ),
                        ),
                    ),
                ),
            ),
            decode("server_notifications"),
        )
        assertEquals(
            ServerMsg.Notifications(NotificationsState(false, "brak zgody", emptyList())),
            decode("server_notifications_unavailable"),
        )
        assertArrayEquals(vector("client_dismiss_notification"), Proto.dismissNotification(4_000_000_001))
    }

    @Test
    fun notificationActions() {
        assertEquals(
            ServerMsg.NotificationActionDone(7, true, "skopiowano kod 123456"),
            decode("server_notification_action_done"),
        )
        assertArrayEquals(vector("client_notification_action"), Proto.notificationAction(4_000_000_001, 1))
        assertArrayEquals(vector("client_clear_notifications"), Proto.clearNotifications())
    }

    @Test
    fun mixerCommands() {
        assertArrayEquals(vector("client_get_audio"), Proto.getAudio())
        assertArrayEquals(vector("client_set_volume_master"), Proto.setVolume(Proto.MASTER_VOLUME, 30))
        assertArrayEquals(vector("client_set_volume_app"), Proto.setVolume(31_337, 100))
        assertArrayEquals(vector("client_set_mute"), Proto.setMute(31_337, true))
    }

    @Test
    fun invoke() {
        assertArrayEquals(vector("client_invoke"), Proto.invoke(300))
    }

    @Test
    fun subscribe() {
        assertArrayEquals(vector("client_subscribe"), Proto.subscribe(500))
        assertArrayEquals(vector("client_subscribe_max"), Proto.subscribe(60_000))
    }

    @Test
    fun pause() {
        assertArrayEquals(vector("client_pause"), Proto.pause())
    }

    @Test
    fun battery() {
        assertArrayEquals(
            vector("client_battery"),
            Proto.battery(PhoneBattery(level = 75, status = 2, plugged = 2, tempC10 = 324, voltageMv = 4104, currentMa = -450)),
        )
        assertArrayEquals(
            vector("client_battery_extremes"),
            Proto.battery(
                PhoneBattery(level = 100, status = 4, plugged = 2, tempC10 = -125, voltageMv = 65_535, currentMa = Int.MIN_VALUE),
            ),
        )
    }
}
