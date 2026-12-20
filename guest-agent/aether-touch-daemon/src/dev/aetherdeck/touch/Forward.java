package dev.aetherdeck.touch;

import java.io.DataInputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.Arrays;
import javax.crypto.Cipher;
import javax.crypto.Mac;
import javax.crypto.spec.IvParameterSpec;
import javax.crypto.spec.SecretKeySpec;

/** Independent keys for the local ADB hop. Any framing, order or tag error closes the session. */
final class Forward implements AutoCloseable {
    private static final byte[] LABEL = "AetherDeck/1 guest".getBytes(StandardCharsets.US_ASCII);
    private final byte[] nonce = new byte[12];
    private final ByteBuffer counters = ByteBuffer.wrap(nonce);
    private final byte[] sealed = new byte[Contacts.MAX_PACKET + 16];
    private final Cipher cipher;
    private byte[] key;
    private int epoch;
    private long sequence;
    private long bytes;

    private Forward(byte[] key, Cipher cipher) {
        this.key = key;
        this.cipher = cipher;
    }

    static Forward authenticate(DataInputStream in, OutputStream out, byte[] secret)
            throws IOException, GeneralSecurityException {
        byte[] random = new byte[32], received = new byte[32];
        in.readFully(random);
        Mac mac = Mac.getInstance("HmacSHA256");
        mac.init(new SecretKeySpec(secret, "HmacSHA256"));
        mac.update((byte) 0);
        out.write(mac.doFinal(random));
        out.flush();
        in.readFully(received);
        mac.update((byte) 1);
        if (!MessageDigest.isEqual(received, mac.doFinal(random))) throw new IOException("Forward authentication denied");
        Cipher cipher;
        try {
            cipher = Cipher.getInstance("ChaCha20-Poly1305");
        } catch (NoSuchAlgorithmException provider) {
            cipher = Cipher.getInstance("ChaCha20/Poly1305/NoPadding");
        }
        mac.update((byte) 4);
        out.write(mac.doFinal(random));
        out.flush();
        mac.update((byte) 2);
        return new Forward(mac.doFinal(random), cipher);
    }

    int read(DataInputStream in, byte[] packet) throws IOException, GeneralSecurityException {
        int len = in.readUnsignedShort();
        int body = len - 28;
        if (body < Contacts.HEADER + 8 || body > Contacts.MAX_PACKET) throw new IOException("Invalid record");
        in.readFully(nonce);
        int incoming = counters.getInt(0);
        if (incoming == epoch + 1 && incoming != 0) {
            Mac mac = Mac.getInstance("HmacSHA256");
            mac.init(new SecretKeySpec(key, "HmacSHA256"));
            mac.update((byte) 3);
            mac.update(nonce, 0, 4);
            Arrays.fill(key, (byte) 0);
            key = mac.doFinal();
            epoch = incoming;
            sequence = 0;
            bytes = 0;
        }
        if (incoming != epoch || counters.getLong(4) != sequence || bytes + len + 2 > 100_000_000L)
            throw new IOException("Unexpected record counter");
        // The wire tag precedes the ciphertext. JCA expects it at the end.
        in.readFully(sealed, body, 16);
        in.readFully(sealed, 0, body);
        cipher.init(Cipher.DECRYPT_MODE, new SecretKeySpec(key, "ChaCha20"), new IvParameterSpec(nonce));
        cipher.updateAAD(LABEL);
        int count = cipher.doFinal(sealed, 0, body + 16, packet, 0);
        if (count != body) throw new IOException("Unexpected plaintext length");
        sequence++;
        bytes += len + 2;
        return count;
    }

    @Override public void close() {
        Arrays.fill(key, (byte) 0);
        Arrays.fill(sealed, (byte) 0);
    }
}
