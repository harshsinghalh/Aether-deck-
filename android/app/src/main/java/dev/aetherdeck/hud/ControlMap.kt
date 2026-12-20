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
    val visible = BooleanArray(COUNT) { true }
    val keys = Array(COUNT) { "" }
    val captions = names.copyOf()
    var profile: PcProfile? = null
        private set
    var minimal = false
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

    /** Reject the whole update before canceling even one existing pointer. */
    fun accept(bytes: ByteArray, cancelContacts: () -> Unit): Boolean {
        val next = PcProfile.parse(bytes) ?: return false
        val previous = profile
        if (previous != null && (previous.packageName != next.packageName ||
                previous.revision >= next.revision)) return false
        cancelContacts()
        profile = next
        restorePc()
        return true
    }

    fun restorePc() {
        val pc = profile ?: return
        cancel()
        enabled = pc.layout != 0
        minimal = pc.layout == 2
        claw = pc.layout == 3
        size = pc.size / 100f
        opacity = pc.opacity / 100f
        deadzone = pc.deadzone / 100f
        for (i in 0 until COUNT) {
            val slot = pc[i]
            visible[i] = slot != null
            targetX[i] = slot?.x ?: -1
            targetY[i] = slot?.y ?: -1
            val key = slot?.key.orEmpty().trim()
            keys[i] = key
            // Precompute narrow keycaps outside the touch and drawing paths.
            val max = if (i >= FIRST_TRIGGER) 8 else 5
            captions[i] = when {
                key.isEmpty() -> names[i]
                key.length <= max -> key
                else -> key.take(max - 1) + "…"
            }
        }
        // An empty PC layout leaves all local editor slots available, including
        // when switching from the direct-touch preset to Controls.
        if (visible.none { it }) visible.fill(true)
    }

    fun resetTargets() {
        cancel()
        targetX.fill(-1)
        targetY.fill(-1)
        visible.fill(true)
        keys.fill("")
        names.copyInto(captions)
    }

    fun phoneDefaults() {
        resetTargets()
        enabled = true
        minimal = false
        claw = false
        size = 1f
        opacity = 1f
        deadzone = .12f
    }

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
            if (!visible[i]) continue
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
        visible[i] = true
        keys[i] = ""
        captions[i] = names[i]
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
