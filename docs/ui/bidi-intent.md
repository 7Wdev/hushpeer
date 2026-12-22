# Writing-direction intent for mixed-language text

The [December editing and model update](mixed-edit-disclosure.md) covers symbol insertion,
grapheme editing, IME composition and undo affinity. Round 13 (2026-12-22) audited the whole
system on messages it had not been built against; what that changed is marked "round 13" below.

Status: built 2026-11-30 (UI session, owner request). Code: `crates/hushpeer-core/src/bidi_intent.rs`,
corpus and trainer `crates/hushpeer-core/src/intent_corpus.rs`, display in
`crates/hushpeer-ui/src/{bidi,paragraph,fx_text,smart_input}.rs`. Verified on Linux (unit tests,
headless screenshots, typing through the X11 input path with `xdotool`); Windows type-checked only.

## The problem

Every mainstream editor and messenger lays out a paragraph in the direction of its first strong
letter (Unicode UAX #9, rules P2-P3). Writers who mix Arabic or Hebrew with English hit three
failures daily:

1. **Wrong paragraph direction.** "Hey حبيبي كيف حالك؟" is an Arabic sentence but starts with an
   English greeting, so it is laid out left to right and the question mark lands in the middle.
   "محمد said he'll be late" is English that starts with a name.
2. **Scrambled embedded runs.** Inside an Arabic or Hebrew sentence, an English phrase with
   punctuation ("Hello, how are you"), a phone number ("+972 50 123 4567"), a time range, a link,
   a hashtag or a version ("v2.0") is split and reordered by the neutral-resolution rules.
3. **Editing.** The text field shows something different from the sent bubble, and the caret
   jumps unpredictably at direction boundaries.

## What Hushpeer does

### 1. Matrix-language direction (`paragraph_intent`)

Code-switching research describes a *matrix language* that supplies a sentence's grammar
(function words, affixes, punctuation) and an *embedded language* that contributes words or
phrases. The paragraph's direction should be the matrix language's, not the first word's.

The tokenizer (`tokenize`) separates words of each direction (keeping every diacritic with its
letter), numbers, technical tokens (links, e-mail, @mentions, #hashtags, paths, code, letter-digit
codes such as `v2.0`), emoji, spaces and punctuation. Technical tokens and numbers are not
evidence for either language.

Features (`Features`, each in [-1, 1], positive meaning right to left):

| Feature | Meaning |
|---|---|
| word balance | (RTL words - LTR words) / all words |
| function balance, margin | function words of each side (English and main Latin-script languages; Arabic standard and colloquial, Persian, Urdu, Hebrew, Yiddish), normalised for diacritics and alef forms |
| first, last word | direction of the first and last word |
| RTL punctuation | ؟ ، ؛ ۔ ٪ ״ ׳ ־ present |
| RTL prefix | Hebrew one-letter prefix + hyphen before a Latin word or number ("ב-Zoom", "ה-API"), Arabic "الـ" before a Latin word |
| Arabic-Indic digits | present |
| embedded-looking LTR | share of LTR words that are capitalised non-function words (brands, names, acronyms) |
| set phrases | greetings, blessings and thanks inside the message ("إن شاء الله", "thank you"): they say little about the language around them (round 13) |
| word ratio, run balance | log of the ratio of the two word counts; balance of the numbers of separate stretches (round 13) |
| quotation frame | the words around a quotation, not those in it |
| opening, each way | the message opens with two words of one language after greetings, calls and names (round 13) |
| conversation prior | direction of the conversation's last 30 messages (`HushpeerApp::refresh_direction_prior`) |

A logistic model combines them (`MODEL`). Text with letters of only one direction never reaches
the model; text with no letters takes the conversation prior; a paragraph that starts with a
direction mark (RLM or ALM: right to left; LRM: left to right) takes that direction
(`explicit_direction`).

Function words count only where their language has at least two words: a lone "e" typed into an
Arabic sentence is an embedded letter, not Italian "and". A word with an insertion of the other
direction ("eعديb") counts as one word of its outer direction, as it is displayed.

**A line does not turn back and forth while it is typed** (`settled_direction`, round 13).
`paragraph_intent` reads a text as finished. Halfway through a sentence that is a guess, so the
composer remembers the direction each paragraph is shown in and turns it only when the model
gives the other one at least 0.7 (`TURN_CONFIDENCE`). Typing the 167 evaluation messages letter
by letter turns lines 100 times, of which 97 cannot be avoided (the first letter is of the other
language); 5 messages turn twice. Without the memory: 122 turns, 13 messages twice. The price is
that 160 of the 167 end in the labelled direction instead of 164. What was shown is what is sent:
a paragraph the receiver would read the other way starts with a direction mark.

Before round 13 a fixed rule did this job, for finished messages too: "the first two words set
the direction". On new messages it overruled the model where the model was right (8 of its 12
mistakes), so it is gone; opening words are now two features the model weighs.

