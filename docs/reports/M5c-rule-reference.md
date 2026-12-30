# M5c blocking: the word and the rule, from the text alone

*Reference implementor, 2026-12-30.*

**Text:**
- `docs/spec/M5c-blocking.md` on `claude/m5c` at 814ce468: §3.1, §3.3, §3.4 and §3.6;
- the brief's "One change to the spec, found while planning".

I built the model before reading `docs/reports/blocking-models/rule.py`, and read it only for §5. I read nothing else in that folder.

**Code (`reference/blocking/`):**
- `word.py`: the 16-byte words;
- `word_vectors.py`: ten words;
- `door.py`: the rule;
- `door_cases.py`: 6 cases;
- `door_laws.py`: the laws of §3.6;
- `door_compare.py`: against `rule.py`.

## 1. Summary

- **The word.** It is masked (kind ‖ 30 random bits) ‖ 12-byte tag. Ten vectors read back. A changed bit, or another secret, is refused. Six things are open (§2), among them the labels: §3.1 names `KEY_TAG` and `KEY_MASK` but gives no strings, so the vectors use placeholders.
- **The rule.** It is a function of the set of ops at a moment, in whole milliseconds, with the 31-step table. The answers for a key are "in", "wait until", "new key", "plain" and "trickle":
  - "plain": an introduction that doesn't count;
  - "trickle": the door remembers, so strangers come one by one.

  The series 2 h → 1 day → 12 days → 60 days comes out as §3.4 says.
- **The laws** (20 000 random histories) hold under my readings, except where the text contradicts itself:
  - Law 2 fails for a blocked friend's introductions, which §3.3 makes void.
  - "The door remembers" in §3.4 sits against laws 7 and 9, depending on whether a trickle counts as waiting.
  - Under one reading of "words after which it came", law 4 breaks.
- **Against `rule.py`:** with its readings, the same answers in all 1 500 histories, at all their moments. With mine, two readings decide most of the 640 histories that differ: what "came after a word" means, and which public copies a word shuts. Each reading's own count is in §5.

## 2. The word: where two programs can differ

**What the text leaves open:**
1. **What is under the tag:** the plain 4 bytes, or the masked ones. Only the plain ones work: the mask is made from the tag, so a tag over the masked bytes would go round in a circle. The text should say "the plain 4 bytes".
2. **The 4 bytes:** big-endian or not, and where the kind sits. I took u32 big-endian with the kind in the top 2 bits: `plain = kind << 30 | r`.
3. **The order:** masked ‖ tag, or tag ‖ masked. I took the first.
4. **The kinds.** The 2 bits are 4 values, but §3.1 doesn't number them:
   - It speaks of given, public and the code on V's screen.
   - §3.4's table has given, group, introduction and public. But a group and an introduction are not copies of the link, and an introduction has its own word (§3.3).
   - I took 0 given, 1 public, 2 screen, 3 unnamed. A kind-3 word with a good tag reads as real: should it?
5. **The labels:** `KEY_TAG`, `KEY_MASK`, `INTRO` and `INTRO_TAG` are names only. I used `hushpeer/v1/block/key-tag`, `…/key-mask` and `…/intro`, which are placeholders. `derive_key` is BLAKE3's derive-key mode with 32 B out, and `keyed_hash` BLAKE3's keyed mode (M0 §2.8).
6. **The introduction word** `keyed_hash(derive_key(INTRO, V's and Clara's secret), day ‖ n ‖ account, or zeros)[..16]`:
   - Which secret "V's and Clara's" is.
   - The day: I took u32 big-endian days since 1970, UTC.
   - `n`: I took u8.
   - The account: 32 B, or 32 zero bytes.
   - That V reads it by trying every friend, the last 7 days, `n` < 10 and both account forms: 140 hashes for each friend.
   - `INTRO_TAG`'s "address key set ‖ week" has no encoding either.

## 3. The rule: my model

**The ops:**
- came(account, key);
- block(account, person), where several accounts can be one person ("This is Tom");
- unblock(person);
- word(account);
- takeback(word);
- open_now;
- let_members(group);
- wrote(account).

The ops are taken in (time, id) order, ignoring copies, up to the moment asked.

**For each kind of key:**
- **A given key** is dead while a blocked account has come by it.
- **A public copy:** for each word in time order,

  `w = min(60 d, max(2 h, max over earlier words j of f·halve(w_j, t − t_j)))`,

  with f = 12 if the account came after word j, else 1. A word shuts its person's public copies for `[t, t + w)`. An Open now after it ends that window. After the window, "the door remembers": while the largest w, halved down to now, is still at least 2 h, strangers come one by one, at most a day apart.
