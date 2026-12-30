package dev.hushpeer.blespike;

import dev.hushpeer.blespike.Radio.Fail;
import dev.hushpeer.blespike.Radio.Sighting;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.TreeSet;

/** The commands, as {@code Ctx} in {@code src/engine.rs} and {@code run} in {@code src/main.rs}. */
final class Tests {
    private static final long SECOND = Conn.SECOND;
    private static final Set<String> KNOWN = new HashSet<>(Arrays.asList("mode", "seconds", "rounds", "every",
            "minutes", "peers", "slot", "restart", "also", "label", "tcp", "adv", "scan", "wake"));

    private final Radio radio;
    private final Out out;
    private final int run;
    private int links;

    Tests(Radio radio, Out out, int run) {
        this.radio = radio;
        this.out = out;
        this.run = run;
    }

    /** Runs one command and gives its table. What was measured before a failure still counts. */
    String command(String cmd, Map<String, String> opts) {
        if (!KNOWN.containsAll(opts.keySet())) {
            return "unknown option among " + opts.keySet() + "\n";
        }
        String mode = opts.getOrDefault("mode", "gatt");
        long time = number(opts, "seconds", 10) * SECOND;
        long minutes = number(opts, "minutes", 10) * 60 * SECOND;
        long slot = number(opts, "slot", 0) * SECOND;
        boolean restart = !"no".equals(opts.get("restart"));
        try {
            for (Map.Entry<String, String> e : radio.about().entrySet()) {
                out.row(e.getKey(), e.getValue());
            }
            if (cmd.equals("serve") || "serve".equals(opts.get("also"))) {
                serve(slot, restart);
            }
            switch (cmd) {
                case "about":
                    break;
                case "serve":
                    Conn.sleep(minutes);
                    break;
                case "measure":
                    measure(mode, time, (int) number(opts, "rounds", 10));
                    break;
                case "cycle":
                    cycle(mode, number(opts, "every", 30) * SECOND, minutes);
                    break;
                case "watch":
                    watch(minutes);
                    break;
                case "fan":
                    fan(mode, (int) number(opts, "peers", 2), time);
                    break;
                default:
                    throw new Fail("unknown command " + cmd);
            }
        } catch (Fail e) {
            out.row("stopped early", e.getMessage());
        }
        String label = opts.containsKey("label") ? ", " + opts.get("label") : "";
        return out.table("Android " + cmd + label);
    }

    private static long number(Map<String, String> o, String k, long d) {
        return o.containsKey(k) ? Long.parseLong(o.get(k)) : d;
    }

    void serve(long slot, boolean restart) throws Fail {
        radio.serve(run, link -> Conn.thread("answer", () -> {
            int n;
            synchronized (this) {
                n = ++links;
            }
            long start = Conn.now();
            out.line("link " + n + " came in: " + Out.facts(link.facts()));
            Conn c = new Conn(link);
            c.answer();
            out.line(String.format(Locale.ROOT, "link %d ended after %.1f s: %s, %d bytes in no whole frame",
                    n, (Conn.now() - start) / 1e9, Out.facts(link.facts()), c.deframer.skipped));
        }));
        out.line("advertising and serving");
        if (slot > 0) {
            Conn.thread("slots", () -> {
                for (int n = 1; n < 0xFFFF; n++) {
                    Conn.sleep(slot);
                    long t = Conn.now();
                    try {
                        radio.setSlot(n, restart);
                        out.line("slot " + n + ", " + Out.ms(Conn.ms(Conn.now() - t)) + " ms");
                    } catch (Fail e) {
                        out.line("slot " + n + " failed: " + e.getMessage());
                    }
                }
            });
        }
    }

    /** What a scan has heard, by device. */
    private final class Ear {
        private final Map<Integer, Sighting> last = new HashMap<>();

        Ear() throws Fail {
            radio.scan(s -> {
                if (s.tag.run != run) {
                    synchronized (last) {
                        last.put(s.tag.run, s);
                        last.notifyAll();
                    }
                }
            });
        }

        Sighting await(Integer who, long after, long nanos) throws Fail {
            long end = Conn.now() + nanos;
            synchronized (last) {
                while (true) {
                    for (Sighting s : last.values()) {
                        if (s.at - after > 0 && (who == null || who == s.tag.run)) {
                            return s;
                        }
                    }
                    long left = (end - Conn.now()) / 1_000_000;
                    if (left <= 0) {
                        throw new Fail("nobody found within " + nanos / SECOND + " s");
                    }
                    try {
                        last.wait(left);
                    } catch (InterruptedException e) {
                        throw new Fail("interrupted");
                    }
                }
            }
        }

        List<Integer> devices() {
            synchronized (last) {
                return new ArrayList<>(last.keySet());
            }
        }
    }

    private final class Open {
        final Conn conn;
        final double ready;
        final double first;

        Open(Sighting to, String mode) throws Fail {
            long t = Conn.now();
            Radio.Link link = radio.connect(to, mode);
            ready = Conn.ms(Conn.now() - t);
            conn = new Conn(link);
            try {
                conn.hello();
            } catch (Fail e) {
                conn.end();
                throw e;
            }
            first = Conn.ms(Conn.now() - t);
        }
    }

