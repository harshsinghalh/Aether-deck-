package dev.aetherdeck.touch;

import android.net.LocalServerSocket;
import android.net.LocalSocket;
import android.os.Looper;
import android.os.Process;
import java.io.DataInputStream;
import java.io.IOException;
import java.security.GeneralSecurityException;
import java.util.Arrays;

/** Single-session process, launched with app_process from an approved local ADB shell. */
public final class Daemon {
    private final Contacts contacts;
    private boolean done;
    private final LocalSocket socket;

    private Daemon(Contacts contacts, LocalSocket socket) {
        this.contacts = contacts;
        this.socket = socket;
    }

    // An incomplete socket read must not postpone the deadline. This thread owns its own timer.
    private synchronized void watch() {
        try {
            while (!done) {
                long now = System.nanoTime();
                if (contacts.expired(now)) break;
                long nanos = contacts.remaining(now);
                wait(nanos / 1_000_000L, (int) (nanos % 1_000_000L));
            }
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
        } finally {
            done = true;
            try { contacts.cancel(); } catch (IOException failed) { System.err.println("Cancellation refused"); }
            try { socket.shutdownInput(); } catch (IOException closed) { /* Reader already closed. */ }
        }
    }

    private void run(DataInputStream in, Forward forward) throws IOException, GeneralSecurityException {
        Thread watch = new Thread(this::watch, "touch-expiry");
        watch.setDaemon(true);
        watch.start();
        byte[] packet = new byte[Contacts.MAX_PACKET + 16];
        try {
            while (true) {
                int n = forward.read(in, packet);
                synchronized (this) {
                    if (done) break;
                    boolean idle = contacts.count == 0;
                    contacts.accept(packet, n, System.nanoTime());
                    if (idle && contacts.count > 0) notifyAll();
                }
            }
        } finally {
            Arrays.fill(packet, (byte) 0);
            synchronized (this) {
                done = true;
                notifyAll();
                contacts.cancel();
            }
        }
    }

    private static Thread startDeadline(LocalServerSocket listener) {
        Thread deadline = new Thread(() -> {
            try {
                Thread.sleep(5000);
                listener.close();
            } catch (IOException | InterruptedException cancelled) {
                Thread.currentThread().interrupt();
            }
        }, "touch-startup");
        deadline.setDaemon(true);
        deadline.start();
        return deadline;
    }

    public static void main(String[] args) throws Exception {
        if (args.length != 3 || !args[0].matches("aetherdeck-[0-9a-f]{32}") ||
            (Process.myUid() != 2000 && Process.myUid() != 0)) throw new SecurityException("Authorized ADB shell required");
        if (Looper.myLooper() == null) Looper.prepare();
        Contacts contacts = new Contacts(Integer.parseInt(args[1]), Integer.parseInt(args[2]), new AndroidSink());
        byte[] secret = new byte[32];
        try (LocalServerSocket listener = new LocalServerSocket(args[0])) {
            new DataInputStream(System.in).readFully(secret);
            // Only the matching parent may keep the process alive past startup.
            Thread deadline = startDeadline(listener);
            try (LocalSocket client = listener.accept()) {
                deadline.interrupt();
                int uid = client.getPeerCredentials().getUid();
                if (uid != 0 && uid != 2000) throw new SecurityException("Unexpected ADB peer");
                client.setSoTimeout(2000);
                DataInputStream in = new DataInputStream(client.getInputStream());
                try (Forward forward = Forward.authenticate(in, client.getOutputStream(), secret)) {
                    Arrays.fill(secret, (byte) 0);
                    client.setSoTimeout(0);
                    new Daemon(contacts, client).run(in, forward);
                }
            }
        } finally {
            Arrays.fill(secret, (byte) 0);
        }
    }
}
