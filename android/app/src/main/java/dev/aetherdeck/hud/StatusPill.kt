package dev.aetherdeck.hud

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.os.SystemClock
import android.view.View
import android.view.animation.AnimationUtils
import dev.aetherdeck.motion.MotionTier
import dev.aetherdeck.motion.SakugaSpring
import dev.aetherdeck.shaders.Glass

/** A separate display list so telemetry never invalidates the video or control plane. */
internal class StatusPill(context: Context, font: Typeface, private val glass: Glass?) : View(context) {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = Typeface.create(font, 500, false)
        textAlign = Paint.Align.CENTER
        strokeCap = Paint.Cap.ROUND
    }
    private var rtt = ""
    private var rate = ""
    private var frames = ""
    private var level = 0f
    private var authenticated = false
    private val spring = SakugaSpring()
    private var last = 0L
    private var selected = MotionTier.REFINED
    private var effects = false
    var compact = false
        private set

    fun display(rttMs: Int, fps: Int, bitrateBps: Int) {
        authenticated = rttMs >= 0 && fps >= 0 && bitrateBps >= 0
        if (authenticated) {
            rtt = "$rttMs ms"
            frames = "$fps FPS"
            rate = "${bitrateBps / 1_000_000}.${bitrateBps / 100_000 % 10} Mbps"
            level = (bitrateBps / 80000000f).coerceIn(0f, 1f)
        }
        description()
        if (!compact) invalidate()
    }

    fun show(collapsed: Boolean, tier: MotionTier, editing: Boolean) {
        selected = if (editing) tier else MotionTier.ESPORTS
        compact = collapsed
        effects = editing && selected.frequency > 0f
        last = AnimationUtils.currentAnimationTimeMillis()
        spring.moveTo(if (compact) 0f else 1f, selected)
        description()
        invalidate()
    }

    private fun description() {
        contentDescription = if (compact) "Show session status" else if (authenticated)
            "Encrypted session, $rtt, $frames, $rate. HUD settings" else "HUD settings"
    }

    override fun dispatchTouchEvent(event: android.view.MotionEvent): Boolean {
        if (compact && event.actionMasked == android.view.MotionEvent.ACTION_DOWN &&
            kotlin.math.abs(event.x - width * .5f) > width * .13f) return false
        return super.dispatchTouchEvent(event)
    }

    override fun onDraw(canvas: Canvas) {
        val now = AnimationUtils.currentAnimationTimeMillis()
        val moving = spring.step((now - last) * .001f, selected)
        last = now
        val fraction = spring.value.coerceIn(0f, 1.1f)
        val u = width / 328f
        val boxWidth = (64f + 260f * fraction) * u
        val boxHeight = (4f + 32f * fraction) * u
        val top = u * (2f + fraction * 10f)
        val left = (width - boxWidth) * .5f
        paint.style = Paint.Style.FILL
        paint.color = if (compact) 0xcc5cc39d.toInt() else 0xe0050c10.toInt()
        canvas.drawRoundRect(left, top, left+boxWidth, top+boxHeight, boxHeight*.5f, boxHeight*.5f, paint)
        val phase = (SystemClock.uptimeMillis()%5000L) * .001256637f
        val gpu = effects && glass != null && canvas.isHardwareAccelerated
        if (gpu) {
            canvas.save()
            canvas.translate(left,top)
            glass!!.border(canvas,boxWidth,boxHeight,phase)
            canvas.restore()
        } else {
            paint.style = Paint.Style.STROKE
            paint.strokeWidth = 1.2f
            paint.color = 0x8834444b.toInt()
            canvas.drawRoundRect(left,top,left+boxWidth,top+boxHeight,boxHeight*.5f,boxHeight*.5f,paint)
        }
        if (!compact && fraction > .94f) {
            val cy = top + boxHeight*.5f
            paint.style = Paint.Style.FILL
            paint.textSize = 11f*u
            if (authenticated) {
                if (gpu) {
                    canvas.save()
                    canvas.translate(15f*u,cy-8f*u)
                    glass!!.ribbon(canvas,34f*u,16f*u,phase*2f,level)
                    canvas.restore()
                } else {
                    paint.color = 0xff5cc39d.toInt()
                    for (i in 0..6) {
                        val hh = (2f + (if (i == 3) 5f else if (i%2 == 0) 1f else 3f) * level) * u
                        val xx = (18f + i*4f)*u
                        canvas.drawRoundRect(xx,cy-hh,xx+2f*u,cy+hh,u,u,paint)
                    }
                }
                paint.color = 0xff42b883.toInt()
                canvas.drawCircle(60f*u,cy,2.5f*u,paint)
                canvas.drawText(rtt,89f*u,cy+4f*u,paint)
                paint.color = 0xffe6e5e5.toInt()
                canvas.drawText(frames,150f*u,cy+4f*u,paint)
                canvas.drawText(rate,223f*u,cy+4f*u,paint)
                paint.strokeWidth = u
                paint.color = 0x36ffffff
                canvas.drawLine(119f*u,cy-6f*u,119f*u,cy+6f*u,paint)
                canvas.drawLine(182f*u,cy-6f*u,182f*u,cy+6f*u,paint)
                paint.color = 0xff5cc39d.toInt()
                paint.style = Paint.Style.STROKE
                paint.strokeWidth = 1.35f*u
                canvas.drawRoundRect(270f*u,cy-u,280f*u,cy+6f*u,1.8f*u,1.8f*u,paint)
                canvas.drawArc(272f*u,cy-6f*u,278f*u,cy+3f*u,180f,180f,false,paint)
            } else {
                paint.color = 0xffe6e5e5.toInt()
                canvas.drawText("HUD settings",164f*u,cy+4f*u,paint)
            }
            paint.strokeWidth = 1.5f*u
            paint.color = 0xff889092.toInt()
            val dir = if (effects) -1f else 1f
            canvas.drawLine(296f*u,cy-2f*u*dir,300f*u,cy+2f*u*dir,paint)
            canvas.drawLine(300f*u,cy+2f*u*dir,304f*u,cy-2f*u*dir,paint)
        }
        if (moving || gpu) postInvalidateOnAnimation()
    }
}