- **Halving:** `T[d] = round(2^30 · 2^(−d/30))`, exactly, for d = 0 to 30. Between two days, `f = T[d] − ((T[d] − T[d+1]) · ms) // DAY`. Then `(w · f) >> (30 + k)` for k whole 30-day halvings, and 12 times only after the halving.
- **A group** is closed for everybody V hasn't written to alone, after a word on somebody who came by it, until "Let members write to me again".
- **A friend:** each word on somebody they introduced makes a rest of 90 days, or a year if an earlier word on another person stands. A blocked friend's introductions are void.

## 4. The rule: where two programs can differ, and the laws

The counts are from `door_laws.py 20000 2`: histories whose answer at a fixed moment differs from my default.

| reading | other choice | differs | law |
|---|---|---|---|
| "words after which it came": which arrival | the first | 0 at that moment | **law 4 breaks** (508): a second key dated earlier turns a 12 into a 1 |
| | the latest public arrival before the word (`rule.py`) | see §5 | holds |
| which public copies a word shuts | its own account's | 276 | holds |
| | every public copy | 989 | law 2 breaks |
| | every copy that any worded account used (`rule.py`) | see §5 | holds |
| do all words make the chain, or only those on somebody who came by a public copy (`rule.py`) | | 688 | holds |
| the table rounded down | | 10 (ends up to 12 ms apart) | holds |
| the line rounded as Python's `//` does on a negative slope (Rust's `/` rounds toward 0) | | 25 (up to 48 ms) | holds |
| 12 times before halving | | 642 (a few ms); **overflows i64** at 60 days | holds |
| halve by the whole 30 days before the table (`rule.py`) | | 6 of 2 116 waits end up to 12 ms apart | holds |
| Open now also ends the memory | | 83 | holds |
| an unblock leaves a given key dead "for good" (the table says "dead for good", §3.4 also "an unblock takes its part away again") | | 789 | law 2 breaks |
| "the second time" per word, not per person | | 123 | holds |

**What the text itself contradicts:**
- **Law 2 against §3.3.** "A blocked friend's introductions are void", yet "a key that no blocked person has used is always open". The friend didn't use their own introduction key. 4 461 hits.
- **"While the door remembers … strangers come in one by one, w apart"** against laws 7 and 9.
  - The memory lasts up to 215 days after V's last word.
  - If that counts as waiting, law 7 ("nobody longer than 60 days after V's last word") breaks, and so does law 9 after "Open now" (817 hits), unless Open now also ends the memory.
  - `rule.py` has no memory at all.
- **Ties at the same millisecond:**
  - an arrival at the ms of a word (`rule.py`: after it; mine: not);
  - an Open now at the ms of a word (`rule.py`: doesn't end it; mine: by op order).

  They never decided in random times, but the text should say.

**Not in `rule.py`:**
- "This is Tom" as one person with several accounts;
- taking back one word rather than everything about an account;
- "whoever V has written to alone" for a group;
- a blocked friend.

## 5. Against `rule.py`

`door_compare.py <rule.py> 1500` makes histories the way `rule.py` makes its vectors (seed 20261230) and translates them to my ops. It asks both models at every op's moment and the ms after, about 29 moments a history; `rule.py` is given only the ops up to that moment.

| | histories that differ |
|---|---|
| my readings | 640 |
| `rule.py`'s readings | **0** |
| theirs, but "came" as mine (the last arrival, by any key, also after the word) | 634 |
| theirs, but the person's copies only | 491 |
| theirs, but "the second time" as mine | 3 |
| theirs, but the tie, the halving order, the memory or the Open-now tie as mine | 0 each |

The two tables are equal.

**The differences, each with its shortest history:**
1. **"After which this account came."**
   - The shortest history: account 1 has two words, then comes by public:1. I shut public:1; `rule.py` doesn't, because the account has no public arrival before its words.
   - The text says "came", by any key and at any time; `rule.py` takes the latest public arrival before the word. `rule.py`'s choice is the cleaner one, and it keeps law 4.
2. **Which copies a word shuts.**
   - The shortest history: account 1 came by public:2, account 2 by public:1. Account 2 is worded, and much later account 1. At that second word, `rule.py` shuts both copies, and I shut only public:2.
   - The text: "The door, for public copies that he has used". That supports the person's copies, but it is written for one Tom. With two different pests, `rule.py` shuts every public copy that any of them used.
3. **"For a year from the second time on."**
   - In a 13-op history, mine gives a year where `rule.py` gives 90 days.
   - `rule.py`'s reading: a year if somebody came by the friend after an earlier word.
   - Mine: a year if an earlier word on another person stands.
   - The text allows both. `rule.py`'s is the better one: the friend sent somebody again after being warned.
