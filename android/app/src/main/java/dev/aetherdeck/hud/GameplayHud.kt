package dev.aetherdeck.hud

import android.content.Context
import android.graphics.Typeface
import android.view.Gravity
import android.widget.FrameLayout
import dev.aetherdeck.engine.TouchHotPathInterceptor
import dev.aetherdeck.engine.TouchMapper
import dev.aetherdeck.motion.MotionTier
import dev.aetherdeck.shaders.Glass
import dev.aetherdeck.ui.LayoutPanel
import kotlinx.coroutines.Dispatchers

/** Match this container to the exact video viewport. Controls provide touch
 * bindings, never fabricated gamepad input. Direct touch is the initial setting.
 * All calls are on the main thread. Statistics must come from a verified peer. */
class GameplayHud(context: Context, private val touch: TouchHotPathInterceptor) :
    FrameLayout(context), TouchMapper {
    private val controls = ControlMap()
    private val glass = Glass.load(context)
    private val font = Typeface.createFromAsset(context.assets, "fonts/Inter.ttf")
    private val deck = ControlDeck(context, controls, font, glass)
    private val pill = StatusPill(context, font, glass)
    private val detents = Detents(this)
    private var tier = MotionTier.REFINED
    private var panel: LayoutPanel? = null
    private var layers: HudComposition? = null

    private fun reconcile(nodes: List<HudNode>) {
        val children = nodes.map { node ->
            when (node) {
                HudNode.INPUT -> touch
                HudNode.DECK -> deck
                HudNode.DRAWER -> checkNotNull(panel)
                HudNode.STATUS -> pill
                HudNode.ROOT -> error("A container cannot be a child of itself")
            }
        }
        for (i in childCount - 1 downTo 0) {
            if (getChildAt(i) !in children) removeViewAt(i)
        }
        children.forEachIndexed { index, view ->
            if (getChildAt(index) !== view) {
                if (view.parent === this) removeView(view)
                addView(view, index)
            }
        }
    }

    private fun render() = layers?.display(controls.enabled, panel != null)
    private val collapse = Runnable {
        if (panel == null && isAttachedToWindow) pill.show(true, tier, false)
    }

    init {
        // Keep each gesture in one plane. A second finger near the pill should
        // never steal part of a previously dispatched ten-pointer gesture.
        isMotionEventSplittingEnabled = false
        touch.mapper = this
        touch.layoutParams = LayoutParams(-1, -1)
        deck.layoutParams = LayoutParams(-1, -1)
        pill.layoutParams = LayoutParams(1, 1, Gravity.TOP or Gravity.CENTER_HORIZONTAL)
        pill.setOnClickListener {
            if (panel != null) closeEditor()
            else if (pill.compact) reveal()
            else openEditor()
        }
        pill.setOnLongClickListener { openEditor(); true }
    }

    /** Apply a validated PC revision on the main thread before the next gesture. */
    fun applyProfile(bytes: ByteArray): Boolean {
        if (!controls.accept(bytes, touch::cancelContacts)) return false
        refreshProfile()
        return true
    }

    private fun refreshProfile() {
        deck.alpha = controls.opacity
        if (width > 0 && height > 0) controls.place(width, height)
        render()
        deck.invalidate()
        panel?.refreshProfile()
        pill.visibility = VISIBLE
    }

    fun setStats(rttMs: Int, fps: Int, bitrateBps: Int) {
        pill.display(rttMs, fps, bitrateBps)
    }

    fun setControlsVisible(visible: Boolean) {
        if (controls.enabled == visible) return
        touch.cancelContacts()
        controls.cancel()
        controls.enabled = visible
        render()
        deck.invalidate()
    }

    private fun reveal() {
        removeCallbacks(collapse)
        pill.show(false,tier,false)
        postDelayed(collapse,3000)
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        layers = HudComposition(Dispatchers.Main.immediate, ::reconcile)
        render()
        detents.refresh()
        reveal()
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (hasWindowFocus) detents.refresh()
        else touch.cancelContacts()
    }

    override fun onDetachedFromWindow() {
        removeCallbacks(collapse)
        touch.cancelContacts()
        controls.cancel()
        layers?.close()
        layers = null
        panel = null
        super.onDetachedFromWindow()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w,h,oldw,oldh)
        touch.cancelContacts()
        controls.place(w,h)
        val lp = pill.layoutParams
        lp.width = (328f * controls.unit).toInt().coerceAtLeast(1)
        lp.height = (54f * controls.unit).toInt().coerceAtLeast(1)
        pill.layoutParams = lp
    }

    override fun map(pointerId: Int, action: Int, xNorm: Int, yNorm: Int): Int {
        val packed = controls.map(pointerId, action, xNorm, yNorm)
        if (controls.pressed >= 0) detents.play(controls.pressed)
        if (controls.changed) deck.invalidate()
        return packed
    }

    fun closeEditor(): Boolean {
        if (panel == null) return false
        pill.visibility = VISIBLE
        panel = null
        render()
        controls.cancel()
        deck.allowEffects = false
        deck.invalidate()
        reveal()
        return true
    }

    private fun openEditor() {
        if (panel != null) return
        touch.cancelContacts()
        removeCallbacks(collapse)
        val settings = LayoutPanel(context, font, controls, tier,
            ::setControlsVisible, ::closeEditor, ::refreshProfile) { motion, aiming ->
            tier = motion
            deck.alpha = controls.opacity
            deck.allowEffects = motion.frequency > 0f
            controls.place(width,height)
            deck.invalidate()
            pill.show(false,tier,true)
            pill.visibility = if (aiming) INVISIBLE else VISIBLE
        }
        panel = settings
        settings.layoutParams = LayoutParams(-1, -1)
        render()
        deck.allowEffects = tier.frequency > 0f
        deck.invalidate()
        pill.show(false,tier,true)
    }
}
