package dev.hushpeer.blespike;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.util.Collections;
import java.util.Map;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;

/** No radio: sockets on this machine, the counterpart of {@code src/tcp.rs}. Not in the app. */
final class TcpRadio implements Radio {
    private final int port;
    private final int[] others;
    private final int piece;
    private volatile Wire.Tag tag;
    private volatile int scan;

    /** {@code serve,dial+dial,piece}. */
    TcpRadio(String s) {
        String[] p = s.split(",");
        port = Integer.parseInt(p[0]);
        String[] o = p[1].isEmpty() ? new String[0] : p[1].split("\\+");
        others = new int[o.length];
        for (int i = 0; i < o.length; i++) {
            others[i] = Integer.parseInt(o[i]);
        }
        piece = p.length > 2 ? Integer.parseInt(p[2]) : 244;
    }

    private static Socket dial(int port) throws IOException {
        Socket s = new Socket();
        s.connect(new InetSocketAddress(InetAddress.getLoopbackAddress(), port), 2000);
        s.setTcpNoDelay(true);
        return s;
    }

    @Override
    public Map<String, String> about() {
        return Collections.singletonMap("radio", "none, sockets on one machine: these are no Bluetooth numbers");
    }

    @Override
    public void serve(int run, Consumer<Link> links) throws Fail {
        tag = new Wire.Tag(run, 0, 0x81);
        try {
            ServerSocket l = new ServerSocket(port, 50, InetAddress.getLoopbackAddress());
            Conn.thread("listen", () -> {
                while (true) {
                    try {
                        Socket s = l.accept();
                        if (s.getInputStream().read() == '?') {
                            s.getOutputStream().write(tag.encode());
                            s.close();
                        } else {
                            links.accept(new TcpLink(s, piece));
                        }
                    } catch (IOException e) {
                        // That one is gone; the next may come.
                    }
                }
            });
        } catch (IOException e) {
            throw new Fail("socket");
        }
    }

    @Override
    public void setSlot(int slot, boolean restart) {
        tag = new Wire.Tag(tag.run, slot, tag.psm);
    }

    @Override
    public void scan(Consumer<Sighting> heard) {
        int mine = ++scan;
        Conn.thread("scan", () -> {
            while (scan == mine) {
                for (int p : others) {
                    try (Socket s = dial(p)) {
                        s.getOutputStream().write('?');
                        byte[] raw = new byte[Wire.Tag.LEN];
                        new DataInputStream(s.getInputStream()).readFully(raw);
                        Wire.Tag t = Wire.Tag.decode(raw);
                        if (t != null) {
                            heard.accept(new Sighting(p, "" + p, 1, t, -50, false, Conn.now()));
                        }
                    } catch (IOException e) {
                        // Out of range.
                    }
                }
                Conn.sleep(Conn.SECOND / 20);
            }
        });
    }

    @Override
    public void stopScan() {
        scan++;
    }

    @Override
    public Link connect(Sighting to, String mode) throws Fail {
        try {
            Socket s = dial((Integer) to.device);
            s.getOutputStream().write('!');
            return new TcpLink(s, piece);
        } catch (IOException e) {
            throw new Fail("socket");
        }
    }

    private static final class TcpLink implements Link {
        private static final byte[] GONE = new byte[0];
        /** Bytes per second, as in the Rust program. */
        private static final double RATE = 800_000;

        private final Socket socket;
        private final DataOutputStream out;
        private final int piece;
        private long next = Conn.now();
        private final LinkedBlockingQueue<byte[]> got = new LinkedBlockingQueue<>();

        TcpLink(Socket s, int piece) throws IOException {
            socket = s;
            s.setTcpNoDelay(true);
            out = new DataOutputStream(new java.io.BufferedOutputStream(s.getOutputStream()));
            this.piece = piece;
            DataInputStream in = new DataInputStream(new java.io.BufferedInputStream(s.getInputStream()));
            Conn.thread("socket", () -> {
                try {
                    while (true) {
                        byte[] b = new byte[in.readUnsignedShort()];
                        in.readFully(b);
                        got.add(b);
                    }
                } catch (IOException e) {
                    got.add(GONE);
                }
            });
        }

        @Override
        public void send(byte[] b, int from, int len) throws Fail {
            Conn.sleep(Math.max(0, next - Conn.now()));
            next = Math.max(next, Conn.now() - 5_000_000) + (long) (len / RATE * Conn.SECOND);
            try {
                out.writeShort(len);
                out.write(b, from, len);
                out.flush();
            } catch (IOException e) {
                throw new Fail("socket");
            }
        }

        @Override
        public byte[] recv(long ms) throws Fail {
            try {
                byte[] b = got.poll(ms, TimeUnit.MILLISECONDS);
                if (b == GONE) {
                    got.add(GONE);
                    throw new Fail("closed");
                }
                return b;
            } catch (InterruptedException e) {
                throw new Fail("interrupted");
            }
        }

        @Override
        public int piece() {
            return piece;
        }

        @Override
        public Map<String, String> facts() {
            return Collections.singletonMap("no radio", "a socket on one machine");
        }

        @Override
        public void close() {
            try {
                socket.close();
            } catch (IOException e) {
                // Closed already.
            }
        }
    }
}
