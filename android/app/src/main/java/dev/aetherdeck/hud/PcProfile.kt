package dev.aetherdeck.hud

/** One authenticated control snapshot. Retained only by this session's HUD.
 * Labels are printable hints. They are never executed as keyboard commands. */
internal class PcProfile private constructor(
    val packageName: String,
    val revision: Long,
    val layout: Int,
    val size: Int,
    val opacity: Int,
    val deadzone: Int,
    private val slots: Array<Binding?>
) {
    class Binding(val x: Int, val y: Int, val key: String)
    operator fun get(index: Int): Binding? = slots[index]

    companion object {
        private const val HEADER = 11
        private const val SLOT = 17
        private val appId = Regex("[A-Za-z][A-Za-z0-9_]*(?:\\.[A-Za-z][A-Za-z0-9_]*)+")

        fun parse(bytes: ByteArray): PcProfile? {
            fun u8(i: Int) = bytes[i].toInt() and 255
            fun u16(i: Int) = u8(i) or (u8(i + 1) shl 8)
            if (bytes.size < HEADER || u8(0) != 7 || u8(1) != 1) return null
            val revision = u16(2).toLong() or (u16(4).toLong() shl 16)
            val len = u8(10)
            if (revision == 0L || len !in 3..128 ||
                bytes.size != HEADER + len + ControlMap.COUNT * SLOT ||
                u8(6) !in 0..3 || u8(7) !in 75..120 ||
                u8(8) !in 35..100 || u8(9) !in 0..50) return null
            val name = String(bytes, HEADER, len, Charsets.US_ASCII)
            if (!appId.matches(name)) return null
            val bindings = arrayOfNulls<Binding>(ControlMap.COUNT)
            for (i in bindings.indices) {
                val offset = HEADER + len + i * SLOT
                val end = offset + SLOT
                when (u8(offset)) {
                    0 -> for (j in offset + 1 until end) if (u8(j) != 0) return null
                    1 -> {
                        val start = offset + 5
                        var stop = start
                        while (stop < end && u8(stop) in 32..126) stop++
                        for (j in stop until end) if (u8(j) != 0) return null
                        val key = String(bytes, start, stop - start, Charsets.US_ASCII)
                        bindings[i] = Binding(u16(offset + 1), u16(offset + 3), key)
                    }
                    else -> return null
                }
            }
            return PcProfile(name, revision, u8(6), u8(7), u8(8), u8(9), bindings)
        }
    }
}
