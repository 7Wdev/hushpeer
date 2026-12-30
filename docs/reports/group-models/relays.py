"""What does it cost a relay to be found under its clients' tags?   python relays.py
A small model of one lookup in a DHT of many nodes (BEP-5): how many questions, how many bytes. Then: how many devices one relay carries.
Superseded: piece S and the helper on announcing found 60 to 71 KB for an announce, not the 12 of this model (docs/reports/M5b-sim.md).
Not measured on the real DHT. Only the time of an announce is (docs/spikes/dht-punch.md: 3.0 s in the median)."""
import random, statistics as st
B = 40                                                                    # bits of an id that matter with up to 2^24 nodes
def lookup(g, logn, dead, k=8, alpha=3):
    """distances to the target. A node at distance d knows k random nodes in the half that is nearer; near the target it knows all."""
    n = 2 ** logn; near = sorted(int(g.expovariate(1) * 0) or x for x in _near(g, logn))
    answer = lambda d: _closer(g, d, near, logn, k)
    known = {d: None for d in (g.randrange(2 ** B) for _ in range(k))}; asked, ok = set(), []
    while True:
        best = sorted(d for d in known if d not in asked)[:alpha]
        top = sorted(ok)[:k]
        if not best or (len(top) == k and best[0] > top[-1]): break
        for d in best:
            asked.add(d)
            if g.random() < dead: continue
            ok.append(d)
            for x in answer(d): known.setdefault(x)
    return len(asked), len(ok)
def _near(g, logn, m=64):
    step, x, out = 2 ** (B - logn), 0.0, []
    for _ in range(m): x += g.expovariate(1 / step); out.append(int(x))
    return out
def _closer(g, d, near, logn, k):
    half = 2 ** (max(d, 1).bit_length() - 1)
    if half <= near[-1]: c = [x for x in near if x < half] or near[:k]; return g.sample(c, min(k, len(c))) if len(c) > k and d > near[k] else near[:k]
    return [g.randrange(half) for _ in range(k)]
if __name__ == "__main__":
    g = random.Random(1)
    # bytes with IP and UDP headers: a question 130, an answer with 8 nodes 330, announce_peer 180, its answer 80
    for logn, dead in ((20, .2), (23, .2), (23, .4)):
        r = [lookup(g, logn, dead) for _ in range(2000)]; q = st.mean(a for a, _ in r); a = st.mean(b for _, b in r)
        kb = (q * 130 + a * 330 + 8 * 260) / 1000
        print(f"2^{logn} nodes, {dead:.0%} don't answer: {q:.0f} questions, {a:.0f} answers, {kb:.0f} KB for one announce")
    print("one relay, each device at 3 relays, 14 tags without groups, each tag announced every 20 min")
    for name, per, cap in (("fourth draft: 2 tags for a group, 2 000 in all", 2, 2000), ("yesterday's only until 2 h after midnight: 1 tag", 1, 2000)):
        for groups in (0, 5, 20, 50):
            t = 14 + groups * per; c = cap // t
            print(f"  {name:52} {groups:3} groups: {t:3} tags, {c:4} clients, one relay for every {c / 3:4.0f} devices; one device costs all its relays {3 * t * 72 * kb / 1000:5.0f} MB a day")
    print(f"a relay with 2 000 tags: {2000 / 1200:.1f} announces a second, {2000 * 72 * kb / 1e6:.1f} GB a day; one after another at 3.0 s each a round takes {2000 * 3 / 60:.0f} min")
