package dev.hushpeer.blespike;

import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Random;

/**
 * Without arguments: checks of the parts. With {@code COMMAND tcp=PORT,PEERS,PIECE [key=value …]}:
 * the app's own tests over sockets, against the Rust program. Runs on any Java, without Android.
 */
final class SelfTest {
    private static int checks;

    private static void same(Object got, Object want) {
        checks++;
        if (!got.equals(want)) {
            throw new AssertionError("got " + got + ", want " + want);
        }
    }

    public static void main(String[] args) {
        if (args.length > 0) {
            Map<String, String> o = new HashMap<>();
            for (String a : Arrays.asList(args).subList(1, args.length)) {
                o.put(a.substring(0, a.indexOf('=')), a.substring(a.indexOf('=') + 1));
            }
            Out out = new Out(System.out::println);
            String table = new Tests(new TcpRadio(o.get("tcp")), out, new Random().nextInt()).command(args[0], o);
            System.out.println("\n" + table);
            System.exit(0);
        }
        for (int size : new int[] {20, 182, 244, 495, 509, 512}) {
            Wire.Deframer d = new Wire.Deframer();
            int next = 0;
            for (byte[] p : pieces(40, size)) {
                for (Wire.Frame f : d.push(p)) {
                    same(f.seq, next++);
                }
            }
            same(next, 40);
            same(d.skipped, 0L);
        }
        Wire.Deframer d = new Wire.Deframer();
        List<byte[]> p = pieces(20, 244);
        int n = 0;
        for (int i = 0; i < p.size(); i++) {
            n += i == 10 ? 0 : d.push(p.get(i)).size();
        }
        same(n, 18);
        same(d.skipped, 2L * 512 - 244);

        Wire.Tag t = new Wire.Tag(0xDEADBEEF, 3, 0x81);
        // The same bytes as in the Rust program's test.
        same(hex(t.encode()), "deadbeef000381" + hex(new byte[] {t.encode()[7]}));
        same(Wire.Tag.decode(t.encode()).slot, 3);
        byte[] bad = t.encode();
        bad[2] ^= 1;
        same(Wire.Tag.decode(bad) == null, true);

        same(Out.scrub("dev AA:BB:CC:11:22:33 gone"), "dev <address> gone");
        same(Out.scrub("BluetoothLE00:1a:7d:da:71:13-5e:01:02:03:04:05"), "BluetoothLE<address>-<address>");
        same(Out.scrub("addr 5e0102030405."), "addr <address>.");
        same(Out.scrub("status 133, 0 of 1234567 lost"), "status 133, 0 of 1234567 lost");

        Tests.Seen w = new Tests.Seen();
        w.take(seen("a", 0, 0));
        w.take(seen("b", 1, 60));
        same(w.clean + " " + w.linkable, "1 0");
        w.take(seen("b", 2, 120));
        w.take(seen("c", 2, 180));
        same(w.clean + " " + w.linkable, "1 2");
        System.out.println(checks + " checks passed");
    }

    private static Radio.Sighting seen(String address, int slot, long s) {
        return new Radio.Sighting(null, address, 1, new Wire.Tag(7, slot, 0), -60, false, s * Conn.SECOND);
    }

    private static String hex(byte[] b) {
        StringBuilder s = new StringBuilder();
        for (byte x : b) {
            s.append(String.format("%02x", x));
        }
        return s.toString();
    }

    private static List<byte[]> pieces(int frames, int size) {
        byte[] all = new byte[frames * Wire.FRAME];
        for (int i = 0; i < frames; i++) {
            System.arraycopy(new Wire.Frame(Wire.DATA, 1, i, 0).encode(), 0, all, i * Wire.FRAME, Wire.FRAME);
        }
        List<byte[]> out = new java.util.ArrayList<>();
        for (int at = 0; at < all.length; at += size) {
            out.add(Arrays.copyOfRange(all, at, Math.min(all.length, at + size)));
        }
        return out;
    }
}
