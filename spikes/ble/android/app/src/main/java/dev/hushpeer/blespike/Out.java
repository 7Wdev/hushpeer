package dev.hushpeer.blespike;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.function.Consumer;
import java.util.regex.Pattern;

/** Everything the program says goes through here and is scrubbed, as in {@code src/out.rs}. */
final class Out {
    private static final Pattern ADDRESS =
            Pattern.compile("[0-9A-Fa-f]{2}(?:[:_-][0-9A-Fa-f]{2}){5}|(?<![0-9A-Fa-f])[0-9A-Fa-f]{12,}");

    private final long start = Conn.now();
    private final Consumer<String> to;
    private final List<String[]> rows = new ArrayList<>();
    private final Map<Integer, Integer> names = new HashMap<>();

    Out(Consumer<String> to) {
        this.to = to;
    }

    static String scrub(String s) {
        return ADDRESS.matcher(s).replaceAll("<address>");
    }

    synchronized void line(String text) {
        to.accept(String.format(Locale.ROOT, "%9.3f  %s", (Conn.now() - start) / 1e9, scrub(text)));
    }

    synchronized void row(String what, String value) {
        line("RESULT " + what + ": " + value);
        rows.add(new String[] {scrub(what), scrub(value)});
    }

    synchronized String name(int run) {
        Integer n = names.get(run);
        if (n == null) {
            names.put(run, n = names.size() + 1);
        }
        return "D" + n;
    }

    synchronized String table(String head) {
        StringBuilder t = new StringBuilder("### " + scrub(head) + "\n\n| Measured | Value |\n|---|---|\n");
        for (String[] r : rows) {
            t.append("| ").append(r[0].replace('|', '/')).append(" | ").append(r[1].replace('|', '/')).append(" |\n");
        }
        return t.toString();
    }

    static String spread(List<Double> ms) {
        if (ms.isEmpty()) {
            return "none";
        }
        List<Double> v = new ArrayList<>(ms);
        Collections.sort(v);
        return String.format(Locale.ROOT, "p50 %s ms, p95 %s ms, max %s ms (n=%d)",
                ms(at(v, 0.5)), ms(at(v, 0.95)), ms(at(v, 1)), v.size());
    }

    private static double at(List<Double> v, double p) {
        return v.get(Math.max(1, Math.min(v.size(), (int) Math.ceil(v.size() * p))) - 1);
    }

    static String ms(double v) {
        return String.format(Locale.ROOT, v < 10 ? "%.1f" : "%.0f", v);
    }

    static String facts(Map<String, String> f) {
        StringBuilder s = new StringBuilder();
        for (Map.Entry<String, String> e : f.entrySet()) {
            s.append(s.length() == 0 ? "" : ", ").append(e.getKey()).append(' ').append(e.getValue());
        }
        return s.toString();
    }
}
