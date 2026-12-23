"""Sentences of two languages whose main verb's language is known: mix.<lang>.<part>.tsv.

    python mix.py TEXTS MODEL LANG PART PARTS

TEXTS holds pairs.<lang>.tsv and links.<lang>.tsv; MODEL is spaCy's en_core_web_sm 3.8.0. A
stretch that hangs on the main verb (never the verb itself) is exchanged with the same stretch of
the translation. The label is the language of the main verb; of two sentences, of the longer one.
A line is: kind, 1 for right to left or 0, text.
"""

import collections
import random
import re
import sys

import spacy

TEXTS, MODEL, lang = sys.argv[1:4]
part, parts = int(sys.argv[4]), int(sys.argv[5])
nlp = spacy.load(MODEL, exclude=["ner", "lemmatizer"])
rng = random.Random(f"{lang}{part}")
rows = [l.rstrip("\n").split("\t") for l in open(f"{TEXTS}/pairs.{lang}.tsv", encoding="utf8")]
links = [l.rstrip("\n").split("\t")[1] for l in open(f"{TEXTS}/links.{lang}.tsv")]
work = [(r, k) for i, (r, k) in enumerate(zip(rows, links)) if i % parts == part]
# spoken Arabic for the formal words: one dialect per message (Levantine, Egyptian, Gulf, Maghrebi)
D = {
    "ماذا": "شو ايه وش شنو",
    "لماذا": "ليش ليه ليش علاش",
    "أين": "وين فين وين فين",
    "متى": "ايمتى امتى متى فوقاش",
    "كيف": "كيف ازاي شلون كيفاش",
    "الآن": "هلا دلوقتي الحين دابا",
    "هذا": "هاد ده هذا هاد",
    "هذه": "هاي دي هذي هاد",
    "ذلك": "هداك ده ذاك هداك",
    "جدا": "كتير اوي مرة بزاف",
    "جدًا": "كتير اوي مرة بزاف",
    "ليس": "مش مش مو ماشي",
    "ليست": "مش مش مو ماشي",
    "لست": "مش مش مو ماشي",
    "أريد": "بدي عايز ابغى بغيت",
    "يريد": "بدو عايز يبغى بغا",
    "تريد": "بدك عايز تبغى بغيتي",
    "نريد": "بدنا عايزين نبغى بغينا",
    "يريدون": "بدهم عايزين يبغون بغاو",
    "الذي": "اللي",
    "التي": "اللي",
    "الذين": "اللي",
    "سوف": "رح حـ راح غادي",
    "لدي": "عندي",
    "لديه": "عنده",
    "لديها": "عندها",
    "لدينا": "عندنا",
    "لديهم": "عندهم",
    "لديك": "عندك",
    "نحن": "احنا احنا حنا حنا",
    "أيضا": "كمان كمان بعد حتى",
    "أيضًا": "كمان كمان بعد حتى",
    "هناك": "في فيه في كاين",
    "يوجد": "في فيه في كاين",
    "فقط": "بس",
    "لكن": "بس",
    "ولكن": "بس",
    "هل": "",
    "لقد": "",
    "قد": "",
    "لم": "ما",
    "لن": "ما",
    "لا": "ما",
    "يمكن": "ممكن",
    "يجب": "لازم",
    "يمكنك": "فيك تقدر تقدر تقدر",
    "شيء": "اشي حاجة شي حاجة",
    "شيئا": "اشي حاجة شي حاجة",
    "جيد": "منيح كويس زين مزيان",
    "غدا": "بكرا بكره بكرا غدا",
    "أمس": "امبارح امبارح امس البارح",
    "ذهب": "راح",
    "ذهبت": "رحت",
    "يذهب": "يروح",
    "أذهب": "اروح",
    "رأيت": "شفت",
    "رأى": "شاف",
    "انظر": "شوف بص شوف شوف",
    "جاء": "اجا جه جا جا",
    "أعطني": "اعطيني اديني عطني عطيني",
    "الرجل": "الزلمة الراجل الرجال الراجل",
    "الأطفال": "الولاد العيال البزران الدراري",
    "نقود": "مصاري فلوس فلوس فلوس",
    "المال": "المصاري الفلوس الفلوس الفلوس",
    "سيارة": "سيارة عربية سيارة طوموبيل",
    "السيارة": "السيارة العربية السيارة الطوموبيل",
}


def dialect(ws):
    d = rng.randrange(4)
    out = []
    for w in ws:
        b = re.sub("[\u064b-\u0652]", "", w.strip("،؛؟.!,?"))
        r = D.get(w) if w in D else D.get(b)
        if r is None or rng.random() < 0.1:
            out.append(w)
            continue
        c = r.split(" ")
        c = c[d] if len(c) == 4 else c[0]
        if c:
            out.append(w.replace(b, c) if b in w else c)
    return out


