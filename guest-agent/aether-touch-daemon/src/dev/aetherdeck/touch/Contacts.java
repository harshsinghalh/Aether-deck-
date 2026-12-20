package dev.aetherdeck.touch;

import java.io.IOException;

/** Pure-Java v1 reader and Android action sequencer. All callbacks are synchronous. */
final class Contacts {
    static final int DOWN = 0, UP = 1, MOVE = 2, CANCEL = 3, POINTER_DOWN = 5, POINTER_UP = 6;
    static final int HEADER = 20, LIMIT = 10, MAX_PACKET = HEADER + 8 * LIMIT;
    static final long STALL_NS = 150_000_000L;
    interface Sink {
        void emit(Contacts state, int action) throws IOException;
    }

    final int[] ids = new int[LIMIT];
    final int[] x = new int[LIMIT], y = new int[LIMIT];
    final int[] pressure = new int[LIMIT], major = new int[LIMIT];
    private final int width, height;
    private final Sink sink;
    int count;
    private int active;
    private long last;

    Contacts(int width, int height, Sink sink) {
        if (width <= 0 || height <= 0 || width > 65535 || height > 65535) {
            throw new IllegalArgumentException("Invalid display dimensions");
        }
        this.width = width;
        this.height = height;
        this.sink = sink;
    }

    private static int u16(byte[] p, int i) {
        return (p[i] & 255) | ((p[i + 1] & 255) << 8);
    }
    static int payloadLength(byte[] p) throws IOException {
        if (p.length < HEADER || u16(p, 0) != 0xae7d || p[2] != 1 || p[3] != 0x10) {
            throw new IOException("Invalid touch header");
        }
        int n = u16(p, 18);
        if (n == 0 || n > LIMIT * 8 || n % 8 != 0) throw new IOException("Invalid touch length");
        return n;
    }
    private static int pixel(int value, int extent) {
        return (int) ((value * (extent - 1L) + 32767L) / 65535L);
    }

    // Read and validate the whole batch before the first platform event.
    void accept(byte[] p, int size, long now) throws IOException {
        if (size != HEADER + payloadLength(p) || size > p.length) throw new IOException("Truncated frame");
        if (expired(now)) {
            cancel();
            throw new IOException("Input heartbeat expired");
        }
        int seen = 0;
        boolean edge = false;
        for (int i = HEADER; i < size; i += 8) {
            int id = p[i] & 255, kind = p[i + 1] & 255;
            if (id >= LIMIT || kind > 3 || (seen & (1 << id)) != 0 ||
                (kind == 3 ? size != HEADER + 8 : ((active & (1 << id)) == 0) != (kind == 0))) {
                throw new IOException("Invalid contact transition");
            }
            seen |= 1 << id;
            edge |= kind != 1;
        }
        if (u16(p, 4) != (edge ? 4 : 0)) throw new IOException("Invalid touch flags");
        last = now;
        boolean moved = false;
        for (int i = HEADER; i < size; i += 8) {
            int id = p[i] & 255, kind = p[i + 1] & 255;
            if (kind == 3) {
                cancel();
                return;
            }
            x[id] = pixel(u16(p, i + 2), width);
            y[id] = pixel(u16(p, i + 4), height);
            pressure[id] = p[i + 6] & 255;
            major[id] = p[i + 7] & 255;
            if (kind == 0) {
                ids[count++] = id;
                active |= 1 << id;
                sink.emit(this, count == 1 ? DOWN : POINTER_DOWN | ((count - 1) << 8));
                moved = false;
            } else if (kind == 2) {
                int index = 0;
                while (ids[index] != id) ++index;
                sink.emit(this, count == 1 ? UP : POINTER_UP | (index << 8));
                --count;
                System.arraycopy(ids, index + 1, ids, index, count - index);
                active &= ~(1 << id);
                moved = false;
            } else {
                moved = true;
            }
        }
        if (moved) sink.emit(this, MOVE);
    }
    boolean expired(long now) { return count != 0 && now - last > STALL_NS; }
    long remaining(long now) { return count == 0 ? 0 : Math.max(1L, STALL_NS - (now - last)); }
    void cancel() throws IOException {
        if (count == 0) return;
        try {
            sink.emit(this, CANCEL);
        } finally {
            count = active = 0;
        }
    }
}
