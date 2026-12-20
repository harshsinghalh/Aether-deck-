package dev.aetherdeck.touch;

import java.io.IOException;
import java.util.ArrayList;
import java.util.List;

final class ContactsTest {
    private static void check(boolean ok) {
        if (!ok) throw new AssertionError();
    }
    private static byte[] packet(int kind, int... ids) {
        byte[] p = new byte[20 + ids.length * 8];
        p[0] = 0x7d;
        p[1] = (byte) 0xae;
        p[2] = 1;
        p[3] = 0x10;
        p[4] = (byte) (kind == 1 ? 0 : 4);
        p[18] = (byte) (ids.length * 8);
        for (int i = 0; i < ids.length; i++) {
            int base = 20 + i * 8;
            p[base] = (byte) ids[i];
            p[base + 1] = (byte) kind;
            p[base + 2] = p[base + 3] = (byte) 255;
            p[base + 5] = (byte) 128;
            p[base + 6] = (byte) 190;
            p[base + 7] = (byte) 25;
        }
        return p;
    }
    private static void invalid(Contacts c, byte[] p) throws Exception {
        try { c.accept(p, p.length, 1); }
        catch (IOException expected) { return; }
        throw new AssertionError("Malformed frame accepted");
    }
    public static void main(String[] args) throws Exception {
        List<Integer> actions = new ArrayList<>();
        Contacts c = new Contacts(2400, 1080, (state, action) -> {
            check(state.count > 0 && state.count <= 10);
            for (int i=0; i<state.count; i++) {
                int id = state.ids[i];
                check(state.x[id] == 2399 && state.y[id] == 540);
                check(state.pressure[id] == 190 && state.major[id] == 25);
            }
            actions.add(action);
        });
        invalid(c, packet(0, 0, 0));
        invalid(c, packet(0, 3, 10));
        invalid(c, packet(0));
        invalid(c, packet(2, 3));
        check(actions.isEmpty());
        int[] all = {7, 0, 8, 6, 5, 1, 2, 3, 9, 4};
        c.accept(packet(0, all), 100, 0);
        check(c.count == 10 && actions.get(0) == Contacts.DOWN);
        for (int i=1; i<10; ++i) check(actions.get(i) == (Contacts.POINTER_DOWN | (i << 8)));
        c.accept(packet(1, all), 100, 1);
        check(actions.size() == 11 && actions.get(10) == Contacts.MOVE);
        invalid(c, packet(2, 0, 0));
        invalid(c, packet(0, 7));
        invalid(c, packet(3, 0, 1));
        byte[] wrong = packet(1, all);
        wrong[4] = 4;
        invalid(c, wrong);
        check(actions.size() == 11 && c.count == 10);
        c.accept(packet(2, 8), 28, 2);
        check(actions.get(11) == (Contacts.POINTER_UP | (2 << 8)) && c.ids[2] == 6);
        c.accept(packet(0, 8), 28, 3);
        check(c.ids[9] == 8);
        c.accept(packet(2, all), 100, 4);
        check(c.count == 0 && actions.get(actions.size()-1) == Contacts.UP);
        c.accept(packet(0, all), 100, 5);
        check(!c.expired(150000005) && c.expired(150000006));
        try {
            c.accept(packet(1, all), 100, 150000006);
            throw new AssertionError("Late move accepted");
        } catch (IOException expected) {
            check(c.count == 0 && actions.get(actions.size()-1) == Contacts.CANCEL);
        }
        int before = actions.size();
        c.cancel();
        check(actions.size() == before);
        c.accept(packet(0, all), 100, 150000007);
        c.accept(packet(3, 5), 28, 150000008);
        check(c.count == 0 && actions.get(actions.size()-1) == Contacts.CANCEL);
        System.out.println("Guest contact state, atomic validation, order and expiry checks passed");
    }
}