**Training.** `train_intent_model` (an ignored test, pure Rust, no dependencies) fits the model
with Newton's method and L2 regularisation on generated messages only: the template sentences of
`intent_corpus.rs`, quoted speech, and 6 000 messages built from separate clauses, greetings,
names, nouns, subjects, reported speech and tails (`intent_training.rs`). It gets 95.9 % of them
right, and 96.4 % of newly generated ones. Retrain with:

```
cargo test -p hushpeer-core --release --lib train_intent_model -- --ignored --nocapture
```

**Evaluation.** Three hand-written sets, none used in training:

| Method | Labelled (86) | Development (81) | Sealed (80) |
|---|---|---|---|
| First strong letter (UAX #9, every OS today) | 38.4 % | 37 | 35 |
| 40 % word ratio (as in Closure's and Android's `estimateDirection`) | 97.7 % | 80 | 77 |
| Hushpeer before round 13 | 100 % | 69 | 73 |
| Hushpeer now | 100 % | 78 | 80 |

The labelled set is the old one. Its 100 % said little: the rules had been written against it,
and on new messages the old system did worse than counting words. The other two sets
(`intent_blind.rs`) were written before the model was changed. The development set was studied
while improving it; the sealed set was scored in total before and once after, and its mistakes
were never looked at. All three were written by the implementor, so they show progress, not
accuracy in real conversations.

On paragraph direction alone, counting words is a strong rule: it is two messages better on the
development set and three worse on the sealed one. The larger difference is in the steps below,
which neither baseline does.

### 2. Learning on the device (`bidi_learn.rs`)

The shared model is the same on every device, so a message reads the same everywhere. What the
person types is laid out with their own adjustment of it (`Personal`), learnt on their device:

- **Corrections.** Ctrl+Shift+D (⌘⇧D on macOS) turns what is being written to the other
  direction, and pressed again returns to automatic. When such a message is sent, each paragraph
  is learnt until the model agrees with it (probability at least 0.75, at most 25 steps of rate
  0.4) and its typing states a little (rate 0.1).
- **Sent messages.** Every typing state of a sent paragraph (each prefix ending at a word) should
  have shown the direction the whole paragraph got; those the composer showed the wrong way are
  learnt with rate 0.08. If that costs the finished message its direction (below 0.6), the
  finished message is learnt again (round 13).

What is learnt is seventeen numbers added to the shared bias and weights, each bounded by ±1.5
and all together by 2.0, and pulled back towards zero with every step (0.2 %); no words or text
are kept. They are stored in `direction.hpdir` beside the app's state (magic `HPDIR1`, version,
lesson count, bias, weights, CRC-32; any other length, magic, version, checksum or an
out-of-bounds value is rejected and learning starts afresh). Version 1 records (ten weights) are
read and keep what they learnt.

Where the person's model and the shared one disagree on a paragraph being sent, that paragraph
starts with a direction mark, so every receiver sees the direction the sender saw. Editing a sent
message removes the marks and keeps the direction forced only if the person's model would not
give it now.

Measured (`bidi_learn` tests): after three corrections of "name + Arabic" messages to right to
left, a new one ("Omar جاب الأكل معه") follows and the labelled set stays at ≥ 95 %; ordinary use
keeps it at 100 %. After 30 deliberately wrong corrections in a row, 29 of the 30 taught messages
follow them and 54 of the 56 others are still right.

### 3. Context

Messages are resolved per paragraph; a short or letterless paragraph inherits the message's
overall direction, and the conversation's recent direction breaks ties, so "😂😂" or "10:30" in an Arabic chat aligns right.

### 4. Isolation for display (`isolate_line`, `display_line`)

At display time only (stored text never changes), each line gets Unicode isolates:

- links, e-mail, paths, code, letter-digit codes: LRI ... PDI; mentions and hashtags: FSI ... PDI
  (their own first letter decides);
