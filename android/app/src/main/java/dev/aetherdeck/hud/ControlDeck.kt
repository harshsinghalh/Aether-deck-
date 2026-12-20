package dev.aetherdeck.hud

import android.content.Context
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.Shader
import android.graphics.Typeface
import android.view.View
import dev.aetherdeck.shaders.Glass

internal class ControlDeck(
    context: Context, val controls: ControlMap, font: Typeface, private val glass: Glass?
) : View(context) {
    private val face = Paint(Paint.ANTI_ALIAS_FLAG)
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create(font, 600, false)
    }
    private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = .85f
    }
    private val plate = LinearGradient(-72f,-72f,64f,82f,
        intArrayOf(0x32ffffff,0x6810181b,0xa8050c10.toInt()), floatArrayOf(0f,.44f,1f), Shader.TileMode.CLAMP)
    private val metal = LinearGradient(-17f,-21f,17f,20f,
        intArrayOf(0x9fdce4e8.toInt(),0xbb38444a.toInt(),0xf510161a.toInt()),
        floatArrayOf(0f,.48f,1f), Shader.TileMode.CLAMP)
    private val well = RadialGradient(17f,17f,70f,
        intArrayOf(0xab222e34.toInt(),0xe0090e11.toInt(),0xf504080a.toInt()),
        floatArrayOf(0f,.72f,1f), Shader.TileMode.CLAMP)
    private val dish = RadialGradient(8f,8f,29f,
        intArrayOf(0xae54626a.toInt(),0xeb161e22.toInt(),0xfa0a0e11.toInt()),
        floatArrayOf(0f,.55f,1f), Shader.TileMode.CLAMP)
    private val button = RadialGradient(-8f,-10f,30f,
        intArrayOf(0x8cb0babf.toInt(),0xe41c262c.toInt(),0xf00a1013.toInt()),
        floatArrayOf(0f,.46f,1f), Shader.TileMode.CLAMP)
    private val pressed = RadialGradient(0f,0f,24f,0xb81268c8.toInt(),0xfa0c161c.toInt(),Shader.TileMode.CLAMP)
    private val trigger = LinearGradient(-26f,-21f,22f,24f,
        intArrayOf(0x55ffffff,0x9810181b.toInt(),0xc0050c10.toInt()),
        floatArrayOf(0f,.48f,1f),Shader.TileMode.CLAMP)
    private val shine = LinearGradient(-50f,-38f,50f,38f,0x99ffffff.toInt(),0x4802060a,Shader.TileMode.CLAMP)
    private val shadow = RadialGradient(0f,0f,35f,0xbb02060a.toInt(),0x0002060a,Shader.TileMode.CLAMP)
    private val minimal get() = controls.minimal
    var allowEffects = false

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        controls.place(w,h)
    }

    override fun onDraw(canvas: Canvas) {
        if (!controls.enabled) return
        if (controls.visible[0]) deck(canvas,controls.x[0],controls.y[0],80f,true)
        if (controls.visible[1] || controls.visible[2] || controls.visible[3] || controls.visible[4])
            deck(canvas,controls.x[1],controls.y[2],90f,false)
        for (i in 1..4) {
            if (!controls.visible[i]) continue
            canvas.save()
            canvas.translate(controls.x[i],controls.y[i])
            canvas.scale(controls.deckSize,controls.deckSize)
            val down = controls.owner[i] >= 0
            if (down) {
                canvas.translate(0f,2f)
                canvas.scale(.95f,.95f)
            }
            face.shader = shadow
            canvas.drawCircle(if (down) 1f else 5f,if (down) 3f else 9f,35f,face)
            face.shader = metal
            canvas.drawCircle(0f,0f,23f,face)
            line.shader = shine
            canvas.drawCircle(0f,0f,22.6f,line)
            face.shader = if (down) pressed else button
            canvas.drawCircle(0f,0f,20f,face)
            ink.color = if (down) -1 else 0xffe6e5e5.toInt()
            caption(canvas, i, 13f, 35f)
            canvas.restore()
        }

        for (i in ControlMap.FIRST_TRIGGER until ControlMap.COUNT) {
            if (!controls.visible[i]) continue
            val down = controls.owner[i] >= 0
            val w = controls.radius[i] / controls.unit
            canvas.save()
            canvas.translate(controls.x[i],controls.y[i])
            canvas.scale(controls.unit,controls.unit)
            if (down) {
                canvas.translate(0f,2f)
                canvas.scale(.97f,.97f)
            }
            face.shader = null
            face.color = 0x5502060a
            canvas.drawRoundRect(-w,-15f,w,if (down) 18f else 21f,16f,16f,face)
            face.shader = if (down) pressed else trigger
            canvas.drawRoundRect(-w,-17f,w,17f,16f,16f,face)
            line.shader = if (down) null else shine
            line.color = 0xff5cc39d.toInt()
            canvas.drawRoundRect(-w,-17f,w,17f,16f,16f,line)
            line.shader = null
            line.color = 0x25ffffff
            canvas.drawRoundRect(-w+3f,-14f,w-3f,14f,13f,13f,line)
            ink.color = 0xffe6e5e5.toInt()
            caption(canvas, i, 11f, 2f * w - 12f)
            canvas.restore()
        }
    }

    private fun caption(canvas: Canvas, index: Int, size: Float, available: Float) {
        val text = controls.captions[index]
        ink.textSize = size
        val width = ink.measureText(text)
        if (width > available) ink.textSize = size * available / width
        canvas.drawText(text, 0f, ink.textSize * .36f, ink)
    }

    private fun deck(canvas: Canvas, x: Float, y: Float, half: Float, stick: Boolean) {
        canvas.save()
        canvas.translate(x,y)
        val scale = controls.deckSize
        val r = 44f
        if (allowEffects && !minimal && glass != null && canvas.isHardwareAccelerated) {
            val side = half*2f*scale
            canvas.save()
            canvas.translate(-half*scale,-half*scale)
            glass.plate(canvas,side,r*scale,controls.dx,controls.dy,if (stick && controls.owner[0]>=0) 1f else 0f)
            canvas.restore()
        }
        canvas.scale(scale,scale)
        if (!allowEffects || minimal || glass == null || !canvas.isHardwareAccelerated) {
            face.shader = if (minimal) null else plate
            face.color = 0xff0c1214.toInt()
            face.alpha = if (minimal) 56 else 255
            canvas.drawRoundRect(-half,-half,half,half,r,r,face)
            face.alpha = 255
            line.shader = shine
            canvas.drawRoundRect(-half,-half,half,half,r,r,line)
            line.shader = null
            line.color = 0x18ffffff
            val inset = half-5f
            canvas.drawRoundRect(-inset,-inset,inset,inset,r-5f,r-5f,line)
        }
        if (stick) drawStick(canvas)
        canvas.restore()
    }

    private fun drawStick(canvas: Canvas) {
        face.shader = metal
        canvas.drawCircle(0f,0f,64f,face)
        line.shader = shine
        canvas.drawCircle(0f,0f,63.5f,line)
        face.shader = well
        canvas.drawCircle(0f,0f,56f,face)
        line.shader = null
        line.color = 0x36ffffff
        for (i in 0 until 36) {
            canvas.drawLine(0f,-46f,0f,if (i%9==0) -51f else -48f,line)
            canvas.rotate(10f)
        }
        val dx = controls.dx
        val dy = controls.dy
        canvas.translate(24f*dx,24f*dy)
        face.shader = shadow
        canvas.drawCircle(4f-4f*dx,8f-5f*dy,36f,face)
        face.shader = metal
        canvas.drawCircle(0f,0f,31.5f,face)
        line.shader = shine
        canvas.drawCircle(0f,0f,31f,line)
        canvas.translate(-1.5f*dx,-1.5f*dy)
        face.shader = dish
        canvas.drawCircle(0f,0f,27f,face)
        line.shader = null
        line.color = 0x1effffff
        if (controls.keys[0].isEmpty()) {
            canvas.drawCircle(0f,0f,11.9f,line)
        } else {
            ink.color = 0xffe6e5e5.toInt()
            caption(canvas, 0, 11f, 43f)
        }
    }
}
