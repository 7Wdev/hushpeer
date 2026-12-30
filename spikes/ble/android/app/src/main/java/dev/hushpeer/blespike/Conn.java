package dev.hushpeer.blespike;

import dev.hushpeer.blespike.Wire.Frame;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.function.LongSupplier;

/** A link with frames on it, and the tests of one link, as {@code Conn} in {@code src/engine.rs}. */
final class Conn {
    static final long SECOND = 1_000_000_000L;
    private static final Frame GONE = new Frame(0, 0, 0, 0);

    final Radio.Link link;
    final Wire.Deframer deframer = new Wire.Deframer();
    private final LinkedBlockingQueue<Frame> frames = new LinkedBlockingQueue<>();
    private final Object write = new Object();
    private volatile boolean stop;
    private int streams;

    Conn(Radio.Link link) {
        this.link = link;
        thread("read", this::read);
    }

    /**
     * On a phone the app puts a clock here that also counts while the phone sleeps;
     * {@link System#nanoTime} stands still then, and would hide just what a screen that is off costs.
     */
    static volatile LongSupplier clock = System::nanoTime;

    static long now() {
        return clock.getAsLong();
    }

    static Thread thread(String name, Runnable r) {
        Thread t = new Thread(r, name);
        t.setDaemon(true);
        t.start();
        return t;
    }

    static double ms(long nanos) {
        return nanos / 1e6;
    }