- in a right-to-left paragraph, numbers with separators, and runs of numbers separated by single
  spaces (phone numbers): LRI ... PDI;
- embedded phrases of the other direction, from the first to the last word of a run without a
  word of the paragraph's direction, with their inner spaces and punctuation; punctuation attached
  to the phrase's last word stays with it when the sentence continues, and stays the sentence's
  own at the paragraph end; brackets and Arabic/Hebrew punctuation always stay outside.

- **words with an insertion of the other direction** (`framed_words`): a word (no spaces)
  whose first and last letters or digits share a direction, with letters of the other direction
  between them, keeps its outer direction, and each inner run is isolated in its own:
  "eb" with an Arabic word typed between its letters shows e, the Arabic word, then b, in an
  Arabic sentence too (Unicode alone swaps e and b); "123عدي456" keeps 123, then عدي, then 456
  (without the inner isolate, Unicode turns 456 into an Arabic number that moves next to the
  Arabic word); "عرebبي" stays an Arabic word inside English text. The phrase rules treat such a
  word as one word of its outer direction. Words whose two ends differ ("عربيeb", "الiPhone",
  "ב-Zoom") are a prefix or suffix, not an insertion, and keep the default order;
- **numbers with the words they belong to**: a number right after a phrase of the other
  direction joins it ("iPhone 15", "Windows 11", "Python 3.12" inside Arabic or Hebrew; "سورة 5"
  inside English), as the Unicode algorithm itself would join them; inside Arabic or Hebrew, a
  number right before an English word joins it as a quantity and its unit ("5 GB", "100 km",
  "3 iPhones"), which plain Unicode shows as "GB 5". Numbers in a run separated by single spaces
  (phone numbers) are never split.

Checked with the `unicode-bidi` crate (the bidi engine of cosmic-text) on: the in-word insertion,
the number insertion, versions, quantities, phone numbers, "iOS 18 beta", "hello 123 world" and
"الiPhone"; see the tests `a_word_keeps_its_direction_around_an_insertion_of_the_other` and
`numbers_stay_with_the_english_words_they_belong_to`.

- **codes, links and file names with the words they belong to** (`phrase_words`, round 13): in a
  right-to-left paragraph one that stands a single space from an English word is part of its
  phrase: "GPT-4 Turbo", "send report.pdf please", "COVID-19 vaccine", "node.js server v2.0".
  Before, each was isolated alone and drawn on the wrong side of its word ("Turbo GPT-4").
  Mentions and hashtags still stand alone.

**Embeddings and overrides in a message have no effect** (round 13). Nothing in Hushpeer writes
U+202A to U+202E; in a received message they can disguise it ("photo_" + RLO + "gpj.exe" was drawn
"photo_exe.jpg"). `display_line_with` replaces them by word joiners before layout, and attachment
names lose them when encoded and decoded (`without_overrides`).

**Pinned levels: the same order on every engine** (`display_line`, round 9). Isolates say how a
line should read, but not every engine follows them. On Windows, DirectWrite drew the owner's
"كتابة عربي وانجليزي eعديb" as "b, the Arabic word, e", which is exactly what an engine that
ignores isolates draws (the test `an_insertion_inside_a_word_reads_in_order_on_every_engine`
reproduces it). Replacing isolates by the older embeddings (LRE/RLE/PDF) is not equivalent:
it changed 14 of 1 032 lines, "123عدي456" among them. So Hushpeer resolves each line itself, with
the Unicode Bidirectional Algorithm in the `unicode-bidi` crate (UAX #9 with isolates and the
line rules; owner-approved dependency, already in the build through gpui-base and cosmic-text),
and hands the engine each run of one level with that level pinned:

- the line starts with the paragraph's mark (RLM or LRM), so its direction does not depend on its
  first letter;
- a run above the paragraph's level is wrapped in directional overrides up to its level, one
  level at a time (RLO opens the next odd level, LRO the next even one), then as many PDFs;
- a run at the paragraph's level is put between two marks of the paragraph's direction, so
  spaces and punctuation in it cannot resolve the other way;
- explicit formatting characters the text itself contains are replaced, for display only, by a
  word joiner (same length, invisible, ignored by the algorithm), since their effect is already in
  the resolved levels.

