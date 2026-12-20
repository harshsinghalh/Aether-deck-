package dev.aetherdeck.touch;

import android.os.SystemClock;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.MotionEvent;
import java.io.IOException;
import java.lang.reflect.Method;

/** Uses the emulator's already-authorized shell identity. Never changes permissions. */
final class AndroidSink implements Contacts.Sink {
    private final MotionEvent.PointerProperties[] properties = new MotionEvent.PointerProperties[Contacts.LIMIT];
    private final MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[Contacts.LIMIT];
    private final Object manager;
    private final Method inject;
    private long downTime;

    AndroidSink() throws ReflectiveOperationException {
        Class<?> type;
        try {
            type = Class.forName("android.hardware.input.InputManagerGlobal");
        } catch (ClassNotFoundException older) {
            type = Class.forName("android.hardware.input.InputManager");
        }
        manager = type.getMethod("getInstance").invoke(null);
        inject = type.getMethod("injectInputEvent", InputEvent.class, int.class);
        for (int i = 0; i < Contacts.LIMIT; ++i) {
            properties[i] = new MotionEvent.PointerProperties();
            properties[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            coords[i] = new MotionEvent.PointerCoords();
        }
    }
    @Override public void emit(Contacts state, int action) throws IOException {
        long now = SystemClock.uptimeMillis();
        if (action == MotionEvent.ACTION_DOWN) downTime = now;
        for (int i = 0; i < state.count; ++i) {
            int id = state.ids[i];
            properties[i].id = id;
            MotionEvent.PointerCoords pt = coords[i];
            pt.x = state.x[id];
            pt.y = state.y[id];
            pt.pressure = state.pressure[id] / 255f;
            pt.touchMajor = pt.touchMinor = 2f * state.major[id];
            pt.size = state.major[id] / 255f;
        }
        MotionEvent event = MotionEvent.obtain(downTime, now, action, state.count, properties,
            coords, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        try {
            // ASYNC mode. A false return, signature mismatch or denial ends this session.
            if (!Boolean.TRUE.equals(inject.invoke(manager, event, 0))) throw new IOException("Input refused");
        } catch (ReflectiveOperationException e) {
            throw new IOException("Input API unavailable", e);
        } finally {
            event.recycle();
        }
    }
}
