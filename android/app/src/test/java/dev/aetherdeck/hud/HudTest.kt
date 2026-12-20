package dev.aetherdeck.hud

import dev.aetherdeck.motion.MotionTier
import dev.aetherdeck.motion.SakugaSpring
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.random.Random

/** No Android runtime is required. Run after compiling the app, with friend paths. */
fun main() {
    testPcProfile()
    val random = Random(203)
    val map = ControlMap()
    fun norm(v: Float, extent: Int) = (v*65535f/(extent-1)).roundToInt().coerceIn(0,65535)
    for (w in intArrayOf(1280,1920,2340,2400,3200)) {
        val h = if (w < 1600) 720 else 1080
        for (size in floatArrayOf(.75f,1f,1.2f)) {
            map.size = size
            map.place(w,h)
            map.enabled = false
            repeat(50) {
                val u = random.nextInt(65536)
                val v = random.nextInt(65536)
                check(map.map(17,0,u,v)==(v shl 16 or u))
            }
            map.enabled = true
            val ids = intArrayOf(8,42,5,1,21,11,7,3,4)
            for (i in ids.indices) {
                check(map.controlAt(map.x[i],map.y[i]) == i)
                val mapped = map.map(ids[i],0,norm(map.x[i],w),norm(map.y[i],h))
                check(map.pressed == i && map.owner[i]==ids[i])
                check((mapped and 65535)==norm(map.x[i],w))
                check((mapped ushr 16)==norm(map.y[i],h))
            }
            // Tenth, unrelated pointer crossing the deck stays transparent.
            check(map.map(6,0,32768,32768)==0x80008000.toInt())
            check(map.map(6,1,100,200)==(200 shl 16 or 100))
            val ox = norm(map.x[0],w)
            val oy = norm(map.y[0],h)
            check(map.map(ids[0],1,ox+1,oy)==(oy shl 16 or ox))
            map.map(ids[0],1,65535,65535)
            check(abs(map.dx*map.dx+map.dy*map.dy-1f)<.0001f)
            for (i in 1 until ids.size) {
                val retained = map.map(ids[i],1,65535,65535)
                check((retained and 65535)==norm(map.x[i],w))
                check((retained ushr 16)==norm(map.y[i],h))
                map.map(ids[i],2,0,0)
                check(map.owner[i]==-1)
            }
            map.map(-1,3,0,0)
            check(map.owner.all { it == -1 })
            check(map.dx == 0f && map.dy == 0f)
        }
    }
    map.bind(1,1300f,300f)
    val mapped = map.map(7,0,norm(map.x[1],3200),norm(map.y[1],1080))
    check((mapped and 65535) == norm(1300f,3200))
    check((mapped ushr 16) == norm(300f,1080))

    for (tier in MotionTier.entries) {
        for (hz in intArrayOf(60,90,120,144)) {
            val spring = SakugaSpring()
            spring.moveTo(0f,tier)
            if (tier==MotionTier.MINIMAL || tier==MotionTier.ESPORTS) check(spring.value==0f)
            repeat(hz/4) { spring.step(1f/hz,tier) }
            spring.moveTo(1f,tier)
            repeat(hz) { spring.step(1f/hz,tier); check(spring.value.isFinite()) }
            check(spring.value==1f)
            check(!spring.step(.25f,tier))
        }
    }
    println("HUD passed 15 layouts, ten-pointer routing, cancel, target binding and four spring tiers at 60/90/120/144 Hz.")
}