With every character's direction and level fixed, an engine has nothing left to decide;
overrides and marks have been part of the algorithm since its first version, so DirectWrite,
CoreText and cosmic-text draw the same order. A line of one direction is left unchanged (with
the mark only when its first letter would give the other direction). Measured: on 1 064 lines
(the labelled messages and the display cases, every word-by-word typing state, both paragraph
directions), the pinned line reads exactly as the isolated one, whether or not the engine follows
isolates, and every offset maps there and back (`pinned_lines_read_the_same_as_isolated_ones_on_any_engine`).
On Windows, `pinned_bidi_levels_are_drawn_in_order` in `vendor/gpui-pre-windows` asserts the
order DirectWrite draws for the framed word, "iPhone 15" and "123عدي456"; on a GitHub Windows
runner (run 46727505419) DirectWrite drew the isolated framed word b-word-e, exactly as with no
controls at all, and the pinned one e-word-b.

### 4b. Islands: a phrase with something typed inside it (`bidi_islands.rs`, round 10)

"hello عربي world" inside an Arabic sentence is either two English words with an Arabic word
between them (read right to left with the sentence: "world", "عربي", "hello" from the left) or
the English phrase "hello world" with an Arabic word put inside it (read "hello عربي world" from
the left). The characters are the same; what differs is how the text was made and what it means.
An **island** is a phrase that reads as one unit in its own direction, whatever is inside it.
Hushpeer finds islands from three kinds of knowledge, strongest first:

1. **How it was written** (`insertion_island`, `adjust_islands`; `SmartInput`). The composer sees
   edits. Typing the language of the caret's context (the paragraph's, or an island's) between
   letters of the other direction puts it inside a phrase of that direction: the phrase, from the
   letter after the nearest letter of the context's direction to the letter before the next one,
   snapped to whole tokens ("-٥", never "٥" alone), becomes an island. Typing at a phrase's end, or
   in order, makes none. Islands follow every edit like a text attribute (an insertion strictly
   inside grows one, one at either end stays outside, deletions shrink it; an island whose
   insertion is deleted disappears), and take part in undo and redo.
2. **Grammar** (`inferred_islands`), for text with no history (received, pasted). By the
   matrix-language frame model of code-switching (Myers-Scotton), a stretch of the embedded
   language is a well-formed phrase of it: English inside Arabic cannot end on "the", "my", "of",
   "and", "is" (`LTR_CONTINUING`), nor Arabic or Hebrew inside English on "في", "من", "على", "של",
   "עם" (`RTL_CONTINUING`). When such a stretch is followed by one to three words of the
   paragraph's language and then the other language again, those words are inside the phrase:
   "شفت the عربي version امبارح", "part of الخطة الجديدة plan", "the חדש car". A score combines the
   cues (dangling word +3.5, a pair the conversation knows +3.0, one inserted word +0.6, a
   grammar word of the paragraph's language inside −1.2, threshold 2.5); it never reaches across
   sentence punctuation, around more than three words, or between one-letter labels ("a أو b").
3. **The conversation** (`PhraseMemory`). Adjacent word pairs of the last 300 messages of the
   chat on screen, hashed, in memory only (never stored): "hello world" said earlier makes a later
   "hello عربي world" an island. Only lines with letters of both directions are laid out again
   when the memory changes (`bidi::context_fingerprint`).

**Numbers follow the language being typed** (`typed_number_island`, round 11). A digit has no
direction of its own, so where it goes depends on the language being typed, which only the
composer knows: the **typing direction** is that of the last letter typed, or, after the keyboard
layout changes and before a letter is typed with it, the layout's (`bidi::keyboard_rtl` reads
GPUI's `keyboard_layout()`: a Windows layout id such as "00000401" by its language, a macOS input
source or a Linux layout by name; `SmartInput` follows `on_keyboard_layout_change`). A number
typed right after a word of the typing direction belongs to that word and reads on from it, on
its side: "7" typed with the Arabic keyboard after "عربي" inside "df5عربي6df" goes on the Arabic
word's left, not into "6df" (the owner's report); "5" typed after "عربي" in an English sentence
goes on its left with the Arabic keyboard, on its right with the English one. When the number
does not already land there (`screen_order` says where every character lands), the word (from
its first letter, or the island it already ends) and the number become an island of the typing
direction, which later digits and separators extend ("7", "78", "7.5"). Only numbers follow the
keyboard; sentence punctuation stays the sentence's (section 4).