    private void measure(String m, long time, int rounds) throws Fail {
        Ear ear = new Ear();
        long t = Conn.now();
        Sighting peer = ear.await(null, t, 60 * SECOND);
        out.row(m + ": found", out.name(peer.tag.run) + " after " + Out.ms(Conn.ms(peer.at - t)) + " ms, " + peer.rssi + " dBm");
        Open o = new Open(peer, m);
        radio.stopScan();
        out.row(m + ": connected, first answer", Out.ms(o.ready) + " ms, " + Out.ms(o.first) + " ms");
        out.row(m + ": 512 B there and back", Out.spread(o.conn.pings(20)));
        List<Double> shapes = new ArrayList<>();
        for (int i = 0; i < 5; i++) {
            shapes.add(o.conn.shape());
        }
        out.row(m + ": 3 frames there, 3 back", Out.spread(shapes));
        say(o.conn.flow(time, true, false), m, "");
        say(o.conn.flow(time, false, true), m, "");
        say(o.conn.flow(time, true, true), m, " both ways at once");
        out.row(m + ": the link", Out.facts(o.conn.link.facts()));
        ear = new Ear();
        say(o.conn.flow(time, true, true), m, " both ways while scanning");
        o.conn.close();
        again(ear, peer, m, rounds, false);
        again(ear, peer, m, rounds, true);
        radio.stopScan();
    }

    private void say(Conn.Flow f, String m, String what) {
        if (f.up != null) {
            out.row(m + ": to the peer" + what, f.up.say());
            out.row(m + ": there and back at full speed" + what, Out.spread(f.queued));
        }
        if (f.down != null) {
            out.row(m + ": from the peer" + what, f.down.say());
        }
    }

    private void again(Ear ear, Sighting peer, String m, int rounds, boolean blind) {
        List<Double> founds = new ArrayList<>();
        List<Double> readys = new ArrayList<>();
        List<Double> firsts = new ArrayList<>();
        Fails fails = new Fails();
        for (int i = 0; i < rounds; i++) {
            try {
                double found = 0;
                if (!blind) {
                    long t = Conn.now();
                    peer = ear.await(peer.tag.run, t, 30 * SECOND);
                    found = Conn.ms(peer.at - t);
                }
                Open o = new Open(peer, m);
                founds.add(found);
                readys.add(o.ready);
                firsts.add(found + o.first);
                o.conn.close();
            } catch (Fail e) {
                fails.add(e);
            }
            Conn.sleep(SECOND / 5);
        }
        String how = blind ? "back at the old address" : "back after hearing it";
        if (!blind) {
            out.row(m + ": " + how + ", heard", Out.spread(founds));
        }
        out.row(m + ": " + how + ", connected", Out.spread(readys));
        out.row(m + ": " + how + ", first answer", Out.spread(firsts));
        out.row(m + ": " + how + ", failed", fails.say(rounds));
    }

    private void cycle(String mode, long every, long total) throws Fail {
        Ear ear = new Ear();
        long start = Conn.now();
        List<Double> founds = new ArrayList<>();
        List<Double> firsts = new ArrayList<>();
        List<Double> pings = new ArrayList<>();
        Fails fails = new Fails();
        Integer who = null;
        int turns = 0;
        while (Conn.now() - start < total) {
            long turn = Conn.now();
            turns++;
            try {
                Sighting peer = ear.await(who, turn, Math.max(every, 10 * SECOND));
                who = peer.tag.run;
                double found = Conn.ms(peer.at - turn);
                Open o = new Open(peer, mode);
                List<Double> p = o.conn.pings(5);
                o.conn.close();
                out.line("turn " + turns + ": heard " + Out.ms(found) + " ms, first answer " + Out.ms(o.first)
                        + " ms, then " + Out.spread(p));
                founds.add(found);
                firsts.add(o.first);
                pings.addAll(p);
            } catch (Fail e) {
                out.line("turn " + turns + ": " + e.getMessage());
                fails.add(e);
            }
            Conn.sleep(Math.max(0, every - (Conn.now() - turn)));
        }
        radio.stopScan();
        out.row("visits: heard after", Out.spread(founds));
        out.row("visits: first answer after the dial", Out.spread(firsts));
        out.row("visits: 512 B there and back", Out.spread(pings));
        out.row("visits: failed", fails.say(turns));
    }

