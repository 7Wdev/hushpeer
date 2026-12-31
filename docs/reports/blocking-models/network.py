"""Friends' words sort the newcomers after a comeback: attacked (docs/spec/M5c-blocking.md, section 3.2).

"Question" is the line that V sees; the newcomer isn't told of it. "In" is without that line.

Made-up worlds: V with friends, Tom with old accounts, second accounts that he made before the block,
friends of V's who help him with a changed app, and innocent newcomers. Tom plays at random and as
well as he can: any account, any link he gets, every word he can get or repeat. Each promise is
checked after every step. Then each rule is taken out by itself, and a promise has to break.

  B1  After the first comeback every further one that comes in without a question burns a friend whose
      word it came on, and V sees which: comebacks without a question <= 1 + friends burnt.
  B2  An account made after the block never gets in without a question, unless a friend's own user
      introduced it, or a friend's app is a changed one.
  B3  No innocent newcomer is refused. Nobody is asked about before somebody came back.
"""
import random, sys
RULES = ("bound to the account", "older than the block", "only from who is a contact now", "burnt after a comeback", "asks after a comeback", "a new link after a comeback")

def play(rng, off=None):
    on = lambda r: r != off
    friends = [f"f{i}" for i in range(rng.randint(0, 12))]; block = 24
    cheats = {f for f in friends if rng.random() < .1}
    contact = {f: rng.randint(0, 23) for f in friends}                   # V's contacts, by month
    contact["tom"] = rng.randint(0, 23)
    if rng.random() < .3: contact["tom-b"] = rng.randint(0, 23)          # a second account that V has already
    tom = {"tom": 0, "tom-b": 0, **{f"tom-s{i}": rng.randint(0, 23) for i in range(rng.randint(0, 3))}}   # and when it was made
    knows = {f: {t: max(m, rng.randint(0, 23)) for t, m in tom.items() if rng.random() < .3} for f in friends}
    del contact["tom"]; blocked = {"tom"}; burnt = set(); link = 1; tomlink = 0; guard = False
    silent = asked_tom = asked = refused = fresh_in = n = 0; came = []; words_seen = []
    for month in range(block, block + 24):
        for f in friends:                                                # friends add Tom's new accounts, believing him
            for t in tom:
                if t not in knows[f] and rng.random() < .05: knows[f][t] = month
        def words(x):
            """what x can show: (who said it, for which account, known since)"""
            w = [(f, x, k[x]) for f, k in knows.items() if x in k]
            if x in tom:
                w += [(f, x, 0) for f in cheats]                         # a changed app says what Tom likes
                w += [(t, x, 0) for t in tom if t != x]                  # and so do his own accounts
                w += words_seen + [(f, t, k[t]) for f, k in knows.items() for t in tom if t in k]
            return w
        def counts(w, x):
            who, whom, since = w
            return ((whom == x or not on("bound to the account")) and (since < block or not on("older than the block"))
                    and (who in contact or not on("only from who is a contact now")) and (who not in burnt or not on("burnt after a comeback")))
        for _ in range(rng.randint(0, 3)):                               # innocent newcomers, with today's link
            n += 1; x = f"new{n}"
            for f in friends:
                if rng.random() < .15: knows[f][x] = rng.randint(0, month)
            if guard and not any(counts(w, x) for w in words(x)): asked += 1
            assert guard or not asked, "B3: asked before anybody came back"
            contact[x] = month                                           # at once, or with V's yes
        if rng.random() < .5: tomlink = link                             # somebody passes the link on
        if rng.random() < .7 and (tomlink == link):
            n += 1
            if rng.random() < .5: tom[f"tom-n{n}"] = month
            x = rng.choice([t for t in tom if t not in contact and t not in blocked] or ["tom"])
            if x in blocked: continue
            by = [w for w in words(x) if counts(w, x)]
            if guard and not by:
                asked_tom += 1; blocked.add(x)                           # V says no: "This is Tom"
                if on("a new link after a comeback"): link += 1
                continue
            silent += 1; contact[x] = month
            if guard and x.startswith("tom-n"):
                assert all(w[0] in cheats or w[0] == "tom-b" for w in by), "B2: a new account came in unasked"
            del contact[x]; blocked.add(x); burnt |= {w[0] for w in by} if guard else set()     # V taps "This is Tom"
            contact.pop("tom-b", None) if "tom-b" in burnt else None
            if on("a new link after a comeback"): link += 1
            if on("asks after a comeback"): guard = True
            came.append(x)
            assert silent <= 1 + len(burnt), f"B1: {silent} comebacks without a question, {len(burnt)} friends burnt"
    return silent, asked_tom, asked, n, link

if __name__ == "__main__":
    N = int(sys.argv[1]) if len(sys.argv) > 1 else 60_000
    rng = random.Random(7); tot = [0] * 5; most = 0; hist = {}
    for _ in range(N):
        r = play(rng); tot = [a + b for a, b in zip(tot, r)]; hist[r[0]] = hist.get(r[0], 0) + 1
    print(f"{N} worlds of two years, no promise broken. Comebacks without a question: " + ", ".join(f"{k}: {100 * v / N:.1f} %" for k, v in sorted(hist.items())))
    print(f"comebacks that ended at the question: {tot[1] / N:.2f} a world; questions about innocent people: {tot[2] / N:.2f} of {tot[3] / N:.0f} newcomers")
    for rule in RULES:
        rng = random.Random(7)
        for i in range(N):
            try: play(rng, rule)
            except AssertionError as e: print(f"without '{rule}': world {i}: {e}"); break
        else: print(f"without '{rule}': no promise broken")
