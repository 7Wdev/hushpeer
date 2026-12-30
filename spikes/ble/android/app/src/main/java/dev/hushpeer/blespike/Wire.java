package dev.hushpeer.blespike;

import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.zip.CRC32;

/** The spike's frames and its tag, the same as in {@code src/wire.rs}, where they are explained. */
final class Wire {
    static final int FRAME = 512;
    static final int HEAD = 16;
    static final int BODY = FRAME - HEAD - 4;
    static final int MAGIC = 0x48505332; // "HPS2"

    static final int HELLO = 1;
    static final int PING = 2;
    static final int PONG = 3;
    static final int SHAPE = 4;
    static final int SHAPE_BACK = 5;
    static final int GO = 6;
    static final int DATA = 7;
    static final int END = 8;
    static final int RESULT = 9;
    static final int BYE = 10;

    private Wire() {}

    static final class Frame {
        final int kind;
        final int stream;
        final int seq;
        final int arg;
        final byte[] body;
        /** When its last piece came, {@link Conn#now}. */
        long at;

        Frame(int kind, int stream, int seq, int arg, byte[] body) {
            this.kind = kind;
            this.stream = stream;
            this.seq = seq;
            this.arg = arg;
            this.body = body;
        }

        Frame(int kind, int stream, int seq, int arg) {
            this(kind, stream, seq, arg, new byte[0]);
        }

        byte[] encode() {
            byte[] out = new byte[FRAME];
            ByteBuffer b = ByteBuffer.wrap(out);
            b.putInt(MAGIC).put((byte) kind).put((byte) 0).putShort((short) stream).putInt(seq).putInt(arg);
            int x = seq * 0x9E3779B9 | 1;
            for (int i = HEAD; i < HEAD + BODY; i++) {
                x ^= x << 13;
                x ^= x >>> 17;
                x ^= x << 5;
                out[i] = (byte) x;
            }
            System.arraycopy(body, 0, out, HEAD, Math.min(body.length, BODY));
            b.putInt(FRAME - 4, crc(out, 0, FRAME - 4));
            return out;
        }

        static Frame decode(byte[] raw, int at) {
            ByteBuffer b = ByteBuffer.wrap(raw, at, FRAME).slice();
            if (b.getInt(0) != MAGIC || b.getInt(FRAME - 4) != crc(raw, at, FRAME - 4)) {
                return null;
            }
            byte[] body = Arrays.copyOfRange(raw, at + HEAD, at + HEAD + BODY);
            return new Frame(b.get(4), b.getShort(6) & 0xFFFF, b.getInt(8), b.getInt(12), body);
        }
    }

    private static int crc(byte[] b, int at, int len) {
        CRC32 c = new CRC32();
        c.update(b, at, len);
        return (int) c.getValue();
    }

    /** Puts frames together again; a lost piece costs only the frames it was in. */
    static final class Deframer {
        private byte[] buf = new byte[0];
        volatile long skipped;

        List<Frame> push(byte[] piece) {
            byte[] all = Arrays.copyOf(buf, buf.length + piece.length);
            System.arraycopy(piece, 0, all, buf.length, piece.length);
            List<Frame> out = new ArrayList<>();
            int at = 0;
            while (all.length - at >= FRAME) {
                Frame f = Frame.decode(all, at);
                if (f != null) {
                    out.add(f);
                    at += FRAME;
                } else {
                    at++;
                    skipped++;
                }
            }
            buf = Arrays.copyOfRange(all, at, all.length);
            return out;
        }
    }

    /** {@code run (4) ‖ slot (2) ‖ psm (1) ‖ check (1)}. */
    static final class Tag {
        static final int LEN = 8;
        final int run;
        final int slot;
        final int psm;

        Tag(int run, int slot, int psm) {
            this.run = run;
            this.slot = slot & 0xFFFF;
            this.psm = psm & 0xFF;
        }

        byte[] encode() {
            byte[] out = ByteBuffer.allocate(LEN).putInt(run).putShort((short) slot).put((byte) psm).array();
            int a = 0x5A;
            for (int i = 0; i < 7; i++) {
                a = ((a << 1 | a >> 7) & 0xFF) ^ (out[i] & 0xFF);
            }
            out[7] = (byte) a;
            return out;
        }

        static Tag decode(byte[] raw) {
            if (raw == null || raw.length != LEN) {
                return null;
            }
            ByteBuffer b = ByteBuffer.wrap(raw);
            Tag t = new Tag(b.getInt(0), b.getShort(4), b.get(6));
            return Arrays.equals(t.encode(), raw) ? t : null;
        }
    }
}