    private void fan(String mode, int peers, long time) throws Fail {
        Ear ear = new Ear();
        long start = Conn.now();
        while (ear.devices().size() < peers) {
            if (Conn.now() - start > 60 * SECOND) {
                throw new Fail("only " + ear.devices().size() + " of " + peers + " devices found within 60 s");
            }
            Conn.sleep(SECOND / 5);
        }
        Map<String, Conn> conns = new TreeMap<>();
        for (int who : ear.devices().subList(0, peers)) {
            conns.put(out.name(who), new Open(ear.await(who, Conn.now(), 30 * SECOND), mode).conn);
        }
        radio.stopScan();
        for (boolean up : new boolean[] {true, false}) {
            String what = up ? "to " : "from ";
            Map<String, Conn.Stats> all = Collections.synchronizedMap(new TreeMap<>());
            List<Thread> threads = new ArrayList<>();
            for (Map.Entry<String, Conn> e : conns.entrySet()) {
                threads.add(Conn.thread("fan", () -> {
                    try {
                        Conn.Flow f = e.getValue().flow(time, up, !up);
                        all.put(e.getKey(), up ? f.up : f.down);
                    } catch (Fail x) {
                        out.line(e.getKey() + ": " + x.getMessage());
                    }
                }));
            }
            for (Thread t : threads) {
                try {
                    t.join();
                } catch (InterruptedException e) {
                    throw new Fail("interrupted");
                }
            }
            if (all.size() < peers) {
                throw new Fail("no numbers came from " + (peers - all.size()) + " of " + peers);
            }
            double sum = 0;
            for (Map.Entry<String, Conn.Stats> e : all.entrySet()) {
                sum += e.getValue().rate();
                out.row(mode + ": " + peers + " links at once, " + what + e.getKey(), e.getValue().say());
            }
            out.row(mode + ": " + peers + " links at once, " + what + "all", String.format(Locale.ROOT, "%.1f kB/s", sum));
        }
        for (Conn c : conns.values()) {
            c.close();
        }
    }

    private void watch(long total) throws Fail {
        Map<Integer, Seen> all = new TreeMap<>();
        radio.scan(s -> {
            if (s.tag.run == run) {
                return;
            }
            String note;
            synchronized (all) {
                Seen seen = all.get(s.tag.run);
                if (seen == null) {
                    all.put(s.tag.run, seen = new Seen());
                }
                note = seen.take(s);
            }
            if (note != null) {
                out.line(out.name(s.tag.run) + ": " + note);
            }
        });
        Conn.sleep(total);
        radio.stopScan();
        synchronized (all) {
            if (all.isEmpty()) {
                out.row("watch", "nobody heard");
            }
            for (Map.Entry<Integer, Seen> e : all.entrySet()) {
                e.getValue().say(out, "watch " + out.name(e.getKey()) + ": ", total);
            }
        }
    }

    private static final class Fails {
        private final Map<String, Integer> all = new TreeMap<>();
        private int n;

        void add(Fail e) {
            n++;
            all.merge(e.getMessage(), 1, Integer::sum);
        }

        String say(int of) {
            StringBuilder s = new StringBuilder(n + " of " + of);
            String sep = ": ";
            for (Map.Entry<String, Integer> e : all.entrySet()) {
                s.append(sep).append(e.getValue()).append("× ").append(e.getKey());
                sep = "; ";
            }
            return s.toString();
        }
    }

    /** One device as a listener sees it. */
    static final class Seen {
        private Sighting last;
        private long since;
        private final Set<String> addresses = new HashSet<>();
        private final Set<Integer> slots = new HashSet<>();
        private final Set<String> kinds = new TreeSet<>();
        private final List<Double> gaps = new ArrayList<>();
        private final List<Integer> rssi = new ArrayList<>();
        private final StringBuilder lives = new StringBuilder();
        private int named;
        int clean;
        int linkable;

        String take(Sighting s) {
            rssi.add(s.rssi);
            kinds.add(new String[] {"public", "random", "unknown"}[s.addressKind]);
            named += s.named ? 1 : 0;
            boolean newAddress = addresses.add(s.address);
            boolean newSlot = slots.add(s.tag.slot);
            Sighting before = last;
            last = s;
            if (before == null) {
                since = s.at;
                return "heard first, " + s.rssi + " dBm";
            }
            double gap = Conn.ms(s.at - before.at);
            gaps.add(gap);
            if (newAddress) {
                lives.append(lives.length() == 0 ? "" : ", ").append((s.at - since) / SECOND).append(" s");
                since = s.at;
            }
            if (newAddress && newSlot) {
                clean++;
                return "new address and new data together, silent for " + Out.ms(gap) + " ms";
            }
            if (newAddress || newSlot) {
                linkable++;
                return newAddress ? "new address with the old data: it can be followed"
                        : "new data at the old address: it can be followed";
            }
            return null;
        }

        void say(Out out, String who, long total) {
            Collections.sort(rssi);
            out.row(who + "heard", rssi.size() + " times in " + total / SECOND + " s, median " + rssi.get(rssi.size() / 2) + " dBm");
            out.row(who + "time between two", Out.spread(gaps));
            out.row(who + "addresses", addresses.size() + " (" + String.join(", ", kinds) + "); each lasted: "
                    + (lives.length() == 0 ? "the whole time" : lives));
            out.row(who + "gives its name away", named == 0 ? "no" : "yes, in " + named + " of " + rssi.size());
            out.row(who + "changes", clean + " of address and data together, " + linkable + " of one alone");
        }
    }
}
