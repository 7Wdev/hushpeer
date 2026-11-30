# Writing-direction intent for mixed-language text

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
| conversation prior | direction of the conversation's last 30 messages (`HushpeerApp::refresh_direction_prior`) |

A logistic model combines them (`MODEL`). Text with letters of only one direction never reaches
the model; text with no letters takes the conversation prior.

**Training.** `train_intent_model` (an ignored test, pure Rust, no dependencies) generates 1 750
mixed sentences from Arabic, Hebrew, Persian and English templates with embedded words, brands,
phrases, numbers, links and mentions of the other direction at the start, middle or end, and a
conversation prior that agrees with the label 60 % of the time. Gradient descent with L2
regularisation; 99.3 % training accuracy. Retrain with:

```
cargo test -p hushpeer-core --release -- --ignored train_intent_model --nocapture
```

**Evaluation** (`intent_model_beats_baselines`, 86 hand-written messages never used in training,
deliberately rich in the cases UAX #9 gets wrong):

| Method | Accuracy |
|---|---|
| First strong letter (UAX #9, every OS today) | 38.4 % |
| 40 % word ratio (as in Closure's and Android's `estimateDirection`) | 97.7 % |
| Hushpeer intent model | 100 % |

On paragraph direction alone, the word-ratio heuristic is already strong on this set; the model's
margin over it is two messages. The larger difference is in step 3 below, which neither baseline
does.

### 2. Context

Messages are resolved per paragraph; a short or letterless paragraph inherits the message's
overall direction, and the conversation's recent direction breaks ties (weight 1.07 against 2.2
for word balance), so "😂😂" or "10:30" in an Arabic chat aligns right.

### 3. Isolation for display (`isolate_line`)

At display time only (stored text never changes), each line gets Unicode isolates:

- links, e-mail, paths, code, letter-digit codes: LRI ... PDI; mentions and hashtags: FSI ... PDI
  (their own first letter decides);
- in a right-to-left paragraph, numbers with separators, and runs of numbers separated by single
  spaces (phone numbers): LRI ... PDI;
- embedded phrases of the other direction, from the first to the last word of a run without a
  word of the paragraph's direction, with their inner spaces and punctuation; punctuation attached
  to the phrase's last word stays with it when the sentence continues, and stays the sentence's
  own at the paragraph end; brackets and Arabic/Hebrew punctuation always stay outside.

Each displayed line also starts with the paragraph's direction mark (RLM for RTL), because
Unicode ignores isolated text when it looks for a paragraph's first letter.

### 4. The composer (`smart_input.rs`)

The composer lays out text exactly like the bubble (same line breaking, direction, isolation,
alignment), so what you type is what is sent. The caret stands at the visual edge of the
character it belongs to; Left and Right follow the direction of the text under the caret; Up and
Down keep the horizontal position; Backspace removes one diacritic at a time; arrows and Delete
move over a letter with all its marks. It grows to 6 lines, then scrolls with a scrollbar.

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

What appears to be new in combination: direction from the **matrix language** (function words,
affixes, prefix-hyphen patterns, script-specific punctuation) with a **conversation prior**, a
**trained** combiner, **phrase-level isolation** of embedded runs with punctuation attachment
rules, and a **WYSIWYG editor** that renders the draft with the same engine as the delivered
message.

## Known limits

- The function-word lists cover English and the main Latin-script languages, Arabic (standard and
  colloquial), Persian, Urdu, Hebrew and Yiddish. Other right-to-left languages (Pashto, Kurdish,
  Uyghur, Dhivehi, Syriac, N'Ko) fall back to word balance.
- The labelled set is small (86 messages) and written by the implementor; a larger, native-speaker
  labelled set would give a better estimate.
- Caret movement is logical within runs, chosen by the direction under the caret; at run
  boundaries it can jump, as in most editors.
