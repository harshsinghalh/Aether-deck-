package dev.aetherdeck

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.util.Size
import android.view.SurfaceHolder
import android.view.SurfaceView
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.ResultMetadataType
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.abs

/** The host encodes one byte-mode segment. ZXing's text may corrupt arbitrary bytes. */
internal class PairingQr {
    private val decoder = QRCodeReader()
    private val hints = mapOf(
        DecodeHintType.CHARACTER_SET to "ISO-8859-1",
        DecodeHintType.TRY_HARDER to true
    )

    /** The returned buffer is owned by the caller. Clear it after passing it to the pairing flow. */
    fun decode(y: ByteArray, width: Int, height: Int): ByteArray? {
        val source = PlanarYUVLuminanceSource(y, width, height, 0, 0, width, height, false)
        val result = try {
            decoder.decode(BinaryBitmap(HybridBinarizer(source)), hints)
        } catch (_: ReaderException) {
            return null
        } finally {
            decoder.reset()
        }
        val segments = result.resultMetadata?.get(ResultMetadataType.BYTE_SEGMENTS) as? List<*>
        val raw = result.rawBytes
        try {
            val payload = segments?.singleOrNull() as? ByteArray ?: return null
            if (payload.size != 102 || payload[0] != 0x41.toByte() || payload[1] != 0x44.toByte() ||
                payload[2] != 0x50.toByte() || payload[3] != 1.toByte()) return null
            // Four-bit byte mode, 8-bit count for versions 1–9 or 16-bit count thereafter.
            val byteCountBits = if (raw.size >= 3 && raw[0].toInt() == 0x40) 16 else 8
            val offset = byteCountBits / 8
            if (raw.size < offset + 103 || (raw[0].toInt() and 0xf0) != 0x40 ||
                (raw[offset - 1].toInt() and 15) != 6 ||
                (raw[offset].toInt() and 0xf0) != 0x60 ||
                (raw[offset + 102].toInt() and 15) != 0) return null
            return payload.copyOf()
        } finally {
            raw.fill(0)
            segments?.forEach { (it as? ByteArray)?.fill(0) }
        }
    }
}

/**
 * One-shot Camera2 scanner. Attach after permission has been granted. Close on pause.
 * Both callbacks run on the main thread. No external activity receives the QR or camera frames.
 */
