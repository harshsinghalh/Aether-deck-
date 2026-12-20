package dev.aetherdeck.engine

import android.view.Surface
import java.nio.ByteBuffer

/** The transport and both hardware consumers must share this exact Rust library. */
object NativeBridge {
    init {
        System.loadLibrary("aether_opus")
        System.loadLibrary("aether_android_core")
        System.loadLibrary("aether_media")
    }

    @JvmStatic external fun submitTouchFrame(frame: ByteBuffer, count: Int, tsUs: Long): Int

    @JvmStatic external fun startPlayback(
        surface: Surface, decoder: String, codec: Int,
        width: Int, height: Int, fps: Int, unitLimit: Int
    ): Int

    @JvmStatic external fun playbackStatus(): Int
    @JvmStatic external fun stopPlayback()
}
