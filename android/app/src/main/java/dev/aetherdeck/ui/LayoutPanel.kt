package dev.aetherdeck.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.TextView
import dev.aetherdeck.hud.ControlMap
import dev.aetherdeck.motion.MotionTier

/** The drawer owns the entire gesture until dismissed. During binding, the
 * pointer is a local positioning cursor and is never transmitted to the host. */
internal class LayoutPanel(
    context: Context, private val font: Typeface, private val model: ControlMap,
    initialMotion: MotionTier,
    private val visible: (Boolean) -> Unit, private val close: () -> Boolean,
    private val refresh: () -> Unit,
    private val update: (MotionTier, Boolean) -> Unit
) : FrameLayout(context) {
    private val unit = model.unit
    private var selected = -1
    private var motion = initialMotion
    private val outer = ScrollView(context)
    private val body = LinearLayout(context)
    private val tip = label("",12)
    private val cursor = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xff5cc39d.toInt()
        style = Paint.Style.STROKE
        strokeWidth = unit*2f
    }
    private var active = false
    private val refreshBindings = Runnable { bind() }
    private var cx = 0f
    private var cy = 0f
    private fun px(v: Int) = (unit*v + .5f).toInt()
    private fun shape(fill: Int, border: Int, radius: Int) = GradientDrawable().apply {
        setColor(fill)
        cornerRadius = radius*unit
        setStroke(1,border)
    }
    private fun label(title: String, size: Int = 11) = TextView(context).apply {
        typeface = Typeface.create(font,500,false)
        text = title
        setTextColor(0xffe6e5e5.toInt())
        setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX,size*unit)
        gravity = Gravity.CENTER
    }
    private fun row(): LinearLayout {
        val bar = LinearLayout(context)
        bar.gravity = Gravity.CENTER
        body.addView(bar,LinearLayout.LayoutParams(-1,px(38)))
        return bar
    }
    private fun button(bar: LinearLayout, title: String, on: Boolean = false, action: () -> Unit) {
        val view = label(title, if ('\n' in title) 10 else 11)
        view.maxLines = if ('\n' in title) 2 else 1
        view.ellipsize = TextUtils.TruncateAt.END
        view.includeFontPadding = false
        view.background = shape(if (on) 0xfff4f4f4.toInt() else 0xff192023.toInt(),0xff30383b.toInt(),10)
        if (on) view.setTextColor(0xff111111.toInt())
        view.isSelected = on
        view.setOnClickListener { action() }
        bar.addView(view,LinearLayout.LayoutParams(0,px(32),1f).apply { setMargins(px(2),0,px(2),0) })
    }

    private fun range(name: String, start: Int, min: Int, max: Int, choose: (Int) -> Unit) {
        val bar = row()
        val value = label("$name  $start%")
        value.gravity = Gravity.CENTER_VERTICAL
        val seek = SeekBar(context)
        seek.min = min
        seek.max = max
        seek.progress = start
        seek.contentDescription = name
        seek.progressTintList = android.content.res.ColorStateList.valueOf(0xff5cc39d.toInt())
        seek.thumbTintList = android.content.res.ColorStateList.valueOf(0xfff1f1f1.toInt())
        seek.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
            override fun onProgressChanged(bar: SeekBar, progress: Int, fromUser: Boolean) {
                if (!fromUser) return
                choose(progress)
                value.text = "$name  $progress%"
                update(motion,false)
            }
            override fun onStartTrackingTouch(bar: SeekBar) { value.isSelected = true }
            override fun onStopTrackingTouch(bar: SeekBar) { value.isSelected = false }
        })
        bar.addView(value,px(112),-1)
        bar.addView(seek,LinearLayout.LayoutParams(0,-1,1f))
    }

    init {
        setWillNotDraw(false)
        isClickable = true
        setOnClickListener { close() }
        outer.background = shape(0xf012181b.toInt(),0x5543545b,20)
        outer.isClickable = true
        body.orientation = LinearLayout.VERTICAL
        body.isClickable = true
        body.setPadding(px(14),px(12),px(14),px(12))
        outer.addView(body,LayoutParams(-1,-2))
        addView(outer,LayoutParams(px(342),-2,Gravity.TOP or Gravity.CENTER_HORIZONTAL).apply {
            topMargin = px(58)
            bottomMargin = px(10)
        })
        tip.background = shape(0xf0050c10.toInt(),0x885cc39d.toInt(),16)
        tip.visibility = GONE
        addView(tip,LayoutParams(px(340),px(38),Gravity.TOP or Gravity.CENTER_HORIZONTAL).apply {
            topMargin = px(10)
        })
        build()
    }

    /** A host update also cancels any local drag that was still aiming. */
    fun refreshProfile() {
        removeCallbacks(refreshBindings)
        selected = -1
        active = false
        tip.visibility = GONE
        outer.visibility = VISIBLE
        outer.scrollTo(0, 0)
        build()
        invalidate()
    }

    private fun build() {
        body.removeAllViews()
        model.profile?.let { profile ->
            body.addView(label("PC  ·  r${profile.revision}    ${profile.packageName}", 11).apply {
                setTextColor(0xff5cc39d.toInt())
                setSingleLine()
                ellipsize = TextUtils.TruncateAt.MIDDLE
            }, -1, px(23))
        }
        val modes = row()
        button(modes,"Direct touch",!model.enabled) { visible(false); build() }
        button(modes,"Controls",model.enabled) { visible(true); build() }
        button(modes,"Done") { close() }
        if (model.enabled) {
            val layouts = row()
            button(layouts,"Battle Mode",!model.minimal && !model.claw) { layout(false,false) }
            button(layouts,"Minimal",model.minimal) { layout(true,false) }
            button(layouts,"Claw Pro",model.claw) { layout(false,true) }
            range("Size",(model.size*100f+.5f).toInt(),75,120) { model.size = it*.01f }
            range("Opacity",(model.opacity*100f+.5f).toInt(),35,100) { model.opacity = it*.01f }
            range("Deadzone",(model.deadzone*100f+.5f).toInt(),0,50) { model.deadzone = it*.01f }
            val bindings = row()
            button(bindings,"Bind targets") { bind() }
            button(bindings,"Reset targets") {
                model.resetTargets()
                update(motion, false)
                bind()
            }
        }
        if (model.profile != null) {
            val presets = row()
            button(presets, "Phone layout") { model.phoneDefaults(); refresh() }
            button(presets, "Restore PC layout") { model.restorePc(); refresh() }
        }
        val motionRow = row()
        button(motionRow,"Motion    ${motion.label}") {
            motion = MotionTier.entries[(motion.ordinal+1)%MotionTier.entries.size]
            update(motion,false)
            build()
        }
    }

    private fun layout(light: Boolean, claw: Boolean) {
        model.minimal = light
        model.claw = claw
        update(motion,false)
        build()
    }

    private fun targetLabel(index: Int): String {
        val control = ControlMap.names[index]
        val key = model.keys[index]
        val title = if (key.isBlank()) control else "$control · $key"
        val x = model.targetX[index]
        val y = model.targetY[index]
        if (x < 0 || y < 0) return title
        fun percent(n: Int) = (n * 100 + 32767) / 65535
        return "$title\n${percent(x)}%   ${percent(y)}%"
    }

    private fun bind() {
        body.removeAllViews()
        body.addView(label("Choose a control, then drag to its game target",12),-1,px(38))
        for (group in 0..2) {
            val bar = row()
            for (col in 0..2) {
                val i = group*3+col
                button(bar,targetLabel(i),model.targetX[i] >= 0) {
                    selected = i
                    tip.text = "Release at the target for ${ControlMap.names[i]}"
                    tip.visibility = VISIBLE
                    outer.visibility = INVISIBLE
                    update(motion,true)
                }
            }
        }
        button(row(),"Back to controls") { build() }
    }

    override fun onDraw(canvas: Canvas) {
        if (!active) return
        val r = 16f*unit
        canvas.drawCircle(cx,cy,r,cursor)
        canvas.drawLine(cx-r,cy,cx+r,cy,cursor)
        canvas.drawLine(cx,cy-r,cx,cy+r,cursor)
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (selected < 0) return super.onTouchEvent(event)
        cx = event.x
        cy = event.y
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> active = true
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                if (event.actionMasked == MotionEvent.ACTION_UP && active) model.bind(selected,cx,cy)
                active = false
                selected = -1
                outer.visibility = VISIBLE
                tip.visibility = GONE
                update(motion,false)
                // Rebuild outside the pointer callback.
                post(refreshBindings)
            }
        }
        invalidate()
        return true
    }
}
