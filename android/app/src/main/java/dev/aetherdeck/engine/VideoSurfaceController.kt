package dev.aetherdeck.engine

import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView

/** Hardware selection is done on a control path, never during drawing or touch. */
class VideoSurfaceController(
    private val surfaceView: SurfaceView,
    private val codec: Int,
    private val width: Int,
    private val height: Int,
    private val fps: Int,
    private val unitLimit: Int,
    private val onReady: () -> Unit,
    private val onError: (Int) -> Unit
) : SurfaceHolder.Callback, AutoCloseable {
    companion object {
        const val AVC = 1
        const val HEVC = 2
        const val AV1 = 3

        /** Return null rather than falling back to software or an unsupported frame rate. */
        @JvmStatic
        fun hardwareDecoder(codec: Int, width: Int, height: Int, fps: Int): String? {
            val mime = when (codec) {
                AVC -> MediaFormat.MIMETYPE_VIDEO_AVC
                HEVC -> MediaFormat.MIMETYPE_VIDEO_HEVC
                AV1 -> MediaFormat.MIMETYPE_VIDEO_AV1
                else -> return null
            }
            if (width !in 1..8192 || height !in 1..8192 ||
                (fps != 60 && fps != 90 && fps != 120 && fps != 144)
            ) return null
            var candidate: String? = null
            val format = MediaFormat.createVideoFormat(mime, width, height)
            format.setInteger(MediaFormat.KEY_FRAME_RATE, fps)
            val decoders = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos
            for (decoder in decoders) {
                if (decoder.isEncoder || decoder.isAlias || decoder.isSoftwareOnly ||
                    !decoder.isHardwareAccelerated || mime !in decoder.supportedTypes
                ) continue
                val capabilities = try {
                    decoder.getCapabilitiesForType(mime)
                } catch (_: IllegalArgumentException) {
                    continue
                }
                val video = capabilities.videoCapabilities ?: continue
                if (!capabilities.isFormatSupported(format) ||
                    !video.areSizeAndRateSupported(width, height, fps.toDouble())
                ) continue
                if (Build.VERSION.SDK_INT >= 30 &&
                    capabilities.isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency)
                ) return decoder.name
                if (candidate == null) candidate = decoder.name
            }
            return candidate
        }
    }

    private var attached = false
    private var playing = false
    private val monitor = object : Runnable {
        override fun run() {
            if (!playing) return
            val status = NativeBridge.playbackStatus()
            if (status == 0) {
                surfaceView.postDelayed(this, 250)
            } else {
                stop()
                onError(status)
            }
        }
    }

    /** Call on the main thread, after authorization and creation of the media queues. */
    fun attach() {
        if (attached) return
        attached = true
        surfaceView.holder.addCallback(this)
        if (surfaceView.holder.surface.isValid) surfaceCreated(surfaceView.holder)
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        if (!attached || playing) return
        val decoder = try { hardwareDecoder(codec, width, height, fps) }
            catch (_: RuntimeException) { null }
        if (decoder == null) {
            onError(-10)
            return
        }
        if (Build.VERSION.SDK_INT >= 30) {
            try {
                holder.surface.setFrameRate(fps.toFloat(), Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE)
            } catch (_: IllegalArgumentException) {
                // The refresh-rate hint is optional on vendor displays.
            } catch (_: IllegalStateException) {
                onError(-10)
                return
            }
        }
        val result = try {
            NativeBridge.startPlayback(holder.surface, decoder, codec, width, height, fps, unitLimit)
        } catch (_: LinkageError) {
            -11
        }
        if (result != 0) {
            onError(result)
            return
        }
        playing = true
        surfaceView.postDelayed(monitor, 250)
        onReady()
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        // SurfaceView can resize its layer without replacing the codec surface.
        if (!holder.surface.isValid) stop()
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) = stop()

    private fun stop() {
        surfaceView.removeCallbacks(monitor)
        if (playing) {
            playing = false
            NativeBridge.stopPlayback()
        }
    }

    override fun close() {
        attached = false
        surfaceView.holder.removeCallback(this)
        stop()
    }
}
