package dev.aetherdeck

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.content.res.ColorStateList
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.view.SurfaceView
import android.view.View
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import dev.aetherdeck.engine.TouchHotPathInterceptor
import dev.aetherdeck.engine.VideoSurfaceController
import dev.aetherdeck.hud.GameplayHud
import java.util.Locale
import kotlin.math.roundToInt

class MainActivity : Activity() {
    private lateinit var root: FrameLayout
    private var scanner: QrScanner? = null
    private var playback: VideoSurfaceController? = null
    private var hud: GameplayHud? = null
    private var profileRevision = 0L
    private var connecting = false
    private var stage = 0
    private var started = false
    private var intentToScan = false
    private val regular by lazy {
        try { Typeface.createFromAsset(assets, "fonts/Inter.ttf") }
        catch (_: RuntimeException) { Typeface.SANS_SERIF }
    }
    private val art by lazy {
        try {
            val options = BitmapFactory.Options().apply {
                inSampleSize = if (resources.displayMetrics.widthPixels <= 900) 2 else 1
                inPreferredConfig = android.graphics.Bitmap.Config.RGB_565
            }
            assets.open("keep.jpg").use { BitmapFactory.decodeStream(it, null, options) }
        } catch (_: java.io.IOException) { null }
    }
    private fun dp(n: Int) = (resources.displayMetrics.density * n).roundToInt()
    private fun panel(w: Int = -1, h: Int = -1, pos: Int = Gravity.CENTER) =
        FrameLayout.LayoutParams(w, h, pos)

