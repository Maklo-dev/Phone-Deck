package dev.maklo.phonedeck

import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.OutputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.util.concurrent.Executors

/**
 * Connects to the PC agent on 127.0.0.1 (forwarded over USB by `adb reverse`)
 * and reconnects forever while running. Callbacks arrive on the client thread.
 */
class AgentClient(private val intervalMs: Int, private val listener: Listener) {

    interface Listener {
        fun onStatus(text: String)
        fun onHello(hello: ServerMsg.Hello)
        fun onFrame(frame: ServerMsg.Frame, wireBytes: Int)
        fun onActions(actions: List<ActionDesc>)
        fun onActionDone(done: ServerMsg.ActionDone)
        fun onMedia(info: MediaInfo?)
        fun onAudio(state: AudioState)
        fun onNotifications(state: NotificationsState)
        fun onNotificationActionDone(done: ServerMsg.NotificationActionDone)
        fun onWake(target: WakeTarget?)
        fun onActionState(state: ServerMsg.ActionState)
        fun onSections(sections: List<SectionDesc>)
        fun onActiveSection(index: Int?)
        fun onActionLabel(id: Int, label: String)
        fun onActionClock(id: Int, clock: Clock?)
    }

    private class VersionMismatch(val agent: Int) : Exception("agent protocol v$agent")

    @Volatile private var socket: Socket? = null
    @Volatile private var thread: Thread? = null
    @Volatile private var out: OutputStream? = null

    /** Writes happen off the UI thread (Android forbids network I/O there), one at a time. */
    private val writer = Executors.newSingleThreadExecutor { r -> Thread(r, "agent-writer").apply { isDaemon = true } }

    /** Sends one encoded message if connected; dropped otherwise (the next connect resends state). */
    fun send(message: ByteArray) {
        writer.execute {
            val o = out ?: return@execute
            try {
                synchronized(o) {
                    o.write(message)
                    o.flush()
                }
            } catch (_: Exception) {
                // the reader notices the broken connection and reconnects
            }
        }
    }

    /** True only for the current worker: a quick stop()+start() must not revive the old one. */
    private val running get() = thread === Thread.currentThread()

    fun start() {
        if (thread != null) return
        thread = Thread(::loop, "agent-client").apply { isDaemon = true }
        thread?.start()
    }

    /** Closing the socket makes the agent release its sensors right away. */
    fun stop() {
        val t = thread ?: return
        thread = null
        try {
            socket?.close()
        } catch (_: Exception) {
        }
        t.interrupt()
    }

    private fun loop() {
        while (running) {
            try {
                listener.onStatus("łączenie z 127.0.0.1:${Proto.PORT}…")
                Socket().use { s ->
                    socket = s
                    s.tcpNoDelay = true
                    s.connect(InetSocketAddress("127.0.0.1", Proto.PORT), 2000)
                    val o = s.getOutputStream()
                    synchronized(o) {
                        o.write(Proto.subscribe(intervalMs))
                        o.flush()
                    }
                    out = o

                    val input = DataInputStream(BufferedInputStream(s.getInputStream()))
                    var buf = ByteArray(4096)
                    while (running) {
                        val len = Integer.reverseBytes(input.readInt()) // little-endian on the wire
                        if (len < 0 || len > Proto.MAX_FRAME) error("bad frame length $len")
                        if (buf.size < len) buf = ByteArray(len)
                        input.readFully(buf, 0, len)
                        when (val msg = Proto.decodeServer(buf, len)) {
                            is ServerMsg.Hello -> {
                                // Later messages would be misread by a different protocol version.
                                if (msg.version != Proto.VERSION) throw VersionMismatch(msg.version)
                                listener.onStatus("połączono")
                                listener.onHello(msg)
                            }
                            is ServerMsg.Frame -> listener.onFrame(msg, len + 4)
                            is ServerMsg.Actions -> listener.onActions(msg.actions)
                            is ServerMsg.ActionDone -> listener.onActionDone(msg)
                            is ServerMsg.Media -> listener.onMedia(msg.info)
                            is ServerMsg.Audio -> listener.onAudio(msg.state)
                            is ServerMsg.Notifications -> listener.onNotifications(msg.state)
                            is ServerMsg.NotificationActionDone -> listener.onNotificationActionDone(msg)
                            is ServerMsg.Wake -> listener.onWake(msg.target)
                            is ServerMsg.ActionState -> listener.onActionState(msg)
                            is ServerMsg.Sections -> listener.onSections(msg.sections)
                            is ServerMsg.ActiveSection -> listener.onActiveSection(msg.index)
                            is ServerMsg.ActionLabel -> listener.onActionLabel(msg.id, msg.label)
                            is ServerMsg.ActionClock -> listener.onActionClock(msg.id, msg.clock)
                            is ServerMsg.Unknown -> {}
                        }
                    }
                }
            } catch (e: VersionMismatch) {
                if (running) {
                    listener.onStatus("niezgodna wersja: agent v${e.agent}, apka v${Proto.VERSION}; zaktualizuj")
                    try {
                        Thread.sleep(10_000)
                    } catch (_: InterruptedException) {
                    }
                }
            } catch (e: Exception) {
                if (running) {
                    // With adb reverse the phone-side connect succeeds even when the agent
                    // is down; the stream then just ends (EOF), which lands here too.
                    listener.onStatus("brak połączenia (${e.javaClass.simpleName}: ${e.message}), ponowna próba za 2 s")
                    try {
                        Thread.sleep(2000)
                    } catch (_: InterruptedException) {
                    }
                }
            } finally {
                if (running) { // a stopped worker must not clear its successor's socket
                    socket = null
                    out = null
                }
            }
        }
    }
}
