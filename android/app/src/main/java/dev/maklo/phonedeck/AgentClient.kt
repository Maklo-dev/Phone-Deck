package dev.maklo.phonedeck

import java.io.BufferedInputStream
import java.io.DataInputStream
import java.net.InetSocketAddress
import java.net.Socket

/**
 * Connects to the PC agent on 127.0.0.1 (forwarded over USB by `adb reverse`)
 * and reconnects forever while running. Callbacks arrive on the client thread.
 */
class AgentClient(private val intervalMs: Int, private val listener: Listener) {

    interface Listener {
        fun onStatus(text: String)
        fun onHello(hello: ServerMsg.Hello)
        fun onFrame(frame: ServerMsg.Frame, wireBytes: Int)
    }

    @Volatile private var socket: Socket? = null
    @Volatile private var thread: Thread? = null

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
                    val out = s.getOutputStream()
                    out.write(Proto.subscribe(intervalMs))
                    out.flush()

                    val input = DataInputStream(BufferedInputStream(s.getInputStream()))
                    var buf = ByteArray(4096)
                    while (running) {
                        val len = Integer.reverseBytes(input.readInt()) // little-endian on the wire
                        if (len < 0 || len > Proto.MAX_FRAME) error("bad frame length $len")
                        if (buf.size < len) buf = ByteArray(len)
                        input.readFully(buf, 0, len)
                        when (val msg = Proto.decodeServer(buf, len)) {
                            is ServerMsg.Hello -> {
                                listener.onStatus("połączono")
                                listener.onHello(msg)
                            }
                            is ServerMsg.Frame -> listener.onFrame(msg, len + 4)
                        }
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
                if (running) socket = null // a stopped worker must not clear its successor's socket
            }
        }
    }
}