OPEN = {
    "ar": "يا جماعة|والله|طيب|يعني|بصراحة|ان شاء الله|الحمد لله|معلش|يلا|بالله|حبيبي|اسمع|يا رب|على فكرة|عادي|تمام|ماشي|خلاص|هههه|صباح الخير|السلام عليكم|لو سمحت".split(
        "|"
    ),
    "he": "אחי|תשמע|יאללה|בסדר|נו|וואלה|בקיצור|חחח|תודה|סבבה|בעזרת השם|בבקשה|שבת שלום|רגע|דרך אגב".split("|"),
    "fa": "ببین|راستی|خب|والا|مرسی|سلام|باشه|ممنون|انشالله|عزیزم|خداییش|آره|لطفا|هههه".split("|"),
    "ur": "یار|اچھا|ویسے|شکریہ|السلام علیکم|ان شاء اللہ|بھائی|ہاں|سنو|پلیز|جی|ٹھیک ہے".split("|"),
}[lang]
EOPEN = "bro|ok|okay|so|btw|honestly|actually|sorry|please|hey|lol|omg|thanks|hi|yeah|no way|by the way|you know|I mean|wait|anyway|good morning|oh my god|seriously|well|dude|guys|haha|fyi|tbh|merci|bonjour|desole".split(
    "|"
)
P = ".,;:!?،؛؟۔"


def strip(w):
    return w.strip(P + '"()')


def candidates(doc, en, al, m):
    # word index of every parser token
    at = []
    k = 0
    for w in en:
        at.append((k, k + len(w)))
        k += len(w) + 1
    word = {}
    for t in doc:
        for i, (a, b) in enumerate(at):
            if a <= t.idx < b:
                word[t.i] = i
    out = []
    for t in doc:
        a, b = t.left_edge.i, t.right_edge.i
        if t.dep_ in ("ROOT", "punct", "det", "aux", "neg", "case", "mark", "cc", "prt"):
            continue
        if t.left_edge.i == t.right_edge.i and t.pos_ in ("PRON", "DET", "PART", "AUX", "ADP", "SCONJ", "CCONJ"):
            continue
        heads = [t2 for t2 in doc[a : b + 1] if t2.dep_ == "ROOT"]
        if heads or a not in word or b not in word:
            continue
        i, j = word[a], word[b]
        root = [x for x in doc if x.dep_ == "ROOT"][0]
        if i <= word.get(root.i, -1) <= j or any(
            i <= word.get(x.i, -1) <= j for x in root.children if x.dep_ in ("aux", "auxpass", "neg", "cop")
        ):
            continue
        f = [y for x, y in al if i <= x <= j]
        if not f:
            continue
        p, q = min(f), max(f)
        if any(p <= y <= q and not i <= x <= j for x, y in al):
            continue
        if (q - p + 1) > 3 * (j - i + 1) + 1:
            continue
        fin = any(x.tag_ in ("VBZ", "VBD", "VBP", "MD") for x in doc[a : b + 1])
        out.append((i, j, p, q, fin, t.dep_))
    return sorted(set(out))


def pick(c, n):
    rng.shuffle(c)
    got = []
    for x in c:
        if x[4] and rng.random() < 0.6:
            continue
        if x[5] == "conj" and x[4]:
            continue
        if all(x[1] < g[0] or g[1] < x[0] for g in got) and all(x[3] < g[2] or g[3] < x[2] for g in got):
            got.append(x)
        if len(got) == n:
            break
    return got


out = set()
tails = {0: [], 1: []}


def style(seg, rtl):
    """Written the way people type: dialect, lower case, less punctuation."""
    if lang == "ar" and rng.random() < 0.6:
        seg = [(d, dialect(x) if d else x) for d, x in seg]
    low = rng.random() < 0.6
    end = rng.random()
    text = " ".join(w.lower() if low and not d else w for d, x in seg for w in x)
    if end < 0.6:
        text = text.rstrip(".۔")
    if end < 0.3:
        text = text.rstrip("?؟!")
    if rng.random() < 0.3:
        text = re.sub("[،,]", "", text)
    if low and rng.random() < 0.3:
        text = text.replace("'", "")
    return " ".join(text.split())


def put(kind, rtl, text):
    if re.search("[A-Za-z]", text) and re.search("[\u0590-\u08ff]", text):
        out.add((kind, rtl, text))


