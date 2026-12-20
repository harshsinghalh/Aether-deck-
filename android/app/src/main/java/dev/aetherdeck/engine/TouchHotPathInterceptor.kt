package dev.aetherdeck.engine

import android.content.Context
import android.os.Build
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** Inputs use the Android pointer ID, action 0 down, 1 move, 2 up or 3 cancel.
 * Pack normalized Y in the high word and normalized X in the low word.
 * A cancel has pointer ID -1 and invalidates all assignments. */
fun interface TouchMapper {
    fun map(pointerId: Int, action: Int, xNorm: Int, yNorm: Int): Int
}

/** Place over a matching SurfaceView viewport. Never dispatch raw touches to spectators. */
class TouchHotPathInterceptor(
    context: Context,
    private val onFailure: (Int) -> Unit
) : View(context) {
    var mapper: TouchMapper? = null
    private val buffer = ByteBuffer.allocateDirect(512).order(ByteOrder.LITTLE_ENDIAN)
    private val pointers = IntArray(10) { -1 }
    private val held = LongArray(10)
    private var active = 0
    private var lastUs = 0L
    private var failed = false

    // These refreshes keep stationary contacts alive across the 150 ms watchdog.
    private val refresh = object : Runnable {
        override fun run() {
            if (active > 0 && !failed) {
                val now = SystemClock.uptimeMillis() * 1000L
                if (now - lastUs >= 50_000L) {
                    var count = 0
                    for (i in 0..9) {
                        if (pointers[i] >= 0) buffer.putLong(8 * count++, held[i])
                    }
                    send(count, now, true)
                }
            }
            if (isAttachedToWindow && !failed) postDelayed(this, 50)
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        failed = false
        postDelayed(refresh, 50)
    }

    override fun onDetachedFromWindow() {
        removeCallbacks(refresh)
        cancelContacts()
        super.onDetachedFromWindow()
    }

    private fun lookup(id: Int): Int {
        for (i in 0..9) if (pointers[i] == id) return i
        return -1
    }

    private fun clear() {
        pointers.fill(-1)
        held.fill(0L)
        active = 0
        for (i in 0..9) buffer.putLong(i * 8, 0L)
    }

    private fun send(count: Int, time: Long, movesOnly: Boolean): Boolean {
        val ts = maxOf(time, lastUs)
        val status = NativeBridge.submitTouchFrame(buffer, count, ts)
        if (status == 0) {
            lastUs = ts
            return true
        }
        // MOVE can be superseded by a newer datagram. A missed edge terminates input.
        if (movesOnly && status == -3) return true
        failed = true
        clear()
        mapper?.map(-1, 3, 0, 0)
        onFailure(status)
        return false
    }

    fun cancelContacts() {
        if (active == 0) return
        buffer.putLong(0, 3L shl 8)
        if (send(1, SystemClock.uptimeMillis() * 1000L, false)) {
            mapper?.map(-1, 3, 0, 0)
            clear()
        }
    }

    private fun normalize(value: Float, extent: Int): Int =
        (value * 65535f / (extent - 1).coerceAtLeast(1) + 0.5f).toInt().coerceIn(0, 65535)

    private fun stamp(e: MotionEvent, history: Int): Long {
        return if (Build.VERSION.SDK_INT >= 34) {
            if (history < 0) e.eventTimeNanos / 1000L
            else e.getHistoricalEventTimeNanos(history) / 1000L
        } else {
            if (history < 0) e.eventTime * 1000L
            else e.getHistoricalEventTime(history) * 1000L
        }
    }

    private fun submit(e: MotionEvent, history: Int, changeIndex: Int, action: Int): Boolean {
        val count = e.pointerCount
        for (i in 0 until count) {
            val pointer = e.getPointerId(i)
            val slot = lookup(pointer)
            if (slot < 0) {
                cancelContacts()
                return false
            }
            val kind = if (i == changeIndex) action else 1
            val x = normalize(if (history < 0) e.getX(i) else e.getHistoricalX(i, history), width)
            val y = normalize(if (history < 0) e.getY(i) else e.getHistoricalY(i, history), height)
            val pos = mapper?.map(pointer, kind, x, y) ?: ((y shl 16) or x)
            val pressure = if (history < 0) e.getPressure(i) else e.getHistoricalPressure(i, history)
            val diameter = if (history < 0) e.getTouchMajor(i) else e.getHistoricalTouchMajor(i, history)
            val p = (pressure * 255f + 0.5f).toInt().coerceIn(0, 255)
            val r = (diameter * 0.5f + 0.5f).toInt().coerceIn(0, 255)
            val base = slot.toLong() or ((pos.toLong() and 0xffffffffL) shl 16) or
                (p.toLong() shl 48) or (r.toLong() shl 56)
            buffer.putLong(i * 8, base or (kind.toLong() shl 8))
            held[slot] = base or (1L shl 8)
        }
        return send(count, stamp(e, history), action == 1)
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (failed) return true
        val action = event.actionMasked
        if (action == MotionEvent.ACTION_CANCEL || event.pointerCount > 10 || width < 1 || height < 1) {
            cancelContacts()
            return true
        }
        if (action == MotionEvent.ACTION_DOWN) {
            cancelContacts()
            if (failed) return true
            requestUnbufferedDispatch(event)
        } else if (active == 0) return true
        val index = event.actionIndex
        when (action) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                val slot = lookup(-1)
                if (slot < 0 || event.pointerCount != active + 1) {
                    cancelContacts()
                    return true
                }
                pointers[slot] = event.getPointerId(index)
                active++
                submit(event, -1, index, 0)
            }
            MotionEvent.ACTION_MOVE -> {
                if (event.pointerCount != active) {
                    cancelContacts()
                    return true
                }
                for (h in 0 until event.historySize) if (!submit(event, h, -1, 1)) return true
                submit(event, -1, -1, 1)
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> {
                val slot = lookup(event.getPointerId(index))
                if (slot < 0 || event.pointerCount != active) {
                    cancelContacts()
                    return true
                }
                if (submit(event, -1, index, 2)) {
                    pointers[slot] = -1
                    held[slot] = 0L
                    active--
                    if (active == 0) clear()
                }
            }
        }
        return true
    }
}
