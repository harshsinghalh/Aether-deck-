package dev.aetherdeck.hud

import kotlin.math.sqrt

/** Geometry and ten-finger ownership are independent of Android and frame rate.
 * A mapped press keeps its first control until the pointer is lifted, including
 * while crossing another control. Unmatched touches pass through unmodified.
 */
internal class ControlMap {
    companion object {
        const val COUNT = 9
        const val STICK = 0
        const val FIRST_TRIGGER = 5
        val names = arrayOf("Stick", "Y", "B", "A", "X", "L2", "L1", "R1", "R2")
        fun packed(x: Int, y: Int) = (y shl 16) or x
    }

    val x = FloatArray(COUNT)
    val y = FloatArray(COUNT)
    val radius = FloatArray(COUNT)
    val owner = IntArray(COUNT) { -1 }
    val targetX = IntArray(COUNT) { -1 }
    val targetY = IntArray(COUNT) { -1 }
    private var width = 1f
    private var height = 1f
    private var startX = 0f
    private var startY = 0f
    var dx = 0f
        private set
    var dy = 0f
        private set
    var unit = 1f
        private set
    var deckSize = 1f
        private set
    var enabled = false
    var claw = false
    var deadzone = .12f
    var size = 1f
    var opacity = 1f

    fun place(w: Int, h: Int) {
        width = (w - 1).coerceAtLeast(1).toFloat()
        height = (h - 1).coerceAtLeast(1).toFloat()
        unit = minOf(w / 768f, h / 400f).coerceAtLeast(.01f)
        deckSize = unit * size.coerceIn(.75f, 1.20f)
        x[0] = unit * 24f + deckSize * 80f
        y[0] = h - unit * 20f - deckSize * 80f
        radius[0] = 64f * deckSize
        val right = w - 24f * unit - 90f * deckSize
        val base = h - (if (claw) 32f else 20f) * unit - 90f * deckSize
        for (i in 1..4) {
            radius[i] = 23f * deckSize
            x[i] = right + (if (i == 2) 51f else if (i == 4) -51f else 0f) * deckSize
            y[i] = base + (if (i == 3) 51f else if (i == 1) -51f else 0f) * deckSize
        }
        for (i in FIRST_TRIGGER until COUNT) {
            radius[i] = if (i == 5 || i == 8) 42f * unit else 32f * unit
            val distance = if (i == 5 || i == 8) 60f * unit else 144f * unit
            x[i] = if (i < 7) distance else w - distance
            y[i] = 31f * unit
        }
    }

    fun controlAt(px: Float, py: Float): Int {
        for (i in 0 until COUNT) {
            val u = px - x[i]
            val v = py - y[i]
            if (i >= FIRST_TRIGGER) {
                if (kotlin.math.abs(u) <= radius[i] && kotlin.math.abs(v) <= 21f * unit) return i
            } else if (u * u + v * v <= radius[i] * radius[i]) return i
        }
        return -1
    }

    fun cancel() {
        owner.fill(-1)
        dx = 0f
        dy = 0f
    }

    fun bind(i: Int, px: Float, py: Float) {
        targetX[i] = norm(px, width)
        targetY[i] = norm(py, height)
    }

    private fun norm(v: Float, extent: Float) = (v / extent * 65535f + .5f).toInt().coerceIn(0, 65535)

    var pressed = -1
        private set
    var changed = false
        private set

    fun map(pointer: Int, action: Int, u: Int, v: Int): Int {
        pressed = -1
        changed = false
        if (action == 3) {
            cancel()
            changed = enabled
            return 0
        }
        if (!enabled || pointer < 0) return packed(u, v)
        val px = width * (u / 65535f)
        val py = height * (v / 65535f)
        var control = -1
        if (action == 0) {
            control = controlAt(px, py)
            if (control < 0 || owner[control] >= 0) return packed(u, v)
            owner[control] = pointer
            changed = true
            pressed = control
            if (control == STICK) {
                startX = px
                startY = py
            }
        } else {
            for (i in 0 until COUNT) if (owner[i] == pointer) {
                control = i
                break
            }
            if (control < 0) return packed(u, v)
        }

        var tx = if (targetX[control] < 0) x[control] else width * (targetX[control] / 65535f)
        var ty = if (targetY[control] < 0) y[control] else height * (targetY[control] / 65535f)
        if (control == STICK) {
            val travel = radius[0] * .62f
            val ax = (px - startX) / travel
            val ay = (py - startY) / travel
            val magnitude = sqrt(ax * ax + ay * ay)
            val threshold = deadzone.coerceIn(0f, .5f)
            val scale = if (magnitude <= threshold) 0f else
                ((magnitude - threshold) / (1f - threshold)).coerceAtMost(1f) / magnitude
            dx = ax * scale
            dy = ay * scale
            tx += dx * travel
            ty += dy * travel
            changed = true
        }
        if (action == 2) {
            owner[control] = -1
            if (control == STICK) {
                dx = 0f
                dy = 0f
            }
            changed = true
        }
        return packed(norm(tx, width), norm(ty, height))
    }
}
