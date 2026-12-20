package dev.aetherdeck.motion

import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.sin
import kotlin.math.sqrt

enum class MotionTier(val label: String, internal val frequency: Float, internal val damping: Float) {
    REFINED("Refined", 28f, .83f),
    EXPRESSIVE("Expressive", 25f, .61f),
    MINIMAL("Minimal", 0f, 1f),
    ESPORTS("Esports Zero-VFX", 0f, 1f)
}

/** Analytic damped oscillator. Velocity survives reversals and irregular vsync. */
class SakugaSpring {
    var value = 1f
        private set
    private var velocity = 0f
    private var target = 1f

    fun moveTo(end: Float, tier: MotionTier) {
        target = end
        if (tier.frequency == 0f) settle()
    }

    private fun settle() {
        velocity = 0f
        value = target
    }

    /** True requests precisely one more vsync. */
    fun step(seconds: Float, tier: MotionTier): Boolean {
        if (tier.frequency == 0f || seconds >= .25f) {
            settle()
            return false
        }
        val t = seconds.coerceAtLeast(0f)
        val a = tier.frequency * tier.damping
        val b = tier.frequency * sqrt(1f - tier.damping * tier.damping)
        val start = value - target
        val initial = (velocity + a * start) / b
        val decay = exp(-a * t)
        val s = sin(b * t)
        val c = cos(b * t)
        val offset = decay * (start * c + initial * s)
        velocity = decay * b * (initial * c - start * s) - a * offset
        value = target + offset
        if (abs(offset) < .001f && abs(velocity) < .02f) {
            settle()
            return false
        }
        return true
    }
}