class QrScanner(
    context: Context,
    private val onCode: (ByteArray) -> Unit,
    private val onError: (String) -> Unit
) : SurfaceView(context), SurfaceHolder.Callback, AutoCloseable {
    private val main = Handler(Looper.getMainLooper())
    private val thread = HandlerThread("AetherDeck pairing camera")
    private val worker by lazy { Handler(thread.looper) }
    private val manager = context.getSystemService(CameraManager::class.java)
    private val closed = AtomicBoolean()
    private val decoder = PairingQr()
    private var camera: CameraDevice? = null
    private var images: ImageReader? = null
    private var capture: CameraCaptureSession? = null
    private var y = ByteArray(0)
    private var nextDecodeMs = 0L
    private var opening = false
    private var finished = false
    private var selected: Camera? = null
    private var requested = false
    private val timeout = Runnable { fail("Scan timed out. Request a new code on your PC.") }

    private data class Camera(val id: String, val size: Size, val autofocus: Boolean)

    init {
        setSecure(true)
        keepScreenOn = true
        contentDescription = "Point the camera at the pairing code on your PC."
        holder.addCallback(this)
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        if (closed.get() || thread.state != Thread.State.NEW) return
        thread.start()
        main.postDelayed(timeout, 120_000L)
        worker.post {
            val candidate = try { chooseCamera() } catch (_: Exception) { null }
            if (candidate == null) {
                fail("No available camera supports QR scanning.")
                return@post
            }
            main.post {
                if (!closed.get()) {
                    selected = candidate
                    holder.setFixedSize(candidate.size.width, candidate.size.height)
                    openWhenReady(holder.surfaceFrame.width(), holder.surfaceFrame.height())
                }
            }
        }
    }

    private fun chooseCamera(): Camera? {
        val cameras = manager ?: return null
        val candidates = cameras.cameraIdList.map { it to cameras.getCameraCharacteristics(it) }
            .sortedBy { (_, info) ->
                info.get(CameraCharacteristics.LENS_FACING) != CameraCharacteristics.LENS_FACING_BACK
            }
        for ((id, info) in candidates) {
            val map = info.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP) ?: continue
            val previews = map.getOutputSizes(SurfaceHolder::class.java)?.toSet() ?: continue
            val sizes = map.getOutputSizes(ImageFormat.YUV_420_888) ?: continue
            val size = sizes.filter { it in previews && it.width in 480..1920 && it.height in 360..1080 }
                .minByOrNull { abs(it.width - 1280) + abs(it.height - 720) } ?: continue
            val modes = info.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES)
            return Camera(id, size, modes?.contains(CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE) == true)
        }
        return null
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        openWhenReady(width, height)
    }

    private fun openWhenReady(w: Int, h: Int) {
        val lens = selected ?: return
        if (requested || closed.get() || w != lens.size.width || h != lens.size.height) return
        requested = true
        worker.post { startCamera(lens) }
    }

    @SuppressLint("MissingPermission")
    private fun startCamera(lens: Camera) {
        if (closed.get()) return
        if (context.checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            fail("Allow camera access to scan the pairing code.")
            return
        }
        try {
            val w = lens.size.width
            val h = lens.size.height
            y = ByteArray(w * h)
            val reader = ImageReader.newInstance(w, h, ImageFormat.YUV_420_888, 3)
            images = reader
            reader.setOnImageAvailableListener(::analyze, worker)
            opening = true
            checkNotNull(manager).openCamera(lens.id, object : CameraDevice.StateCallback() {
                override fun onOpened(device: CameraDevice) {
                    opening = false
                    if (closed.get()) {
                        device.close()
                        thread.quitSafely()
                        return
                    }
                    camera = device
                    configure(device, lens, reader)
                }
                override fun onDisconnected(device: CameraDevice) = unavailable(device)
                override fun onError(device: CameraDevice, error: Int) = unavailable(device)

                private fun unavailable(device: CameraDevice) {
                    opening = false
                    device.close()
                    if (closed.get()) thread.quitSafely() else fail("The camera is unavailable.")
                }
            }, worker)
        } catch (_: Exception) {
            opening = false
            fail("Cannot open the camera. Close other camera apps and retry.")
        }
    }

    private fun configure(device: CameraDevice, lens: Camera, reader: ImageReader) {
        try {
            val surfaces = listOf(holder.surface, reader.surface)
            val request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                surfaces.forEach { addTarget(it) }
                if (lens.autofocus) set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
            }.build()
            val callback = object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) {
                    if (closed.get()) {
                        session.close()
                        return
                    }
                    capture = session
                    try {
                        session.setRepeatingRequest(request, null, worker)
                    } catch (_: Exception) {
                        fail("Camera preview could not start.")
                    }
                }
                override fun onConfigureFailed(session: CameraCaptureSession) {
                    session.close()
                    fail("Camera preview is unavailable.")
                }
            }
            device.createCaptureSession(SessionConfiguration(SessionConfiguration.SESSION_REGULAR,
                surfaces.map { OutputConfiguration(it) }, { worker.post(it) }, callback))
        } catch (_: Exception) {
            fail("Camera setup failed.")
        }
    }

    private fun analyze(reader: ImageReader) {
        if (closed.get() || finished) return
        try {
            reader.acquireLatestImage()?.use { frame ->
                val now = SystemClock.elapsedRealtime()
                if (now < nextDecodeMs) return
                nextDecodeMs = now + 90
                val plane = frame.planes[0]
                val buffer = plane.buffer
                val base = buffer.position()
                // YUV_420_888 guarantees pixel stride one for the Y plane, but rows may have padding.
                for (r in 0 until frame.height) {
                    buffer.position(base + r * plane.rowStride)
                    buffer.get(y, r * frame.width, frame.width)
                }
                val bytes = decoder.decode(y, frame.width, frame.height) ?: return
                finished = true
                main.post {
                    if (closed.get()) bytes.fill(0) else {
                        close()
                        onCode(bytes)
                    }
                }
            }
        } catch (_: Exception) {
            fail("Could not read the camera image.")
        } finally {
            y.fill(0)
        }
    }

    private fun fail(reason: String) {
        main.post {
            if (!closed.get()) {
                close()
                onError(reason)
            }
        }
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) = close()

    override fun onDetachedFromWindow() {
        close()
        super.onDetachedFromWindow()
    }

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        main.removeCallbacks(timeout)
        holder.removeCallback(this)
        if (thread.isAlive) worker.post {
            capture?.close()
            camera?.close()
            images?.close()
            y.fill(0)
            if (!opening) thread.quitSafely()
        }
    }
}