**What is typed appears where the caret is drawn** (`islands_after_typing`, round 12; the
owner's report: the caret drawn on the right of "اشغال", before the word in Arabic reading,
and "8" typed with the Arabic keyboard landed on the far side of the "7"). Every keystroke goes
through one pipeline, shared by the composer and the tests:

1. the caret's spot before the edit (`caret_spot`): the character it belongs to (the one
   before it after typing, Backspace or a click on its trailing side, else the one after it)
   and the edge it is drawn on, from that character's **resolved level** (the composer draws
   the caret from the same levels, `DisplayLine::level_at`, so a digit next to Arabic has its
   caret on the side the next digit goes);
2. the island rules above (an insertion inside a phrase or a token; a number in the language
   being typed);
3. when what is typed **continues** what the caret touches (`continues_at_caret`: a letter in
   that letter's language, a digit next to a digit, a digit next to a letter of the language
   being typed) but would not be drawn right there (`appears_at`, from `screen_order`), the
   smallest change of structure that puts it there is taken: an island that begins or ends at
   the caret takes it in, or the word the caret is against and what was typed become an island
   of the language being typed. Changes that keep the language being typed with its own kind
   come first. Spaces, punctuation and text that starts a run of the other language keep the
   phrase rules (an English letter typed against an Arabic word joins the English phrase that
   follows; a sentence's last punctuation is its own).

Two rules came out of checking every caret position: inside an island, only letters frame a word
(`framed_words_with`; digits have no direction of their own, so "8عربي7" typed in Arabic is not
"123عدي456"), and a number grows forward only over digits already typed in that language ("75"
typed into "#2|026" leaves "026" to the tag).

Typing the other language **inside one token** (a word, number, code or tag) of the other
direction is an insertion even with no letter after it: "#4|2" at the end of a line makes
"item #4…2" an island, so the tag keeps its direction instead of turning with its first letter.

**A click means the gap, typing means the text** (`bidi_caret.rs`, round 13). Between two
characters on screen there can be two places in the text, and which one a letter must go to in
order to appear in that gap depends on its language. So the caret stands for one of three things
(`SmartInput::aim`):

- *a gap on screen*, after a click or an arrow key. `type_in_gap` looks for the place in the
  displayed line from which the typed text appears in that gap with nothing else moving: the
  caret's own place first, then the nearest other. If there is none, the nearest place on the
  other side of a space next to the gap; if none either, the phrase rules above.
- *a place in the text*, while typing, after Home and End, and when the keyboard's language
  changes. `landing` lays the line out with the next letter of the language being typed, and the
  caret is drawn there: at the end of "عندي اليوم meeting" it stands right of "meeting" with an
  English keyboard, and moves to its left when the keyboard changes to Arabic.
- *a deletion*: it stays with the character the next Backspace or Delete removes.

Measured on 167 messages: a letter, digit or space of each language typed in every gap, clicked
from both sides, 44 140 keystrokes, nothing left out: 97.6 % appear in the gap, 1.9 % on the other
side of a space next to it, 0.6 % elsewhere. The remaining ones are mostly beside punctuation at a
change of direction ("سلام! How"), where no place in the text gives that picture. Cost of a
keystroke in a gap, release build: median 0.2 ms, worst 1.7 ms in 200 bytes of text; 0.8 and
5.4 ms in 1 000; 2.6 and 18.8 ms in a single 4 000-byte paragraph. Drawing the caret: 0.2, 0.6
and 2.2 ms, only when the line, the caret or the language changed.

**Islands travel with the message** (`serialize`, `extract`). On send, each island becomes a
Unicode isolate (LRI or RLI ... PDI) around the phrase, so every reader, on any device and in
any app that follows isolates, sees what the writer saw; editing the message gets the bare text
and its islands back; so does pasting it. Phrases found only from the conversation are written too
(round 13), so a receiver without that conversation sees the same picture. Search ignores marks,
isolates and joiners in messages and in what is searched for. Isolates already in a text are islands too (`content_islands`), also when a
soft wrap splits them across lines (`DisplayLine::new_in` clips the paragraph's islands to each
line).

**Layout with islands** (`isolate_with_islands`). Outside an island, `isolate_line`'s phrase
rules see it as one word of its direction (a stand-in word of the same byte length keeps every
offset); inside, it is laid out as a paragraph of its own direction, recursively, so islands
nest. Inside links, addresses, codes and tags, letters of the other direction are isolated too,
like an insertion inside a word: "https://example.com/عربي/1" keeps "/1" last, and in
"@عربيali_99" the "ali_99" stays whole.

**Pinning keeps every separator** (found by the stress test below): isolate characters have a
bidi level of their own and separate the runs around them; `pin_levels` keeps each as a
zero-width mark at its level, so two runs at one level that an isolate separated ("٨" and
"big" in "الساعة ٨big مساءً") are not merged and swapped.

**Stress test** (`bidi_stress.rs`). Generated lines: 23 Arabic, Hebrew, Persian and Urdu sentence
frames × 62 English, German, Spanish, Turkish and French things (brands with numbers, quantities,
dates, times, phone numbers, money, percentages, ranges, negative numbers with "-" and "−", sums,
ordinals, fractions, versions, links, addresses, mentions, tags, emoji), 13 English, French,
German, Spanish and Turkish frames × 25 Arabic, Hebrew and Persian things (Arabic-Indic and
Persian digits, "١٢٫٥", "٥٠٪", "-٥", "₪50"), pairs of things in one line, and every word-by-word
typing state of each: 9 363 lines. Then the other language typed at every offset inside every
thing (between its words and inside its words, letters and numbers): 3 786 insertions. Every line
is checked for what a reader would notice: no word, number or link scrambled or split (Latin
words and digit groups left to right, Arabic and Hebrew words right to left, a sign before its
digits; a token with both directions in runs that keep their order), words of an embedded phrase
in the phrase's order, a number with the word it belongs to ("iPhone 15", "5 GB"), islands in
their own order, the same picture on engines with and without isolate support, every offset
mapped there and back. Result: 0 problems in 9 363 lines and 3 786 insertions (after fixing the
three faults it found: segments of other-direction letters inside links and tags, islands cut
through a number, pinning merging runs an isolate separated). Then, after each insertion inside
a word, a number typed in the inserted language and the sentence continued: 1 780 cases, each
checked that the number reads on from the inserted word and for everything above: 0 problems
(after fixing three faults: a crash on a multi-byte last character, islands dropped by the next
edit when they held only digits, and a tag that turned with its first letter). Then **every caret
position**: in 502 states (generated lines, the same lines with an insertion inside a word and a
number typed in the inserted language, and the owner's line), at every offset, with the caret on
either side, a digit in either language, an Arabic letter and a Latin letter are typed, and the
text that continues what the caret touches is checked to appear right at the caret: 41 264
keystrokes, 0 elsewhere (the regular test runs every ninth state: 4 776). Cost, release build: 9.1 µs per
line for the whole display pipeline (2.4 µs for `isolate_line` alone), paid only when a line is
laid out anew.

### 5. The composer (`smart_input.rs`)

The composer lays out text exactly like the bubble (same line breaking, direction, isolation,
alignment), so what you type is what is sent. It grows line by line, then scrolls with a
scrollbar. Backspace removes one diacritic at a time; Delete removes a letter with all its marks.

**The caret belongs to a character** (`Affinity`). Where runs of different directions meet, one
offset has two places on screen; the caret stands next to the character it belongs to:

- while typing, the character next to which the next letter will appear (section 4b);
- after Backspace, the character before it (where the next Backspace acts): deleting
  from the end of "madam" inside an Arabic sentence keeps the caret at the end of "madam";
- after Delete, the character after it;
- after a click, the character clicked, on the clicked side;
- after Home, the first character of the line; after End, the last;
- at a soft wrap, a caret that belongs to the character before stays at the end of the line.

**Spaces and punctuation just typed stay with the word before them** (`Affinity::Typed`,
`typed_run_end`): typing "hello " inside an Arabic sentence lays the trailing space out on the
far side of the screen (it takes the paragraph's direction), but the caret stays at the end of
"hello", where the next English letter appears; it follows the space only once a letter of the
other direction is typed.

**Left and Right move visually** (`visual_step`): each press crosses exactly one character on
screen in the arrow's direction, through runs of either direction, and continues on the next or
previous line at a line's end. Up and Down keep the horizontal position; Ctrl+arrows move by
words in the direction of the text under the caret.

**Words** (word steps, Ctrl+Backspace, Ctrl+Delete, double-click) end at spaces, at punctuation
and where the writing direction changes: Ctrl+Backspace after the Arabic inserted into "eعديb"
removes "عدي" alone. Digits belong to the word they touch ("iPhone15", "عدد٣"), an apostrophe or
hyphen between letters joins them ("don't", "e-mail", but "ב-10" is three pieces), a run of
punctuation is a word, and each emoji sequence is one.

**Direction flag**: in a line that mixes directions, a small flag on top of the caret points
the way the next letter runs: that of the language being typed while writing on, else that of
the text the caret belongs to.

## Diacritics

All Arabic and Hebrew combining marks (`is_combining_mark`) stay with their letter in tokenizing,
wrapping, truncation, effects and editing. Every bundled font has the harakat, shadda, sukun,
tanwin, superscript alef and the niqqud vowels, dagesh and shin/sin dots. Words with marks most
fonts lack (Hebrew cantillation, meteg, rafe, upper/lower dots, qamats qatan; Arabic Quranic
annotation and extended marks, `needs_complete_marks`) are drawn in a mark-complete face (Noto
Sans Hebrew, Amiri), so every mark is positioned by the same font as its letter.

## Prior art and the patent question

Not legal advice; a patent attorney should search before any filing. Known prior art:

- UAX #9 first-strong-letter direction and isolates (Unicode).
- Word-count direction estimation: Google Closure `goog.i18n.bidi.estimateDirection` and Android
  `BidiFormatter` (RTL when at least 40 % of words are RTL, numbers and URLs neutral).
- HTML `dir="auto"` (first strong letter), and isolating user-generated content with
  `<bdi>`/FSI in some web apps.

Islands (round 10) relate to: the matrix-language frame model's embedded-language islands
(Myers-Scotton 1993) and the equivalence constraint (Poplack 1980), which describe where
code-switches occur, not how to display them; word processors that store a direction per run,
taken from the keyboard used (typing provenance per character, not phrase structure); and
Unicode isolates themselves. What appears to be new: inferring a phrase's bidi structure from
the **edit that put text inside it**, carrying it in the message as standard isolates, inferring
it for text without history from **embedded-language island well-formedness** and from the
**conversation's own word pairs**, and **pinning resolved levels** so engines without isolate
support draw it too.

What appears to be new in combination: direction from the **matrix language** (function words,
affixes, prefix-hyphen patterns, script-specific punctuation) with a **conversation prior**, a
**trained** combiner, **phrase-level isolation** of embedded runs with punctuation attachment
rules, and a **WYSIWYG editor** that renders the draft with the same engine as the delivered
message.

## Known limits

- The function-word lists cover English and the main Latin-script languages, Arabic (standard and
  colloquial), Persian, Urdu, Hebrew and Yiddish. Other right-to-left languages (Pashto, Kurdish,
  Uyghur, Dhivehi, Syriac, N'Ko) fall back to word balance.
- All evaluation messages (247) were written by the implementor; a larger set from native
  speakers would give a better estimate. Still wrong on the development set: "Sara and Omar جايين
  معنا الليلة", "je t'aime يا قلبي", "the best המבורגר בעיר".
- Text from an input method that composes (Android keyboards, Chinese, Japanese) goes in where the
  text caret is; only committed keystrokes search for the clicked gap.
- Words typed in order ("hello", then "عربي", then "world", inside Arabic), with no grammar cue
  and no earlier "hello world" in the chat, read as the sentence does: in order, nothing says
  they are one English phrase. Typing the Arabic word inside an existing "hello world" makes the
  island. There is no command yet to make or undo an island by hand.
- Islands reach other apps as Unicode isolates; apps that ignore isolates (like DirectWrite
  without Hushpeer's pinning) show the default order there.
- The grammar lists (`LTR_CONTINUING`, `RTL_CONTINUING`) cover English, the main Latin-script
  languages, Arabic, Persian and Hebrew.
- A number after an English name inside Arabic always joins the name ("John 3 مرات" shows
  "John 3"), as plain Unicode does; it cannot be told apart from "iPhone 15".
- The opening formulas are a hand-made list (Arabic, Hebrew, Persian, Urdu, English and a few
  European greetings); an unlisted greeting counts as ordinary words.
- On touch devices there is no direction shortcut yet, so the person's model learns only from
  sent messages there.
- When the platform reports a keyboard layout change, the caret after trailing spaces follows
  the new typing direction. Unknown layouts fall back to the most recently typed letter.