def swap(base, other, cut, rtl, lo, hi):
    """The words lo..hi of base with some stretches in the other language."""
    seg = []
    i = lo
    while i <= hi:
        if i in cut:
            b, x = cut[i]
            seg.append((1 - rtl, [strip(w) for w in x if strip(w)]))
            i = b + 1
        else:
            seg.append((rtl, [base[i]]))
            i += 1
    return seg


def sides(g, rtl, en, fo):
    return ((g[2], g[3]), fo, (g[0], g[1]), en) if rtl else ((g[0], g[1]), en, (g[2], g[3]), fo)


rows_ = [w for w in work if len(w[0][1].split()) <= 9 or rng.random() < 0.45]
docs = nlp.pipe((r[1] for r, _ in rows_), batch_size=512)
for (r, k), doc in zip(rows_, docs):
    src = "n" if r[0][0] == "n" else "m"
    en, fo = r[1].split(" "), r[2].split(" ")
    al = [tuple(map(int, x.split("-"))) for x in k.split()]
    if len(al) < 2:
        continue
    root = [x for x in doc if x.dep_ == "ROOT"]
    if len(root) != 1:
        continue
    verbless = root[0].pos_ not in ("VERB", "AUX")
    c = candidates(doc, en, al, len(fo))
    for rtl in (1, 0):
        base, other = (fo, en) if rtl else (en, fo)
        if not (verbless and rng.random() < 0.5):
            got = pick(list(c), rng.choice((1, 1, 1, 2, 2, 3))) if c else []
            cut = {}
            for g in got:
                (a, b), _, (p, q), _ = sides(g, rtl, en, fo)
                cut[a] = (b, other[p : q + 1])
            seg = swap(base, other, cut, rtl, 0, len(base) - 1)
            own = sum(len(x) for d, x in seg if d == rtl)
            tag = rng.random()
            kind = src + lang
            if tag < (0.12 if got else 0.4):
                x = rng.choice(EOPEN if rtl else OPEN).split(" ")
                seg.insert(0, (1 - rtl, x)) if rng.random() < 0.7 else seg.append((1 - rtl, x))
                if not got:
                    kind += "-tag"
            if (got or tag < 0.4) and own >= 1 and (own >= 2 or rng.random() < 0.6):
                put(kind, rtl, style(seg, rtl))
        # a noun phrase alone, with its noun or a part of it in the other language
        if rng.random() < 0.35:
            np = [
                g for g in c if g[1] - g[0] >= 2 and not g[4] and g[5] in ("nsubj", "dobj", "pobj", "attr", "nsubjpass")
            ]
            if np:
                n = rng.choice(np)
                inner = [g for g in c if n[0] <= g[0] and g[1] <= n[1] and n[2] <= g[2] and g[3] <= n[3] and g != n]
                ones = [
                    (i, i, j, j, False, "w")
                    for i, j in al
                    if n[0] <= i <= n[1]
                    and sum(a == i for a, _ in al) == 1
                    and sum(b == j for _, b in al) == 1
                    and len(strip(en[i])) > 3
                ]
                inner += ones
                if inner:
                    g = rng.choice(inner)
                    (a, b), _, (p, q), _ = sides(g, rtl, en, fo)
                    (lo, hi), _, _, _ = sides(n, rtl, en, fo)
                    seg = swap(base, other, {a: (b, other[p : q + 1])}, rtl, lo, hi)
                    own = sum(len(x) for d, x in seg if d == rtl)
                    all_ = sum(len(x) for d, x in seg)
                    if own >= 2 and own * 2 >= all_:
                        put(src + lang + "-np", rtl, style(seg, rtl).strip(".۔"))
        # two sentences, one in each language: the longer one carries the message
        if len(base) <= 8:
            other_side = tails[1 - rtl]
            if len(other_side) > 50 and rng.random() < 0.25:
                o = other_side[rng.randrange(len(other_side))]
                me = (rtl, [w for w in base])
                ot = (1 - rtl, o)
                me[1][-1] = strip(me[1][-1]) or me[1][-1]
                n, m = len(base), len(o)
                if n != m and max(n, m) >= 1.25 * min(n, m):
                    y = rtl if n > m else 1 - rtl
                    seg = [me, ot] if rng.random() < 0.5 else [ot, me]
                    put(src + lang + "-two", y, style(seg, y))
            tails[rtl].append([strip(w) or w for w in base])
            if len(tails[rtl]) > 4000:
                tails[rtl].pop(rng.randrange(4000))
out = sorted(out)
with open(f"{TEXTS}/mix.{lang}.{part}.tsv", "w", encoding="utf8") as f:
    for x in out:
        f.write("%s\t%d\t%s\n" % x)
print(lang, part, len(rows_), len(out), sum(x[1] for x in out), dict(collections.Counter(x[0] for x in out)))
