package dev.aetherdeck.shaders

import android.annotation.TargetApi
import android.content.Context
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.RuntimeShader
import android.graphics.Shader
import android.os.Build

/** Separate API-33 code keeps older devices free of RuntimeShader linkage. */
internal interface Glass {
    fun plate(canvas: Canvas, side: Float, radius: Float, dx: Float, dy: Float, pressed: Float)
    fun ribbon(canvas: Canvas, w: Float, h: Float, phase: Float, level: Float)
    fun border(canvas: Canvas, w: Float, h: Float, phase: Float)

    companion object {
        fun load(context: Context): Glass? {
            if (Build.VERSION.SDK_INT < 33) return null
            return try {
                GpuGlass(context)
            } catch (_: IllegalArgumentException) {
                // Vendor shader compilation failed. Use the API 29 Canvas path.
                null
            }
        }
    }
}

@TargetApi(33)
private class GpuGlass(context: Context) : Glass {
    private fun asset(context: Context, name: String) =
        context.assets.open("shaders/$name.agsl").bufferedReader().use { RuntimeShader(it.readText()) }
    private val lens = asset(context, "liquid_glass_lens")
    private val beam = asset(context, "border_beam")
    private val helix = asset(context, "helix_ribbon")
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)

    init {
        val extent = context.resources.displayMetrics.density * 160f
        lens.setInputShader("backdrop", LinearGradient(
            0f, 0f, extent * .8f, extent, intArrayOf(0xffaeb8ba.toInt(),
                0xff10181b.toInt(), 0xff050c10.toInt()), floatArrayOf(0f,.44f,1f), Shader.TileMode.CLAMP
        ))
    }

    private fun draw(canvas: Canvas, shader: RuntimeShader, w: Float, h: Float) {
        shader.setFloatUniform("size", w, h)
        paint.shader = shader
        canvas.drawRect(0f, 0f, w, h, paint)
    }

    override fun plate(canvas: Canvas, side: Float, radius: Float, dx: Float, dy: Float, pressed: Float) {
        lens.setFloatUniform("radius", radius)
        lens.setFloatUniform("deflection", dx, dy)
        lens.setFloatUniform("press", pressed)
        draw(canvas, lens, side, side)
    }

    override fun ribbon(canvas: Canvas, w: Float, h: Float, phase: Float, level: Float) {
        helix.setFloatUniform("phase", phase)
        helix.setFloatUniform("level", level)
        draw(canvas, helix, w, h)
    }

    override fun border(canvas: Canvas, w: Float, h: Float, phase: Float) {
        beam.setFloatUniform("phase", phase)
        beam.setFloatUniform("radius", h * .5f)
        draw(canvas, beam, w, h)
    }
}