    @Suppress("DEPRECATION")
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        // A window controller is not guaranteed before the decor is attached.
        // Build the home screen first and request immersive mode on focus.
        if (Build.VERSION.SDK_INT >= 30) window.setDecorFitsSystemWindows(false)
        root = FrameLayout(this).apply {
            isSaveEnabled = false
            setBackgroundColor(0xff09161e.toInt())
        }
        setContentView(root)
        if (Build.VERSION.SDK_INT >= 33) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(0) { back() }
        }
        home()
    }

    @Suppress("DEPRECATION")
    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || !::root.isInitialized) return
        if (Build.VERSION.SDK_INT >= 30) {
            root.windowInsetsController?.apply {
                systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                hide(WindowInsets.Type.systemBars())
            }
        } else {
            root.systemUiVisibility = View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or
                View.SYSTEM_UI_FLAG_FULLSCREEN or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
        }
    }

    private fun label(copy: String, size: Float, weight: Int, ink: Int): TextView =
        TextView(this).apply {
            text = copy
            typeface = Typeface.create(regular, weight, false)
            textSize = size
            setTextColor(ink)
            includeFontPadding = false
            isSaveEnabled = false
        }

    private fun button(copy: String, primary: Boolean, action: () -> Unit): TextView {
        val colors = if (primary) intArrayOf(0xff197de1.toInt(),0xff1268c8.toInt(),0xff0c4a93.toInt())
            else intArrayOf(0xf52b4653.toInt(),0xf51b2a34.toInt(),0xf50b171e.toInt())
        val shell = GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM, colors).apply {
            cornerRadius = dp(16).toFloat()
            setStroke(1,0x88d6f1ff.toInt())
        }
        return label(copy,14f,600,Color.WHITE).apply {
            background = RippleDrawable(ColorStateList.valueOf(0x55ffffff),shell,null)
            minHeight = dp(48)
            isFocusable = true
            gravity = Gravity.CENTER
            setPadding(dp(19),dp(10),dp(19),dp(10))
            elevation = dp(5).toFloat()
            setOnClickListener { action() }
        }
    }

    private fun sheet(tag: String, title: String, text: String, action: String,
                      onAction: () -> Unit, cancel: Boolean = false) {
        root.removeAllViews()
        root.addView(ImageView(this).apply {
            scaleType = ImageView.ScaleType.CENTER_CROP
            setImageBitmap(art)
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        },panel())
        root.addView(View(this).apply {
            background = GradientDrawable(GradientDrawable.Orientation.LEFT_RIGHT,
                intArrayOf(0xff050c10.toInt(),0xf509161e.toInt(),0x88091117.toInt(),0x3310181b))
        },panel())
        val content = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(32),dp(20),dp(16),dp(20))
        }
        content.addView(label(tag.uppercase(Locale.US),11f,600,0xff65d4af.toInt()).apply {
            letterSpacing = .16f
            setPadding(0,0,0,dp(10))
        })
        content.addView(label(title,32f,600,0xfff4f6f7.toInt()).apply {
            letterSpacing = if (tag == "Pairing code") .14f else -.035f
        })
        content.addView(label(text,14f,400,0xffc8d5db.toInt()).apply {
            setPadding(0,dp(12),0,dp(22))
            setLineSpacing(dp(4).toFloat(),1f)
            maxWidth = dp(364)
        })
        val row = LinearLayout(this)
        row.addView(button(action,!cancel || stage == 2,onAction))
        if (cancel && stage == 2) {
            row.addView(button("Cancel", false) { stop() },
                LinearLayout.LayoutParams(-2,-2).apply { leftMargin = dp(10) })
        }
        content.addView(row)
        val scroll = ScrollView(this).apply {
            isFillViewport = true
            addView(content)
        }
        root.addView(scroll,panel(dp(430).coerceAtMost(resources.displayMetrics.widthPixels.takeIf { it > 0 } ?: dp(430)),-1,Gravity.START))
    }

    private fun home(reason: String? = null) {
        sheet("Local play","AetherDeck",
            reason ?: "Choose a game window on your PC. Scan its pairing code to play on this phone over your local network.",
            "Scan PC code",{ requestCamera() })
    }
    private fun requestCamera() {
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            startScan()
        } else {
            requestPermissions(arrayOf(Manifest.permission.CAMERA), 17)
        }
    }

    override fun onRequestPermissionsResult(code: Int, permissions: Array<out String>, results: IntArray) {
        super.onRequestPermissionsResult(code,permissions,results)
        if (code != 17) return
        if (results.firstOrNull() == PackageManager.PERMISSION_GRANTED) {
            if (started) startScan() else intentToScan = true
        } else home("Camera access is required to read the pairing code. Enable it in Android settings to try again.")
    }

    private fun startScan() {
        if (!started || scanner != null || connecting) return
        // Keep the non-sensitive start page visible on mirrored displays. Once
        // scanning starts, protect this window through pairing and playback.
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        root.removeAllViews()
        val camera = QrScanner(this,onCode = { bytes ->
            if (!started || scanner == null) bytes.fill(0)
            else {
                scanner?.close()
                scanner = null
                val result = try {
                    NativeLink.pair(bytes)
                } catch (_: LinkageError) {
                    -5
                } finally {
                    bytes.fill(0)
                }
                if (result != 0) home(when(result) {
                    -5 -> "Android could not load the ARM64 player. Install the full signed APK on an ARM64 device."
                    -2 -> "Android could not lock the session memory. Pairing stopped."
                    -3 -> "The previous connection is closing. Scan a fresh code."
                    else -> "This code is invalid. Use the code on your PC."
                }) else {
                    connecting = true
                    root.keepScreenOn = true
                    poll.run()
                }
            }
        },onError = { msg -> if (scanner != null) stop(msg) })
        scanner = camera
        root.addView(camera,panel())
        root.addView(button("Cancel",false) { stop() },panel(-2,-2,Gravity.BOTTOM or Gravity.START).apply {
            setMargins(dp(24),0,0,dp(20))
        })
        root.addView(label("Scan the QR code on your PC",14f,600,Color.WHITE).apply {
            setBackgroundColor(0xd9050c10.toInt())
            setPadding(dp(18),dp(10),dp(18),dp(10))
        }, panel(-2,-2,Gravity.TOP or Gravity.CENTER_HORIZONTAL).apply {topMargin=dp(16)})
    }

    private fun transition(next: Int) {
        stage = next
        when(next) {
            1 -> sheet("Local play","Checking your PC","Keep the pairing code open on your PC.","Cancel",{stop()},true)
            2 -> {
                val sas = "%06X".format(Locale.US,NativeLink.read(1))
                sheet("Pairing code",sas,"Check that your PC shows these six characters. Type them on the PC, then confirm here.",
                    "Codes match",{
                        if (stage == 2) {
                            NativeLink.signal(1)
                            transition(3)
                        }
                    },true)
            }
            3 -> sheet("Local play","Waiting for your PC","Finish pairing on your PC and bring the selected game window to the front.",
                "Cancel",{stop()},true)
            4 -> startSurface(NativeLink.read(2))
            5 -> Unit
            else -> stop(when(next) {
                -1 -> "Could not verify the PC. Use the same local network and scan a fresh code."
                -2 -> "The pairing code expired. Request a fresh code on the PC."
                -3 -> "Setup stopped before playback. Check both codes, the selected window and the device memory lock limit."
                -4 -> "The phone did not start its hardware decoder in time."
                else -> "The local session ended. Start a new stream on the PC to reconnect."
            })
        }
    }

    private fun syncProfile(overlay: GameplayHud): Boolean {
        val revision = NativeLink.read(6)
        if (revision <= profileRevision) return true
        val payload = NativeLink.profile() ?: return false
        if (!overlay.applyProfile(payload)) return false
        profileRevision = revision
        NativeLink.profileApplied(revision)
        return true
    }

    private val poll = object : Runnable {
        override fun run() {
            if (!connecting) return
            val value = NativeLink.read(0).toInt()
            if (value != stage && !(stage == 3 && value == 2)) transition(value)
            if (value == 5) {
                if (hud?.let { syncProfile(it) } == false) {
                    stop("Could not apply the PC controls. Check the selected game and pair again.")
                    return
                }
                hud?.setStats(NativeLink.read(3).toInt(),NativeLink.read(4).toInt(),NativeLink.read(5).toInt())
            }
            if (connecting) root.postDelayed(this,if (value == 5) 500L else 70L)
        }
    }

    private fun startSurface(mode: Long) {
        val codec = ((mode ushr 8) and 255).toInt()
        val width = ((mode ushr 16) and 65535).toInt()
        val height = ((mode ushr 32) and 65535).toInt()
        val rate = ((mode ushr 48) and 65535).toInt()
        if (width <= 0 || height <= 0) return stop("The host closed the session.")
        root.removeAllViews()
        val view = SurfaceView(this).apply { setSecure(true) }
        val plane = FrameLayout(this)
        val touch = TouchHotPathInterceptor(this) { result ->
            root.post { if (connecting) stop("Touch input stopped ($result). Start a new stream to reconnect.") }
        }
        val overlay = GameplayHud(this,touch,regular)
        if (!syncProfile(overlay)) return stop("Could not read the PC game profile. Review its controls and pair again.")
        hud = overlay
        plane.addView(view,panel())
        plane.addView(overlay,panel())
        fun size() {
            val scale = minOf(root.width.toFloat()/width,root.height.toFloat()/height)
            if (scale>0) plane.layoutParams = panel((scale*width).roundToInt(),(scale*height).roundToInt())
        }
        root.addView(plane,panel())
        size()
        val controller = VideoSurfaceController(view,codec,width,height,rate,524288,
            onReady = { if (connecting) NativeLink.signal(2) },
            onError = { result ->
                root.post { if (playback != null) stop(if (result == -10)
                    "This device cannot decode the selected mode in hardware. Try a lower resolution or frame rate on your PC."
                    else "Hardware playback stopped ($result). Check the audio and video mode on the PC.") }
            })
        playback = controller
        controller.attach()
    }

    private fun stop(reason: String? = null) {
        val active = connecting
        connecting = false
        stage = 0
        root.removeCallbacks(poll)
        root.keepScreenOn = false
        scanner?.close()
        scanner = null
        playback?.close()
        playback = null
        hud = null
        profileRevision = 0L
        if (active) NativeLink.signal(0)
        home(reason)
    }

    private fun back() {
        if (hud?.closeEditor() == true) return
        if (scanner != null || connecting) stop() else finish()
    }
    @Deprecated("For Android 12 and earlier")
    override fun onBackPressed() = back()
    override fun onResume() {
        super.onResume()
        started = true
        if (intentToScan) {
            intentToScan = false
            startScan()
        }
    }
    override fun onPause() {
        started = false
        if (scanner != null || connecting) stop()
        super.onPause()
    }
}
