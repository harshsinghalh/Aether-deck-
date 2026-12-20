package dev.aetherdeck

import java.nio.ByteBuffer

/** Native calls copy the QR synchronously. Both buffers are cleared before
 * returning to the camera callback. No URI intents or saved instance state. */
internal object NativeLink {
    init { System.loadLibrary("aether_android_core") }
    @JvmStatic private external fun begin(qr: ByteBuffer): Int
    @JvmStatic external fun read(field: Int): Long
    @JvmStatic external fun signal(action: Int)
    @JvmStatic private external fun copyProfile(destination: ByteBuffer): Int
    @JvmStatic external fun profileApplied(revision: Long)
    fun profile(): ByteArray? {
        val buffer = ByteBuffer.allocateDirect(292)
        val n = copyProfile(buffer)
        if (n !in 1..buffer.capacity()) return null
        return ByteArray(n).also { buffer.get(it) }
    }
    fun pair(bytes: ByteArray): Int {
        val direct = ByteBuffer.allocateDirect(bytes.size)
        return try {
            direct.put(bytes)
            begin(direct)
        } finally {
            bytes.fill(0)
            direct.rewind()
            direct.put(bytes)
        }
    }
}