    static void sleep(long nanos) {
        try {
            TimeUnit.NANOSECONDS.sleep(nanos);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    private void read() {
        try {
            while (!stop) {
                byte[] piece = link.recv(500);
                if (piece != null) {
                    long at = Conn.now();
                    for (Frame f : deframer.push(piece)) {
                        f.at = at;
                        frames.add(f);
                    }
                }
            }
        } catch (Radio.Fail e) {
            // The queue's last entry tells whoever waits.
        }
        frames.add(GONE);
    }

    void send(Frame f) throws Radio.Fail {
        byte[] raw = f.encode();
        synchronized (write) {
            int size = Math.max(1, Math.min(link.piece(), raw.length));
            for (int at = 0; at < raw.length; at += size) {
                link.send(raw, at, Math.min(size, raw.length - at));
            }
        }
    }

    private Frame next(long nanos) throws Radio.Fail {
        try {
            Frame f = frames.poll(Math.max(0, nanos), TimeUnit.NANOSECONDS);
            if (f == GONE) {
                frames.add(GONE);
                throw new Radio.Fail("the link is gone");
            }
            return f;
        } catch (InterruptedException e) {
            throw new Radio.Fail("interrupted");
        }
    }

    /** When the frame came, or -1 if it didn't. {@code seq} -1 is any. */
    private long await(int kind, int stream, int seq, long nanos) throws Radio.Fail {
        long end = Conn.now() + nanos;
        while (end - Conn.now() > 0) {
            Frame f = next(end - Conn.now());
            if (f != null && f.kind == kind && f.stream == stream && (seq < 0 || seq == f.seq)) {
                return f.at;
            }
        }
        return -1;
    }

    double hello() throws Radio.Fail {
        int s = ++streams;
        long t = Conn.now();
        for (int i = 0; i < 5; i++) {
            send(new Frame(Wire.HELLO, s, 0, 0));
            long at = await(Wire.HELLO, s, -1, 2 * SECOND);
            if (at != -1) {
                return ms(at - t);
            }
        }
        throw new Radio.Fail("no first answer within 10 s");
    }

    List<Double> pings(int n) throws Radio.Fail {
        int s = ++streams;
        List<Double> out = new ArrayList<>();
        for (int i = 0; i < n; i++) {
            long t = Conn.now();
            send(new Frame(Wire.PING, s, i, 0));
            long at = await(Wire.PONG, s, i, 5 * SECOND);
            if (at != -1) {
                out.add(ms(at - t));
            }
            sleep(SECOND / 20);
        }
        return out;
    }

    double shape() throws Radio.Fail {
        int s = ++streams;
        long t = Conn.now();
        for (int i = 0; i < 3; i++) {
            send(new Frame(Wire.SHAPE, s, i, 0));
        }
        long at = await(Wire.SHAPE_BACK, s, 2, 10 * SECOND);
        if (at == -1) {
            throw new Radio.Fail("no answer within 10 s");
        }
        return ms(at - t);
    }

    static final class Flow {
        Stats up;
        Stats down;
        final List<Double> queued = new ArrayList<>();
    }

    Flow flow(long time, boolean up, boolean down) throws Radio.Fail {
        int s = ++streams;
        Map<Integer, Long> asked = new HashMap<>();
        long start = Conn.now();
        if (down) {
            send(new Frame(Wire.GO, s, 0, (int) (time / 1_000_000)));
        }
        int total = 0;
        int pinged = 0;
        if (up) {
            while (Conn.now() - start < time) {
                send(new Frame(Wire.DATA, s, total++, 0));
                if (Conn.now() - start > SECOND / 2 * pinged) {
                    asked.put(pinged, Conn.now());
                    send(new Frame(Wire.PING, s, pinged++, 0));
                }
            }
            send(new Frame(Wire.END, s, total, 0));
        }
        Got got = new Got();
        Flow out = new Flow();
        long quiet = Conn.now();
        long end = Conn.now() + time + 30 * SECOND;
        while (up && out.up == null || down && out.down == null) {
            if (Conn.now() - end > 0) {
                throw new Radio.Fail("the data did not end in time");
            }
            Frame f = next(SECOND);
            if (f == null) {
                if (Conn.now() - quiet > 5 * SECOND) {
                    if (up && out.up == null) {
                        send(new Frame(Wire.END, s, total, 0));
                    }
                    if (down && out.down == null && got.frames > 0) {
                        out.down = got.done(got.next);
                    }
                    quiet = Conn.now();
                }
                continue;
            }
            quiet = Conn.now();
            if (f.stream != s) {
                continue;
            }
            if (f.kind == Wire.DATA) {
                got.take(f.seq, f.at);
            } else if (f.kind == Wire.END) {
                out.down = got.done(f.seq);
            } else if (f.kind == Wire.RESULT) {
                out.up = Stats.fromBody(f.body);
            } else if (f.kind == Wire.PONG && asked.containsKey(f.seq)) {
                out.queued.add(ms(f.at - asked.remove(f.seq)));
            }
        }
        return out;
    }

    void close() {
        try {
            send(new Frame(Wire.BYE, 0, 0, 0));
        } catch (Radio.Fail e) {
            // Gone already.
        }
        end();
    }

    void end() {
        stop = true;
        link.close();
    }

    /** The other end of every test. Returns when the link ends. */
    void answer() {
        Got got = new Got();
        int stream = 0;
        Set<Integer> gone = new HashSet<>();
        long quiet = Conn.now();
        try {
            while (true) {
                Frame f = next(SECOND);
                if (f == null) {
                    if (Conn.now() - quiet > 120 * SECOND) {
                        return;
                    }
                    continue;
                }
                quiet = Conn.now();
                if ((f.kind == Wire.DATA || f.kind == Wire.END) && f.stream != stream) {
                    stream = f.stream;
                    got = new Got();
                }
                switch (f.kind) {
                    case Wire.HELLO:
                        send(new Frame(Wire.HELLO, f.stream, 0, 0));
                        break;
                    case Wire.PING:
                        send(new Frame(Wire.PONG, f.stream, f.seq, 0));
                        break;
                    case Wire.SHAPE:
                        for (int i = 0; f.seq == 2 && i < 3; i++) {
                            send(new Frame(Wire.SHAPE_BACK, f.stream, i, 0));
                        }
                        break;
                    case Wire.GO:
                        if (gone.add(f.stream)) {
                            long time = Math.min(f.arg, 600_000) * 1_000_000L;
                            thread("go", () -> pour(f.stream, time));
                        }
                        break;
                    case Wire.DATA:
                        got.take(f.seq, f.at);
                        break;
                    case Wire.END:
                        send(new Frame(Wire.RESULT, f.stream, 0, 0, got.done(f.seq).toBody()));
                        break;
                    case Wire.BYE:
                        return;
                    default:
                        break;
                }
            }
        } catch (Radio.Fail e) {
            // The link is gone, which is how most of them end.
        } finally {
            end();
        }
    }

    private void pour(int stream, long time) {
        long start = Conn.now();
        int n = 0;
        try {
            while (Conn.now() - start < time) {
                send(new Frame(Wire.DATA, stream, n++, 0));
            }
            send(new Frame(Wire.END, stream, n, 0));
        } catch (Radio.Fail e) {
            // The other end sees the break itself.
        }
    }

    private static final class Got {
        int frames;
        int next;
        int late;
        long first;
        long last;
        long gap;

        void take(int seq, long at) {
            if (frames++ == 0) {
                first = at;
            } else {
                gap = Math.max(gap, at - last);
            }
            last = at;
            if (seq < next) {
                late++;
            }
            next = Math.max(next, seq + 1);
        }

        Stats done(int sent) {
            return new Stats(sent, frames, late, (int) ((last - first) / 1000), (int) (gap / 1000));
        }
    }

    static final class Stats {
        final int sent;
        final int frames;
        final int late;
        final int us;
        final int gapUs;

        Stats(int sent, int frames, int late, int us, int gapUs) {
            this.sent = sent;
            this.frames = frames;
            this.late = late;
            this.us = us;
            this.gapUs = gapUs;
        }

        byte[] toBody() {
            return ByteBuffer.allocate(20).putInt(sent).putInt(frames).putInt(late).putInt(us).putInt(gapUs).array();
        }

        static Stats fromBody(byte[] body) {
            ByteBuffer b = ByteBuffer.wrap(body);
            return new Stats(b.getInt(), b.getInt(), b.getInt(), b.getInt(), b.getInt());
        }

        double rate() {
            return us == 0 ? 0 : Math.max(0, frames - 1) * (double) Wire.FRAME * 1000 / us;
        }

        String say() {
            return String.format(Locale.ROOT,
                    "%.1f kB/s (%.0f kbit/s), %d of %d frames lost, %d out of order, longest gap %d ms",
                    rate(), rate() * 8, Math.max(0, sent - frames), sent, late, gapUs / 1000);
        }
    }
}
