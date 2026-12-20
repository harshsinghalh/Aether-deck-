package dev.aetherdeck.hud

import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.roundToInt

private fun snapshot(revision: Long, game: String = "com.dts.freefireth", mode: Int = 3): ByteArray {
    val name = game.toByteArray(Charsets.US_ASCII)
    val out = ByteBuffer.allocate(11 + name.size + 9 * 17).order(ByteOrder.LITTLE_ENDIAN)
    out.put(7).put(1).putInt(revision.toInt()).put(mode.toByte())
        .put(85).put(72).put(20).put(name.size.toByte()).put(name)
    fun bind(index: Int, x: Int, y: Int, key: String) {
        out.position(11 + name.size + 17 * index)
        out.put(1).putShort(x.toShort()).putShort(y.toShort()).put(key.toByteArray(Charsets.US_ASCII))
    }
    bind(0, 12345, 54321, "WASD")
    bind(3, 42317, 51502, "Space")
    bind(6, 0, 65535, "")
    bind(8, 65535, 0, "Left Mouse 1")
    return out.array()
}

internal fun testPcProfile() {
    val sample = snapshot(8)
    val app = "com.dts.freefireth"
    val first = 11 + app.length
    val profile = checkNotNull(PcProfile.parse(sample))
    check(profile.packageName == app && profile.revision == 8L)
    check(profile[0]?.key == "WASD" && profile[1] == null && profile[3]?.key == "Space")
    check(profile[6]?.key == "" && profile[8]?.key == "Left Mouse 1")
    for (length in sample.indices) check(PcProfile.parse(sample.copyOf(length)) == null)
    check(PcProfile.parse(sample + 0.toByte()) == null)
    for (id in listOf("a", "1.xy", "a..b", "app.test/", "game", "a." + "b".repeat(127))) {
        check(PcProfile.parse(snapshot(1, id)) == null)
    }
    check(PcProfile.parse(snapshot(0)) == null)
    check(PcProfile.parse(snapshot(1, "a." + "b".repeat(126))) != null)
    for ((at, value) in listOf(
        0 to 6, 1 to 2, 6 to 4, 7 to 74, 7 to 121, 8 to 34, 8 to 101, 9 to 51, 10 to 129,
        11 to 250, first to 2, first + 5 to 31, first + 5 to 127, first + 5 to 128,
        first + 5 to 0, first + 10 to 65, first + 18 to 1, first + 33 to 65
    )) {
        check(PcProfile.parse(sample.copyOf().apply { this[at] = value.toByte() }) == null)
    }

    val map = ControlMap()
    var cancels = 0
    val cancel = { cancels += 1 }
    check(map.accept(sample, cancel))
    sample.fill(0)
    check(map.enabled && map.claw && !map.minimal)
    check(map.size == .85f && map.opacity == .72f && map.deadzone == .2f)
    check(map.targetX[6] == 0 && map.targetY[6] == 65535)
    check(map.captions[6] == "L1" && map.keys[8] == "Left Mouse 1")
    for (width in listOf(1280, 1920, 2400)) {
        val height = if (width == 1280) 720 else 1080
        map.place(width, height)
        fun touch(i: Int) = map.map(9, 0,
            (65535f * map.x[i] / (width - 1)).roundToInt(),
            (65535f * map.y[i] / (height - 1)).roundToInt())
        check(map.controlAt(map.x[1], map.y[1]) == -1)
        check(touch(0) == ControlMap.packed(12345, 54321))
        map.cancel()
        check(touch(8) == ControlMap.packed(65535, 0))
        map.cancel()
        check(touch(3) == ControlMap.packed(42317, 51502))
        check(!map.accept(snapshot(8), cancel))
        check(!map.accept(snapshot(7), cancel))
        check(!map.accept(snapshot(9, "org.other.game"), cancel))
        check(map.owner[3] == 9 && cancels == 1)
        map.cancel()
    }
    map.owner[3] = 9
    check(map.accept(snapshot(9, mode = 2)) {
        check(map.owner[3] == 9 && map.profile?.revision == 8L)
        cancels++
    })
    check(cancels == 2 && map.minimal && !map.claw && map.owner.all { it == -1 })
    map.bind(1, 150f, 250f)
    check(map.visible[1] && map.targetX[1] >= 0)
    map.phoneDefaults()
    check(map.visible.all { it } && map.targetX.all { it == -1 } && map.keys.all { it.isEmpty() })
    map.restorePc()
    check(!map.visible[1] && map.minimal && map.targetX[3] == 42317)
    check(map.accept(snapshot(0xffff_ffffL, mode = 0), cancel))
    check(!map.enabled && map.profile?.revision == 4294967295L)
    check(!map.accept(snapshot(1), cancel))
    check(ControlMap().accept(snapshot(1, "org.other.game", mode = 1), cancel))
    val direct = ControlMap()
    val noSlots = snapshot(1, mode = 0).also { it.fill(0, first) }
    check(direct.accept(noSlots, cancel))
    check(!direct.enabled && direct.visible.all { it } && direct.targetX.all { it == -1 })
    direct.enabled = true
    direct.place(1920, 1080)
    for (i in 0 until ControlMap.COUNT) check(direct.controlAt(direct.x[i], direct.y[i]) == i)
    println("PC profile passed malformed input, revision order, package isolation, remapping, cancel and restore checks.")
}

/** Consume the output of the PC's Rust importer, including its wire encoding. */
fun main() {
    val input = System.`in`.readNBytes(293)
    val map = ControlMap()
    var cancelled = 0
    check(map.accept(input) { cancelled++ })
    check(cancelled == 1 && map.enabled && map.profile?.packageName == "com.dts.freefireth")
    check(map.visible.count { it } == 2)
    check(map.keys[0] == "WASD" && map.keys[1] == "Space")
    check(map.targetX[0] == 13107 && map.targetY[0] == 49151)
    map.place(1920, 1080)
    val press = map.map(3, 0, (map.x[1] * 65535f / 1919).roundToInt(),
        (map.y[1] * 65535f / 1079).roundToInt())
    check(press == ControlMap.packed(55705, 39321))
    println("PC import → wire → Kotlin passed. The HUD mapped Space to 85% X and 60% Y.")
}
