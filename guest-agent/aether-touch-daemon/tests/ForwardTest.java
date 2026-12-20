package dev.aetherdeck.touch;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.IOException;
import java.util.Arrays;
import javax.crypto.AEADBadTagException;

final class ForwardTest {
    private static byte[] hex(String input) {
        byte[] out = new byte[input.length()/2];
        for (int i=0; i<out.length; i++) out[i] = (byte) Integer.parseInt(input.substring(i*2,i*2+2),16);
        return out;
    }

    private static DataInputStream input(byte[] bytes) {
        return new DataInputStream(new ByteArrayInputStream(bytes));
    }

    private static Forward authenticate() throws Exception {
        byte[] key = hex("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f");
        byte[] handshake = hex("202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f"+
                "7a3933bf15bee984ad0ff8a9aed4df5fb6bf06a9d41adbfccb09b166ff3982c0");
        ByteArrayOutputStream reply = new ByteArrayOutputStream();
        Forward forward = Forward.authenticate(input(handshake),reply,key);
        if (!Arrays.equals(reply.toByteArray(),hex("6fd4e48763a2024a43692597a54aee473fcc8d7027ded96b23603aeafa50aabf"+
                "fe605c5cbdd16d20402ffb55aa17b04108c91193c7ae627f712a706efb368a9e")))
            throw new AssertionError("Invalid proof");
        return forward;
    }
    public static void main(String[] args) throws Exception {
        byte[] sealed = hex("003800000000000000000000000004e386c2c318162852309020ab101435cc99de650ba2a8d402b073af08f9695d95357fee5f3641b5eccf4b3f");
        byte[] expected = hex("7dae01100400040302010203040506070809080001002211ffee2d3f");
        byte[] packet = new byte[Contacts.MAX_PACKET];
        try (Forward forward = authenticate()) {
            int n = forward.read(input(sealed),packet);
            if (!Arrays.equals(Arrays.copyOf(packet,n),expected)) throw new AssertionError("Invalid decryption");
            byte[] rotated = hex("00380000000100000000000000008497599bf908b259558ed6249c9fd6dfd87126fbbc3964af38ba89acd8457bf6e567edf2e309c770fddbb687");
            n = forward.read(input(rotated),packet);
            if (!Arrays.equals(Arrays.copyOf(packet,n),expected)) throw new AssertionError("Invalid key rotation");
            try {
                forward.read(input(rotated),packet);
                throw new AssertionError("Replay");
            } catch (IOException expectedFailure) {
                if (!expectedFailure.getMessage().contains("counter")) throw expectedFailure;
            }
        }
        try (Forward forward = authenticate()) {
            sealed[sealed.length-1] ^= 1;
            try {
                forward.read(input(sealed),packet);
                throw new AssertionError("Modified record");
            } catch (AEADBadTagException expectedFailure) {
                System.out.println("Guest authentication, Rust wire vectors, key rotation, replay and tamper checks passed");
            }
        }
    }
}
