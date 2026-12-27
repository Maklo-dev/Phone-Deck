package dev.maklo.phonedeck

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * Proves to the PC agent that this is the Phone Deck app. The agent's port is
 * open to every app on the phone, so it first sends a random nonce and wants it
 * back signed with a key that only this app has (crates/agent/src/auth.rs).
 *
 * The key comes from the agent over adb, by itself: see [PairReceiver].
 */
object Pairing {
    private const val PREFS = "pairing"
    private const val KEY = "key"
    const val KEY_BYTES = 32

    /** Bumped whenever a key arrives, so the client reconnects at once instead of waiting. */
    @Volatile var version = 0
        private set

    /** The answer to the agent's [nonce]; zeros while there is no key, which makes the agent send one. */
    fun proof(context: Context, nonce: ByteArray): ByteArray {
        val saved = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(KEY, null)
        return saved?.let(::parse)?.let { sign(it, nonce) } ?: ByteArray(KEY_BYTES)
    }

    /** HMAC-SHA256. */
    fun sign(key: ByteArray, nonce: ByteArray): ByteArray =
        Mac.getInstance("HmacSHA256").run {
            init(SecretKeySpec(key, "HmacSHA256"))
            doFinal(nonce)
        }

    /** 64 hex digits to 32 bytes; null for anything else. */
    fun parse(hex: String): ByteArray? {
        if (hex.length != 2 * KEY_BYTES) return null
        return ByteArray(KEY_BYTES) { i ->
            val high = Character.digit(hex[2 * i], 16)
            val low = Character.digit(hex[2 * i + 1], 16)
            if (high < 0 || low < 0) return null
            (high shl 4 or low).toByte()
        }
    }

    fun save(context: Context, hex: String): Boolean {
        if (parse(hex) == null) return false
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(KEY, hex).apply()
        version++
        return true
    }
}

/**
 * Takes the pairing key from the agent, which sends it with `am broadcast` in
 * adb's shell. The manifest lets in only senders with android.permission.DUMP:
 * adb's shell has it, other apps cannot get it. So no app can plant a key of
 * its own, and none sees this one.
 */
class PairReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val taken = intent.getStringExtra("key")?.let { Pairing.save(context, it) } == true
        if (isOrderedBroadcast) resultCode = if (taken) 1 else 0 // `am` prints it for the agent
    }
}
