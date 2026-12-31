# Writing-direction intent for mixed-language text

The [December editing and model update](mixed-edit-disclosure.md) covers symbol insertion,
grapheme editing, IME composition and undo affinity. Round 13 (2026-12-22) audited the whole
system on messages it had not been built against; what that changed is marked "round 13" below.
Round 14 (2026-12-22) fixed the three limits round 13 had reported: placing typed text beside
punctuation, composing keyboards, and sentences that open with a foreign phrase. Round 15
(2026-12-22) measured the direction model on text other people wrote and retrained it with such
text, and covered what had been left out: deleting in a clicked gap, typing over a selection, and
the search and name boxes.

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
| reporting frame | the words around a quotation, not those in it: quoted words count for nothing else either (round 14); without quotation marks, the direction of a sentence with a verb of saying before the other language ("قال لي we need to talk", `SAYING`) |
| opening, each way | the message opens with two words of one language after greetings, calls and names (round 13) |
| clause words | balance of the words that make a clause: pronouns, copulas, auxiliaries, negations, question words (`LTR_CLAUSE`, `RTL_CLAUSE`; round 14), common verbs (round 15), and any Arabic, Hebrew or Persian verb with a common root, known by its form (`bidi_verbs.rs`; round 17) |
| phrase ratio | the word ratio, with a stretch of Latin-script words that has no clause word counted as one: "Sara and Omar" or "my new phone" is one thing in the sentence (round 14) |
| governed | where one language gives way to the other, the direction of the word in front when it is a grammatical word ("my صندوق", "في san francisco"): what is brought in from another language is a thing with a name, and the word it hangs on belongs to the sentence (round 15) |
| first word of a quiet message, each way | the first word, when no word tells whose sentence it is: "افتح angry birds", "play فيروز" (round 15) |
| conversation prior | direction of the conversation's last messages, the person's own above all (`prior_of_messages`, `HushpeerApp::refresh_direction_prior`); its weight is set, not learnt (`CHAT_WEIGHT`, below, "What the chat says"; rounds 20 and 21) |
| conversation prior of a quiet message | the same again, for a message no word of which tells whose sentence it is (round 15) |
| order | the message begins with an order in a left-to-right language and has no right-to-left verb: "delete الصورة please" (`gives_order`, round 18) |
| reader | the word reader's score ("The reader" below; round 18) |

What people say before they say something ("على فكرة", "by the way", "דרך אגב", "راستی") and
greetings are set phrases (`OPENING_FORMULAS`): when at least two other words are left, the word
counts are taken without them.

**Phrases that say nothing of the sentence** (`bidi_phrases.rs`, round 18). Some stretches come
whole into any language, so the counts are taken without them:

- times, dates and amounts: "العرس on the 25th of May", "pick me up الساعة ٨". Not when they ask for
  the next word ("two kilos of تفاح"), and not a right-to-left one beside a foreign thing without a
  sentence of its own: in "meeting بكرا" the Arabic word is all there is of a sentence;
- titles: "اغنية Someone Like You";
- what is reported, also without quotation marks: "المشكلة انه my boss is on vacation";
- words that are another word here: "am" in "six am", "US" in capitals, "there" at the end.

**The reader** (`bidi_reader.rs`, rounds 18 to 20). The features above count words and know lists of them.
The reader learns from the words themselves. It gives every word a score for being the one that
carries the sentence, and the message leans to the direction whose words score higher. It sees a
word's spelling (the whole word and its first and last one to three letters, hashed into a table of 16 384
rows of 16 numbers), 32 facts about it (place, neighbours, punctuation, what the lists say), the
same of the words beside it, and a summary of each direction's words. It is a network of two small layers
(40 wide; 4 096 rows and 24 wide in round 18) in plain Rust, 290 040 bytes of weights compiled into the app
(78 456 before), no new dependency. Its score, limited to ±8, is one more feature with a fixed weight
(`READER_WEIGHTS`: 2.0 times itself in a finished message since round 20, 1.4 before; 0.9 in one being written), and a
person's corrections can still outweigh it. It reads 28 words: of a longer text the first 18 and the last
10, because an order about a long passage stands before or after it ("... ترجم"). The counts beside it
grow with a passage that is quoted or asked about, however short the question, so in a finished message of more than 12 words
its say grows too, up to twice as much from 24 words on. Reading a line of 100 letters takes 57 to 68 us, one of 1 000 letters 0.42 to 0.45 ms
(round 18 beside it: 55 to 59 us and 0.40 to 0.41 ms). Measured again in round 20 on another machine, whole messages of one line
(`message_intents`, every line a new one): 65 to 84 us and 0.26 to 0.32 ms, round 19 beside it 104 us and 0.53 ms.

Since round 19 it learns from real messages (below, "Text of others" and "Training").

**Verbs by their form** (`bidi_verbs::is_verb`, round 17). In a message that mixes languages the
verb belongs to the language it is written in, but Arabic, Hebrew and Persian write who does it,
when and to whom in the verb itself, so no list holds it: "سكرتهم" is سكر + ت + هم, "بتعقد" is
بت + عقد, "ושכחנו" is ו + שכח + נו. The word is taken apart and looked up among about 650
stems of common verbs. Many roots are nouns too ("شغلي": "my work" or "turn on"), so an ending or a
beginning that nouns take as well is not enough. A test holds it to about 750 everyday nouns, names,
numbers and adjectives, none of which it may take for a verb (the few that look like one are named in
`OTHER_WORDS`). Since round 19 the same is done for verbs of saying, which introduce a quotation in the
other language (`is_arabic_saying`: "بيقولك", "قالولي", "نقولكو", "حكتله"), and in English and French a short form
is a clause word whatever stands before its apostrophe ("here's", "u're", "ain't", "j'aime"; not "John's").

**Brackets** (round 17). While a message is being written, words in ( ) or [ ] count for nothing,
as those of a quotation do: "Eitan (Hebrew: איתן הבר) is here" no longer turns over inside the
bracket. A finished message still counts them: titles such as "Red (טיילור סוויפט)" read better so.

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
is sure of the other one (`TURN_CONFIDENCE`: 0.7 for the finished reading, 0.6 for the unfinished one since round 21; 0.62 and 0.68 in round 20). Since round 14 two readings must be that
sure: the finished one (`MODEL`), and one of unfinished text (`WRITING`), the same features with
weights learnt from the beginnings of messages, each labelled with the direction of the whole
message. A word the text ends in may be half a word ("he" of "hello"), so that reading does not
take it for a grammatical one. What was shown is what is sent: a paragraph that would be read the other
way in any chat (one all right to left, or all left to right) starts with a direction mark. Until round 21 only the
sender's chat and none at all were tried, so an open message could turn over later, or at the receiver, when the
language of the chat had changed.

**The first letters of a word do not turn a line** (round 21). Most needless turns came at the first one or two letters of
a word: "ال" may become anything. While a word has fewer than three letters (`LETTERS_OF_A_WORD`; vowel marks do not
count) the line turns only if the text before it leaned that way already, or if both readings are at least 0.8
sure (`SURE_IN_A_WORD`).

**Greetings do not turn the line** (`only_greetings_yet`, round 18). Set phrases go with a sentence in
either language, so a line being written stays as it began

- after a left-to-right beginning, while all that is written from right to left is set phrases or may
  become one: "Good night حبيبتي, sleep well", "Happy birthday يا قمر! See you tonight" used to turn
  over at the Arabic and back;
- after a right-to-left greeting, while there is one left-to-right word that is no word of grammar:
  "مرحبا meeting" goes on "... بكرا" or "... is tomorrow".

"hello اليوم" and "مرحبا how" turn at once as before. The price: of the letters of a chat message
typed in both languages, about 11 to 13 in 100 are shown while the line still stands the other way (9 to
11 without this rule, 10 to 14 in round 17).

Measured in round 17 on the 344 hand-written messages with both directions, typed letter by letter, each by a
model that had not learnt from it (one tenth left out at a time), as the composer computes it:

| Chat | End in the right direction | Round 14 | Turns not needed | Round 14 |
|---|---|---|---|---|
| in the message's own language | 338 | 339 | 18 | 20 |
| in no language | 335 | 337 | 20 | 38 |
| in the other language | 331 | 326 | 28 | 43 |

Round 17 counted the same thing on all text that may be studied (12 339 messages: the 344, 201 new
ones and other people's), old and new model side by side. This is not a left-out measure: both
models had learnt from the 344, and the new one from the 201 as well.

| Chat | Turns not needed, round 16 | Round 17 | End in the right direction, round 16 | Round 17 |
|---|---|---|---|---|
| in the message's own language | 560 | 527 | 12 106 | 12 100 |
| in no language | 703 | 608 | 12 065 | 12 060 |
| in the other language | 744 | 619 | 12 012 | 12 022 |

Round 18, on the same text and in the same way (both models had learnt from the 545 hand-written
ones; the counts of round 17 differ by one or two from the table above because its trainer
counted, here a separate program):

| Chat | Turns not needed, round 17 | Round 18 | End in the right direction, round 17 | Round 18 |
|---|---|---|---|---|
| in the message's own language | 526 | 224 | 12 101 | 12 133 |
| in no language | 607 | 251 | 12 061 | 12 122 |
| in the other language | 618 | 263 | 12 023 | 12 100 |

In the 545 hand-written messages no needless turn is left (21, 27 and 31 in round 17); the rest are
requests and Wikipedia sentences.

Round 19, for the first time on **real messages** (3 493 messages of the internet, one tenth of those that
may be studied, which neither the reader nor the evidence learnt from; their direction is the
teacher's, where it is sure of it):

| Chat | Turns not needed, round 18 | Round 19 | End in the right direction, round 18 | Round 19 |
|---|---|---|---|---|
| in the message's own language | 252 | 179 | 3 365 | 3 415 |
| in no language | 249 | 159 | 3 354 | 3 408 |
| in the other language | 323 | 225 | 3 344 | 3 400 |

The reader learnt to judge as the teacher does, so the endings flatter it a little; the turns do not hang on
who judges. On the sealed requests and Wikipedia sentences (16 589) needless turns went from 363, 426 and 444 to 338, 395
and 403, and right endings from 16 278, 16 255 and 16 228 to 16 320, 16 305 and 16 286.

In round 17, nearly all of the gain was in the Wikipedia sentences, from the brackets (61 to 29, 141 to 44,
156 to 49 turns); short requests stay where they were (477 to 476, 538 to 536, 550 to 538).

Until round 15 the trainer took a conversation to be wrong about a message 15 times in 100, at
half the strength the app gives it, so a chat in the other language outvoted clear sentences. It
now learns from conversations as strong as the app's (0.9) that are wrong 30 times in 100.

A first version learnt the unfinished reading together with the conversation, and
leant on it so much that an English chat held "Sara and Omar جايين معنا الليلة" left to right; the
unit tests, with no conversation, did not show it, the running app did. The unfinished reading is
now learnt from the text alone, and the conversation counts in it as in a finished message.

Before round 13 a fixed rule did this job, for finished messages too: "the first two words set
the direction". On new messages it overruled the model where the model was right (8 of its 12
mistakes), so it is gone; opening words are now two features the model weighs.

**Training.** `train_intent_model` (an ignored test, pure Rust, no dependencies) fits both sets of
weights with Newton's method and L2 regularisation. Until round 13 it learnt from generated
messages only (the template sentences of `intent_corpus.rs`, quoted speech, and 6 000 messages
built from clauses, greetings, names and tails, `intent_training.rs`), and learnt how the
generator opens a sentence: on 100 new messages it did worse than counting words. Since round 14
it learns from the hand-written messages that may be studied too, each weighing as much as 40
generated ones. Retrain with:

```
cargo test -p hushpeer-core --release --lib train_intent_model -- --ignored --nocapture
```

with `HUSHPEER_TRAIN=<directory>/train.tsv` in the environment; without it the trainer runs on the
messages of the repository alone and gives other weights. Since round 19 that file is
`train.tsv` and the real messages the teacher is sure of (`talk.tsv`) together. The reader is trained first and by
itself, on 1 119 112 texts (`tools/bidi-reader`, with its README); the trainer above fits the
other weights as if it were not there, because it has learnt from the same messages.

**A teacher** (round 19). Real messages carry no label. A large network (multilingual-e5-small, MIT; 12 layers
of 384) learnt which way messages are written, from those whose language is known because of how they were
made and from 510 real ones judged by hand. It then judged 213 564 others, and the reader learnt from its
odds, doubts included. The teacher is not in the app, nor in the repository; `tools/bidi-reader` makes it again.
On messages made up by the same rules it had learnt, it was often surer than right: after the first
lesson it held a short Arabic ending to decide any message. The second lesson has the counterexamples, and short
lines as people write them to each other ("مسوي ...", "idk ...", "she keeps saying: ..."), made up from phrases by the implementor.

**Two teachers** (round 20). A second, larger network (multilingual-e5-base, MIT; 12 layers of 768) learnt the same lessons, and
the reader learns from the average of both. The lessons are broader: 799 real messages judged by hand (510 before); 42 173
real ones judged by the teachers (38 731 before), now with comments on Algerian videos, tweets to a delivery service and more questions to
chatbots; lines a program or a list wrote around something of the other language (code, "Artist: ...", "... joined the server");
sentences about a word of the other language ("what does ... mean", "كلمة ... معناها ..."); and greetings before the first word of a
sentence of the other language, where the sentence decides. The reader sees "=", ">", "→" and "|" as a break between words. It learns
three times as long (12 000 steps), and its weights are the average over about the last thousand: two readers that differ in the seed alone
were 132 of 2 906 long orders apart before, and are 28 apart now. `bidi_verbs.rs` has the verbs of North African Arabic with their
beginnings ("كن", "كي", "غن") and the negation around the verb ("معرفتش", "مقدروش"), and the lists about 100 small Arabic words more, standard
and North African ("لكن", "عند", "ديال", "بزاف", "راني", "علاش", "wach", "3lach").

**What the chat says** (round 20). Training messages stand alone, so the weight of the chat around a message could not be
learnt and was next to nothing: of 138 real messages that can fairly be read either way ("old photos الجامعة", the same thing in
both languages), 6 followed the chat they stood in. In two public group chats 94 and 99 of 100 messages of both languages were in the
language of the chat. `CHAT_WEIGHT` is 0.7 now (0.15 before): 26 of the 138 follow, and no message whose sentence is plain does
(`the_chat_decides_what_the_words_leave_open`). A chat of both languages alike has no say. The price is paid by a message in the language
the chat is *not* in, as the tables below show; the direction button turns it. A message of one line was also read twice, the
second time with its own direction for company as if that were a chat (`message_intents`); it is read once now.

**Whose chat it is** (round 21). That price was too high (next heading), so the chat says less, and says it better.

- *What the person writes counts most* (`prior_of_messages`). On a server of two languages, a writer's own last message in a chat
  tells the direction of their next one far better than the last message of anybody: it changes the odds 12 times against 2 times
  (751 right-to-left messages). So of the last messages the person's own count four times as much as the others', each side's newest ones most, and
  few messages say little. Where only others have written the chat says at most 0.38, where the person has too at most 0.76, of the 1 it could say before.
- *`CHAT_WEIGHT` is 0.45* (0.7 in round 20, 0.15 in round 19). Of the 138 messages that can be read either way 15 still
  follow such a chat while they are typed (25 in round 20). No other rule did better than this one number: whether the message is
  quiet, how long it is, and whether the word lists and the reader agree were all tried as signs of an open message. What is won in
  the chat's own language is lost in the other.

**What round 21 mended.** Sealed messages, typed letter by letter, each round in the chat as strongly as its own app would say it:

| | 1 212 real messages: end right | read right | needless turns | 16 830 requests: end right | read right | needless turns |
|---|---|---|---|---|---|---|
| Chat of the message's language: round 19 | 1 178 | 1 177 | 57 | 16 559 | 16 597 | 343 |
| round 20 | 1 187 | 1 190 | 58 | 16 647 | 16 679 | 293 |
| **round 21** | 1 183 | 1 183 | **38** | 16 613 | 16 642 | **211** |
| No chat: round 19 | 1 177 | 1 175 | 51 | 16 544 | 16 575 | 400 |
| round 20 | 1 176 | 1 178 | 66 | 16 555 | 16 588 | 521 |
| **round 21** | 1 176 | 1 178 | **42** | 16 561 | 16 588 | **314** |
| Chat of the other language: round 19 | 1 173 | 1 171 | 60 | 16 525 | 16 544 | 406 |
| round 20 | 1 157 | 1 155 | 101 | 16 458 | 16 449 | 822 |
| **round 21**, the person writes there too | 1 167 | 1 171 | 64 | 16 492 | 16 530 | 419 |
| **round 21**, only others have written | 1 170 | 1 174 | 57 | 16 524 | 16 560 | 380 |

- Needless turns are fewer than in both rounds before, or, in a chat of the other language, back at round 19's level.
- In a chat of the other language messages are read as well as in round 19 (requests: 14 fewer of 16 830), but typed lines end right a little
  less often: 1 167 to 1 173, 16 492 to 16 525. Most of what round 20 lost is back, not all.
- The price: about half of what round 20 had won in a chat of the message's own language, and the line turns later, so a larger
  share of the letters is shown while it still stands the other way (own chat 3.8 %, round 20 3.0 %, round 19 4.0 %; no chat 4.5, 4.2, 4.1 %;
  other chat 5.3, 6.0, 4.5 %).
- By itself a message is read exactly as in round 20 (1 246 of 1 282): that reading was not touched.

`sealed20` was scored a second time for this table and the requests once more, after the engine was final (commit `b9f7d71`); nothing was changed for it
afterwards. The learning on the device (section 2) was mended later; these numbers are of the shared model and do not hang on it.

**Text of others** (round 15). `tools/intent-texts.py <directory>` downloads and builds it; none of
it is in the repository. It holds sentences with letters of both directions, in Arabic, Hebrew,
Persian, Urdu and English, from two sources: requests to a voice assistant (MASSIVE 1.1, Amazon,
CC BY 4.0, built on SLURP, CC BY 4.0) and Wikipedia (wiki40b, CC BY-SA). Few such requests mix
languages by themselves, so each is also used with one marked part (a name, a place, a song)
exchanged with the same part of its English translation; that gives both directions, and nobody
wrote those mixtures as they stand. The 61 812 messages of `train.tsv` are learnt from, together
as much as 14 000 generated ones; `dev.tsv` (11 794 the model decides) may be studied;
`sealed.tsv` (16 830) is scored in totals only. Most of it was mixed by a program, not written so by
anyone: of the 16 648 lines the model decides 14 774 are exchanged requests, 401 requests as they were asked
and 1 473 Wikipedia sentences.

**Real messages** (round 19). `tools/bidi-reader/chat/fetch.py` reads 88 million tweets, the questions of two
collections of chatbot conversations, two million Bluesky posts, Persian shop reviews and Hebrew comments, all public,
and keeps the 82 420 with words of both directions, without names, links, addresses and numbers. None of them is in the
repository. Half may be studied, half is only scored in totals; a hash of the text decides which. A
collection of public Discord servers is used to measure only: no weight learnt from it. Reading what was wrong in its
studied half did show which words the lists lacked and which chat lines to make up, so only its sealed half is a fair test.

The regularisation (0.0005 and 0.0003; 0.005 and 0.003 until round 17) follows from leaving
messages out. The finished reading's confidence (`SURE`: its weights times 0.27; 0.32 in round 19, 0.38 in round 18, which changes no
decision about a finished message) is set so that a person's corrections (section 2) still reach the
model and do not carry it too far. Small neural networks and boosted trees on the same *features*
read the studied text no better than the weighted sum, which stays: it can also learn on the device.
The reader helps because it sees the words.

**Evaluation on real messages** (round 19; `labels.tsv`, `bench.py`). 673 messages were drawn at random from the six
collections, half from each side, more of the kinds on which simple methods disagree, and labelled by the implementor
before any score. The rule: a finite verb decides; a greeting says nothing; of two sentences the longer one;
one foreign verb among words of the other language is a loan; without a verb the frame around the foreign part. 41 can be
read either way (mostly the same sentence in both languages) and count for nobody. The percentages weigh
each kind by how often it occurs, and each source the same.

Five collections, without Discord (`bench.py`; the range in brackets holds 95 % of 400 draws):

| Method | Sealed, right of 285 | Weighted | Studied, right of 282 | Weighted |
|---|---|---|---|---|
| **Round 19** | **279** | **98.4 %** [96.7, 99.6] | 280 | 99.6 % [99.0, 100] |
| Round 18 | 274 | 97.3 % [95.6, 98.9] | 268 | 97.0 % [95.5, 98.3] |
| 40 % of the words (Google Closure's `estimateDirection`) | 269 | 96.4 % [94.5, 97.9] | 254 | 93.9 % [91.9, 95.7] |
| 30 % of the letters (Twitter's text library) | 268 | 96.2 % [94.5, 97.8] | 249 | 92.8 % [90.7, 94.7] |
| most words | 266 | 95.7 % [93.7, 97.2] | 258 | 94.8 % [93.1, 96.5] |
| any right-to-left letter (Android's `ANYRTL_LTR`) | 264 | 94.9 % [92.7, 97.0] | 242 | 90.9 % [88.1, 93.4] |
| first letter (UAX #9, HTML `dir=auto`, Android's default) | 261 | 93.6 % [90.8, 95.8] | 257 | 93.6 % [91.6, 95.9] |
| most letters | 250 | 91.0 % [88.2, 93.8] | 243 | 90.2 % [87.6, 93.0] |
| last letter | 134 | 59.8 % [57.4, 62.7] | 133 | 61.0 % [58.6, 63.1] |

Message by message, round 19 leads the best published method by 2.0 points on the sealed half [0.1, 4.1] and the
first letter, which nearly every app uses, by 4.8 [2.3, 7.7].

Discord, the nearest thing to people chatting:

| Method | Sealed, right of 32 | Studied, right of 765 |
|---|---|---|
| Round 19 | 25 | 727 (95.0 %) |
| Round 18 | 25 | 689 (90.1 %) |
| first letter | 29 | 678 (88.6 %) |
| most words | 24 | 657 (85.9 %) |
| 40 % of the words | 23 | 635 (83.0 %) |
| most letters | 22 | 621 (81.2 %) |
| 30 % of the letters | 16 | 527 (68.9 %) |

The two columns do not agree. 32 messages are too few to tell 25 from 29, but they are the only ones there that nothing was
learnt from or written after: reading the 765 showed which words the lists lacked. So on chat between people the lead
over the first letter is **not proven**. With Discord as a sixth collection of the same weight round 19 reads 94.4 % of the sealed half
right [91.6, 97.2], the first letter 92.8 % [89.8, 96.0], Closure's rule 91.6 % [88.7, 94.3], and round 18 93.5 %
[90.7, 96.4].

Of the 765, the implementor labelled the 251 on which any two methods disagree; where all agree, their answer was
taken. A third test takes the language of a chatbot's *answer* for that of the question (requests about languages left out;
some labels are wrong): sealed, 1 242 of 1 334, round 18 1 244. No gain there.

Orders beside a passage in the other language ("ترجم لي هذا" after a page of English), made up by the program that made the
ones learnt from, 3 000 of each length: 19 to 28 words 641 right in round 18 and 2 858 now, longer ones 538 and
2 808.

**A new, larger sealed set** (round 20; `sealed20` in `labels.tsv`). The one above has been scored several times and holds 32 messages of group
chats. So 1 360 new ones were drawn by a fixed rule from nine collections, 500 of them from group chats: Discord, and an
Algerian Telegram group (`asce3/algerian-chat-messages`, MIT), both used for measuring only. Nobody read them until the engine was final (commit `9aec973`); then the
implementor labelled them by the same rule without seeing what any method said, committed the labels (`8524770`), and scored them once.
120 labelled a second time gave 120 times the same, though by the same reader within the hour. 78 can be read either way and count for nobody. No chat around them:

| Method | All, right of 1 282 | Every collection the same | Public posts, right of 804 | Group chats, right of 478 |
|---|---|---|---|---|
| **Round 20** | **1 246 (97.2 %)** | **97.9 %** [97.2, 98.6] | 789 | 457 |
| Round 19 | 1 243 (97.0 %) | 97.8 % [97.1, 98.4] | 788 | 455 |
| most words | 1 204 | 95.6 % [94.5, 96.4] | 756 | 448 |
| 40 % of the words (Google Closure's `estimateDirection`) | 1 197 | 95.6 % [94.7, 96.4] | 756 | 441 |
| 30 % of the letters (Twitter's text library) | 1 174 | 94.5 % [93.5, 95.4] | 756 | 418 |
| most letters | 1 165 | 93.2 % [91.9, 94.4] | 735 | 430 |
| first letter (UAX #9, HTML `dir=auto`, Android's default) | 1 135 | 90.0 % [88.5, 91.9] | 721 | 414 |
| any right-to-left letter (Android's `ANYRTL_LTR`) | 964 | 84.2 % [82.9, 85.3] | 737 | 227 |
| last letter | 738 | 63.5 % [60.9, 66.2] | 517 | 221 |

What it says:

- The lead over the published methods, not proven for chats between people in round 19, is now: 2.3 points over the best of them [1.3, 3.5], 7.8 over
  the first letter [6.1, 9.6]. In Discord alone, counting words is level with it (234 and 233 of 242): those servers are nearly all English.
- **Reading a message by itself, round 20 is no better than round 19** (10 messages right that were wrong, 7 the other way). The larger teacher
  and the wider lessons brought nothing that this set can see. The 99.1 % the owner asked for is not reached.
- In a chat it is better: of the 1 212 the model decides, 1 188 right in a chat of the message's language (round 19: 1 177), and 1 156 (1 172)
  in a chat of the other one. That is a gain where more than 6 of 10 messages are in the language of the chat.
- Typed letter by letter, 1 187, 1 176 and 1 157 end right in a chat of its own language, of none and of the other (1 178, 1 177, 1 173), with
  58, 66 and 101 needless turns (57, 51, 60).

On the first sealed set, of which 21 Discord messages could not be downloaded again, round 20 reads 291 of 296 right, round 19 289.

**Evaluation on requests and Wikipedia.** On other people's text, messages read right:

| | Sealed (16 830) | Studied (11 794) |
|---|---|---|
| 40 % word ratio (as in Closure's and Android's `estimateDirection`) | 15 238 (90.5 %) | 10 758 (91.2 %) |
| Round 14, no conversation | 15 587 (92.6 %) | 11 013 (93.4 %) |
| Round 15, no conversation | 16 296 (96.8 %) | 11 486 (97.4 %) |
| Round 17, no conversation | 16 301 (96.9 %) | 11 481 (97.3 %) |
| Round 18, no conversation | 16 570 (98.5 %) | 11 618 (98.5 %) |
| **Now (round 20), no conversation** | **16 588 (98.6 %)** | 11 654 (98.8 %) |
| Round 20, in a chat of the message's language | 16 674 (99.1 %) | 11 700 |
| Round 20, in a chat of the other language | 16 461 (97.8 %) | 11 575 |
| Round 20, typed letter by letter | 16 555 (98.4 %) | 11 610, word by word |
| Round 19, no conversation | 16 575 (98.5 %) | 11 629 (98.6 %) |
| Round 19, in a chat of the message's language | 16 597 (98.6 %) | 11 648 |
| Round 19, in a chat of the other language | 16 544 (98.3 %) | 11 617 |
| Round 19, typed letter by letter | 16 537 (98.3 %) | 11 598 |
| Round 18, in a chat of the message's language | 16 600 (98.6 %); round 17: 16 459; round 14: 16 064 | 11 640 |
| Round 18, in a chat of the other language | 16 520 (98.2 %); round 17: 16 156; round 14: 14 904 | 11 594 |
| Round 18, typed letter by letter | 16 482 (97.9 %); round 17: 16 411; round 14: 16 010 | 11 576 |

The sealed text was scored once with each model until round 17, and three times in round 18: two
faults that the tests of the app found, and the reader's weights made again by the program in the
repository, came after the first time (16 562, 16 568, 16 570). A fourth run, after the rule for
greetings, changed only the line "typed letter by letter" (16 483 to 16 482). Nothing was chosen by these scores.
The reader has learnt from text of the same two sources, though not from these messages: 241 of the
sealed file's 16 889 lines, mostly short exchanged requests, also came up among its made-up ones.
Without them, 16 332 of 16 589 are right, before 16 068: half of the mistakes are gone (521 to 257), and
needless turns went from 832 to 426. Round 19 brought little here (16 337); its text was real messages. The sealed sets were
scored three times in round 19: with a small and a large reader that were not kept, and with the final one. In round 20 they were
scored once, with the final one.
Needless turns there: 293, 521 and 822 in a chat of the message's language, of none and of the other (round 19: 343, 400 and 406).

On the implementor's own messages:

| Method | Sealed (100) | Studied, one tenth left out at a time (344) |
|---|---|---|
| First strong letter (UAX #9, every OS today) | 50 | |
| 40 % word ratio | 96 | 331 |
| Round 13 | 88 | |
| Round 14 | 97 | 340 |
| Round 15 | 95 | 341 |
| Round 17 | 95 | 541 of 545 (201 more messages) |
| Round 18 | 96 | 918 of 922 (377 more; the reader had seen them, so this is not a left-out number) |
| Round 19 | 96 | 922 of 922 (the reader had seen them too) |
| Round 20 | 96 | 922 of 922 (the reader had seen them too) |

A second sealed set, `SEALED_18` (134 messages, written and labelled before any score): round 17
read 132 right, rounds 18 and 19 read 132, round 20 reads 130. Counting words reads 131. These small sets no longer tell
good readings apart; the large one does.

So round 15's model was two messages behind round 14's on that small set and 709 ahead on the large
one; round 17's is level with it on both. No
choice was made by either sealed score. The 341 flatters: some opening phrases were added after
reading the studied messages that were wrong. Neither measure is a chat between people: requests
to an assistant are short commands, Wikipedia is formal prose, and the 645 others were written by
the implementor.

**What round 17 tried** (`ROUND_17` in `intent_blind.rs`). 201 new chat messages, with verbs in every
person and tense, were labelled before any model read them: round 16's model read 194 right, the
same with the verb forms and brackets 197. They have been learnt from since. A change had to help on *kinds* of text
it had not learnt from (the 344 without learning from them, Wikipedia without Wikipedia, requests
without requests, generated messages without those). The verb forms and brackets did, a little: 337 to
338 of 344, 942 to 943 of 951, 10 423 to 10 435 of 10 843, 7 959 to 7 966 of 8 163. By that rule
these were left out:

- a table of learnt words and word parts: 288 studied mistakes became 186, but on unseen kinds it
  gained 3 messages of the 344 and lost 5 of 951, 17 of 10 843 and 54 of 8 163: it had learnt the
  vocabulary of voice assistants;
- more verb forms in the lists of English, French, Spanish, German, Turkish and Urdu: 10 more
  studied messages right, but 8 fewer on unseen kinds and one more of the 201 wrong;
- taking no notice of a word of one or two letters until it grows: fewer turns, but later ones.

**What round 18 tried.** 247 new messages (`ROUND_18`): round 17 read 222 right. Another 268 were
written and labelled before any score, half to choose with (`ROUND_18_CHOICE`), half sealed. The same rule as in
round 17: a change stays only if it helps on kinds of text it had not learnt from. Neither side of
this table had learnt from the hand-written messages it is scored on (five parts, one left out at a
time), nor from the choosing half:

| Finished messages read right | Chat (792) | New (130) | Requests (10 843) | Wikipedia (953) |
|---|---|---|---|---|
| lists and phrases alone | 781 | 126 | 10 628 | 939 |
| with the reader at half its weight | 780 | 127 | 10 670 | 942 |

and of half-typed texts 1 559 to 1 590 of 1 681, 233 to 232 of 242, 5 505 to 5 535 of 5 721, and 563
to 564 of 574. So the reader changes little in finished chat messages and helps with requests, longer
sentences and unfinished text. Left out because they did not help: averaging four readers, a larger table,
teaching the reader with the lists' judgement, training it as a correction on top of the lists.
Without the sentences made from translations it read 731 instead of 749 chat messages by itself.

Labels that were changed: six of the new messages broke the labelling rule and were relabelled
(three in each half; the sealed ones before any score, the others after one), four of the choosing
half were dropped (two could be read either way, two repeated older ones), and "لو سمحت send me the
location" of `ROUND_17` was wrong and is now left to right.

**What round 19 tried.** By the same rule, judged on the halves that may be studied. Left out:

- about 88 000 made-up chat messages in the Arabic dialects, learnt by the reader directly: two to five of the 765 studied
  Discord messages fewer right;
- deeper readers (a second layer that sees the neighbours' answers, or a third layer): on the 763 studied
  Discord messages they were compared on, 720 and 723 right against 732 for the same reader without them;
- the first and the last word looked at separately, averaged weights, twice as many training steps, layers
  56 and 64 wide: no better. A table of 4 096 rows, as in round 18, lies between the old reader and the new one;
- turning the line in the composer when the finished reading alone is very sure. After a pasted passage the line
  would more often stand right at the end (made-up orders: 191 to 242 of 625), but on 1 208 real messages it cost 7
  needless turns in each kind of chat and one or two right endings, also when limited to messages of 10 or 14 words and more. So a
  line may still stand the other way after a long pasted passage in the other language with an order
  typed after it; the direction button turns it, and the message is sent as it was shown.

**What round 21 tried** and left out, all judged on the studied halves: a chat that says more of quiet messages (own chat 5 to 10 requests more right
of 11 794, other chat 5 to 19 fewer), of short ones, or of those on which the lists and the reader disagree; a running average of the readings;
more confidence to turn back than to turn; a least distance between two turns; turning at the ends of words only (loses right endings); another share of the
reader while a message is written (the best of 1 500 settings on one half of the messages was no better on the other); and the average of two
readers with different seeds, twice the size, which was within luck of one (held-back messages 3 746 and 3 740, requests 11 679 and 11 673, Telegram 266 and
268).

**What round 20 tried.** Judged on the studied halves alone: 280 public messages, 284 and 321 of the two group chats, 11 825 requests and
Wikipedia sentences, 3 975 real messages held back from the reader, and orders beside passages of three lengths (3 000, 3 000 and 2 906).

| Right | Public | Telegram | Discord | Requests | Held back | Orders, short | longer | longest |
|---|---|---|---|---|---|---|---|---|
| Round 19 | 277 | 273 | 313 | 11 657 | 3 910 | 2 791 | 2 873 | 2 739 |
| two teachers, 4 000 steps | 274 | 273 | 317 | 11 666 | 3 908 | 2 837 | 2 905 | 2 780 |
| the same, 12 000 steps, averaged weights | 273 | 273 | 314 | 11 672 | 3 923 | 2 803 | 2 938 | 2 844 |
| the reader's weight 2.0 in finished messages (**kept**) | 275 | 273 | 313 | 11 682 | 3 923 | 2 916 | 2 961 | 2 863 |

Left out: a reader that learns from the average of four others (2 527 to 2 752 of the longest orders); more weight for the reader while a
message is written (only more turns); teaching without the sentences about a word (2 676 of the longest orders, with them 2 759 and 2 813 in two
readers); a larger table, because where the reader disagrees with the teachers the message mostly holds the same sentence in both languages,
or the teacher is the one that is wrong.

How much is luck: two readers that differ in the random seed alone were 5 of the 765 Discord messages apart, 10 of 3 669 tweets
and other real messages, and 200 to 330 of 3 000 long orders. So differences of that size mean nothing, and no seed was chosen by its score
(it is round 18's). Two things followed from the tests of the app instead: orders beside passages and the hand-written messages count more
in the reader's lessons (`SHARES` in `train.py`: 0.3 and 0.6; with 0.12 and 0.3 one or two of the tests failed, and
which one was luck too).

A mistake that was put right before the weights were made: 33 messages from Discord had been among the first
hand-labelled ones the teacher learnt from. They were taken out, and the teacher, its judgements and the reader made again
without them. On the studied Discord messages that alone cost 15 of 740 right answers: part of the
score before had been memory.

### 2. Learning on the device (`bidi_learn.rs`)

The shared model is the same on every device, so a message reads the same everywhere. What the
person types is laid out with their own adjustment of it (`Personal`), learnt on their device:

- **Corrections.** Ctrl+Shift+D (⌘⇧D on macOS), or the direction button (section 5), turns what is being written to the other
  direction, and pressed again returns to automatic. When such a message is sent, each paragraph
  is one lesson as a finished message, and one as a line still being written.
- **Sent messages.** Every typing state of a sent paragraph (each prefix ending at a word) should
  have shown the direction the whole paragraph got; each one the composer showed the wrong way is a lesson that says
  0.015 as much. And if the person uses the button at all, a line they leave as the shared model reads it says that it was right:
  where their own model has become less sure of that line than of the other direction, it is one lesson back. This never makes
  a guess surer than the shared model is of it. (Of a person who never uses the button it says nothing: they leave wrong lines too.)
- **Lines** (`SentLines`, round 22). A line that was sent in this chat with a direction mark is shown so when it is written again, from its second
  language on. See "The same line again" below.

**A lesson** (round 22) is one Bayesian step. The model begins at the shared one, with a guess of how far people differ from it: a spread of 0.4 for each
habit (`HABIT_SPREAD`; how a message begins and ends, the chat), a tenth of that variance for all else (`NO_HABIT`), none for the reader. The step goes
exactly as far as the lesson justifies against that guess: far if the model was wrong and sure, hardly at all if it knew already.

**What it replaced.** Until round 21 a correction was repeated until the model agreed with it (at most 25 steps, to 0.6). So one exceptional message
moved the model as far as it took to make it ordinary, and other messages paid for it. `habits` measures it (below): made-up people send real messages of
their kind and turn every line that ends the wrong way with the button; then they type 100 others of that kind. Lines that end right:

| Messages | studied, after 500 sent (12 people): shared model | round 21 | now | requests, after 100 sent (24 people): shared model | round 21 | now |
|---|---|---|---|---|---|---|
| of every kind | 1 172 of 1 200 | **1 149** | 1 168 | 2 361 of 2 400 | 2 357 | 2 362 |
| begin left to right, written right to left | 1 130 | 1 187 | 1 187 | 2 274 | 2 331 | 2 319 |
| begin right to left, written left to right | 1 108 | 1 174 | 1 174 | 1 060 | 2 103 | 2 115 |
| written right to left | 1 177 | 1 193 | 1 185 | 2 373 | 2 382 | 2 379 |
| written left to right | 1 171 | 1 196 | 1 195 | 2 347 | 2 369 | 2 363 |
| of every kind, and the person wants the first letter's direction | 1 095 | 1 189 | 1 185 | 2 182 | 2 380 | 2 360 |

This is an exchange, not a gain everywhere. A person who writes messages of every kind is no longer harmed by the button. A person with one steady habit is
followed a little less closely (by 0 to 0.8 in a hundred lines). Over the six kinds of person together the two are about equal. The spread and the shares were chosen
on the studied messages, against learners that also keep what they know about each pair of weights; those were no better.

Where the difference is large is with **exceptions**: someone turns one line in twenty against what its words say, a thousand lines long. Of 380 other
messages, all read right by the shared model, round 21's learning then lost up to 97, a single step without the lesson back 28, and now it is 2
(test `exceptions_cost_the_other_messages_little`). It does not add up either: after 2 000 messages of every kind 394 of 400 lines end right (shared model 395; 4 people).

**The same line again.** A person who turns a line, sends it, and writes it again wants it turned again. The lesson does not see to that, and must not:
"I will send you the ملف tomorrow", turned over once, is no reason to read English sentences from right to left. After one lesson the same line comes right in 26 to
69 of a hundred cases, and 10 in people with an unusual habit (round 21: 10 to 100). So the line itself is remembered. `SentLines` holds the last 64 lines of both directions that
the person sent among the chat's last 300 messages, each with its mark or without; the composer asks it before the model. It is made from the chat's
own messages, kept in memory only and never sent. What is written has to be the line or its beginning; the newest such line counts; one or two letters of a
word are not a word yet; and the button still goes before it.

**Sent messages used to spoil the model** (found in round 21, in the app since round 13). There were two faults. The finished message was learnt whenever
the model was unsure of it, not only when the lesson before had cost it something: so each message that can be read either way pushed the model further
to the side it had just guessed, and the next one of that kind was read so too. And the rate was meant for a few lessons, not for the thousands of messages
people send. `tools/bidi-reader/src/bin/habits.rs` measures it: made-up people send real messages of their kind and never touch the
direction; then they type others of that kind. Lines that end in the right direction (studied messages):

| Messages | Shared model | after 100 sent, before | now | Shared model | after 2 000 sent, before | now |
|---|---|---|---|---|---|---|
| of every kind | 3 908 of 4 000 | 3 879 | 3 909 | 1 181 of 1 200 | 1 108 | 1 182 |
| begin left to right, written right to left | 3 769 | 3 223 | 3 805 | 1 132 | 311 | 1 183 |
| begin right to left, written left to right | 3 722 | 2 106 | 3 816 | 1 104 | 126 | 1 166 |
| written right to left | 3 946 | 3 930 | 3 950 | 1 177 | 1 163 | 1 186 |
| written left to right | 3 905 | 3 925 | 3 905 | 1 169 | 1 158 | 1 173 |

The second and third kind have only 234 and 81 different messages, and a real person would press the button before it came so far; the direction of the
result does not hang on that. The rate was chosen on these messages (0.08, 0.03, 0.02, 0.01, 0.005 and 0.0025 were tried; the higher ones read worse after 500 or
2 000 messages) and held on the requests, where the second kind went from 3 797 to 3 247 of 4 000 before, and stays at 3 797 now. The price: a habit is learnt
from hundreds of messages, not from a hundred. (The table is round 21's. The learning of round 22 gives the same without a press, within 0.7 in a hundred.)

A correction teaches a habit ("after an English opener I go on in Arabic"), not grammar and not
reading; hence the smaller spread of what shows no habit, and none for the reader's weight.

What is learnt is 24 numbers added to the shared bias and weights, each bounded by ±1.5
and all together by 2.0, and pulled back towards zero with every step (0.2 %); no words or text
are kept. They are stored in `direction.hpdir` beside the app's state (magic `HPDIR1`, version,
lesson count, bias, weights, number of corrections, CRC-32; any other length, magic, version, checksum or an
out-of-bounds value is rejected and learning starts afresh). The version is 7 since round 22 (6 had no number of corrections, and is read). Records of
versions 1 to 5 start afresh: what sent messages taught them was wrong, and it cannot be told from what was corrected by hand,
so those corrections are forgotten too.

Where the person's model and the shared one disagree on a paragraph being sent, that paragraph
starts with a direction mark, so every receiver sees the direction the sender saw. Editing a sent
message removes the marks and keeps the direction forced only if the person's model would not
give it now.

Measured (`bidi_learn` tests): after three corrections of "name + Arabic" messages to right to
left, a new one ("Omar جاب الأكل معه") follows and the labelled set stays at ≥ 95 %; ordinary use
keeps it at 100 %. After 30 deliberately wrong corrections in a row, 27 of the 30 taught messages
follow them (all 30 in round 21) and 55 of the 56 others are still right (54).

Round 18's three settings (0.6, 0.35 and `SURE`; the first two are gone) were chosen on 679 other messages: a person who wants those
that open in one language and go on in the other read by their opening corrects 30 of them (24
drawings). Of new messages of that kind 99.5 % then follow (round 17: 99.7 %), and of all others
99.3 % stay right (round 17: 94.6 %). Before that benchmark was made, two of the settings had been tried
against the test itself.

### 3. Context

Messages are resolved per paragraph; a short or letterless paragraph inherits the message's
overall direction, and the conversation's recent direction breaks ties, so "😂😂" or "10:30" in an Arabic chat aligns right.

Names, one-line previews and labels made around a name are not messages and have rules of their
own: `bidi_labels.rs`, described in [text-rendering.md](text-rendering.md), "Names, previews and
labels".

### 4. Isolation for display (`isolate_line`, `display_line`)

At display time only (stored text never changes), each line gets Unicode isolates:

- links, e-mail, paths, code, letter-digit codes: LRI ... PDI; mentions and hashtags: FSI ... PDI
  (their own first letter decides);
- in a right-to-left paragraph, numbers with separators, and runs of numbers separated by single
  spaces (phone numbers): LRI ... PDI;
- embedded phrases of the other direction, from the first to the last word of a run without a
  word of the paragraph's direction, with their inner spaces and punctuation;
- **marks written after such a phrase** (`phrase_end`, round 17) are the line's, as in plain Unicode:
  the comma of "אכלתי pizza, והלכתי" is on the far side of "pizza", where the line goes on, and a
  closing quote or bracket is opposite the one that opened it. The phrase keeps only what is its own:
  - the end of a sentence of its own (`is_own_sentence`: two words or more, after the end of a
    sentence, after a colon, or at the start of a line that goes on): "سلام! How was your trip?";
  - every mark before the closing quote or bracket when the phrase fills it: "How are you?" in quotes;
  - a quote or bracket that opened inside it: "Service Platform (SDP)";
  - the dot of an abbreviation ("p.m.", "Dr."), and the signs of "C++", "C#", "Disney+";
  - in a left-to-right line, Arabic and Hebrew marks: "كيفك؟";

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
  (phone numbers) are never split. A number joined to its word, by a hyphen or by nothing, is drawn
  with it (`joined_number`, round 17: "ב-10:30" and "ل-20" inside English, "CO₂" inside Arabic), and
  one with separators keeps its order inside a right-to-left phrase ("الفصل 3-5"). A time is not a
  quantity: in "בשעה 10:30 Zoom" it stays beside "בשעה", but "10:30 PM" is one. An equation without
  spaces and in Latin digits is one number ("2+2=4", which Unicode draws as "4=2+2").

**Compared with plain Unicode** (round 17). Until round 17 marks after a phrase stayed with it
whenever the line went on, which drew the comma before "pizza" and both quotes of "Hello" on one side,
and moved the mark to the other side as soon as the next word was typed. No test looked for it; it
was found by comparing 12 374 studied lines with what the Unicode algorithm alone does, and reading
every kind of difference: 234 lines differed, now 151, of which 107 are "p.m." and other abbreviations
and the rest quantities, formulas and names of catalogues. Typed letter by letter, 505 of 921 marks
after a phrase changed sides once the line went on; now 235, of which 231 are marks inside the phrase
("Hello, how are you", "p. m."), which only the next word can tell. A line costs the same (15 to 16 us). The checks of
`bidi_stress.rs` now ask for all of this in 11 874 lines; round 16's code fails them 624 times. One of
its checks asked for "10:30 AirPods" as a quantity; it now asks for the time beside its own word.

**Typed in order, a line reads as when it arrives** (round 17,
`a_line_typed_in_order_reads_as_the_finished_line`). Each of 2 229 lines is typed letter by letter at its
end. In round 16's code 94 of them ended in another order than the finished line: a comma or full stop
typed after "COVID-19" or "v2.0" was taken for the decimal mark of a number to come, and bound to the
word for good. A mark now joins a number only when a digit follows it; 0 of 2 229 differ, in the box and
in the message as it is received (`serialize`). Of the 12 374 studied lines 12 differ (24 before), all
chemical formulas or catalogue numbers. The running app showed this, not the tests: the first version of
the rule for "ב-10:30" was right for the finished line and drew "30:10" while it was typed, and "2+2=4"
was right in the box and scrambled in the bubble.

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
   punctuation, a bracket, a symbol or an emoji, around more than three words, or between one-letter
   labels ("a أو b"). Two words with only a link between them are two things, not one phrase ("if و else",
   "will و going to", "your وليس yours"), and one word in capitals is a name ("A بعناوين IP").
3. **The conversation** (`PhraseMemory`). Adjacent word pairs of the last 300 messages of the
   chat on screen, hashed, in memory only (never stored): "hello world" said earlier makes a later
   "hello عربي world" an island, around one word, if the two stood side by side at least half of the times that
   either was seen. Only lines with letters of both directions are laid out again
   when the memory changes (`bidi::context_fingerprint`).

**What rules 2 and 3 do to real messages** (round 22; the first check of them on text of others: 85 203 mixed messages from public collections, the sealed ones
left out). Until round 21 they joined 98 by grammar and 69 by the memory. Most were wrong: "ما الفرق بين will و going" showed its two words in each other's
place, and every message of one help desk was turned because "DM HA" had once stood together. Now they join 32 and 3; about 25 of the 32 read right that way, as judged by the
author of the rule, and none of the 3. What was lost: 15 times "الله ﷻ", which their writer had parted with invisible marks. Islands that come from how a line was typed (rule 1) are not affected.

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

- *a gap on screen*, after a click or an arrow key. `Gap::place` looks for the place in the
  displayed line from which the typed text appears in that gap with nothing else moving: by the
  phrase rules above at the caret's own place, then at the nearest other; then on the other side
  of a space next to the gap, where the words still stand between spaces; then with structure
  that says what is on screen (`Gap::arrangements`: the phrases around the gap kept as they are
  drawn by islands, the typed text in one of them, between them or alone).
- *a place in the text*, while typing at the end of a line, after Home and End, and when the
  keyboard's language changes. `landing` lays the line out with the next letter of the language being typed, and the
  caret is drawn there: at the end of "عندي اليوم meeting" it stands right of "meeting" with an
  English keyboard, and moves to its left when the keyboard changes to Arabic.
- *a deletion*: it stays with the character the next Backspace or Delete removes.

**Typing in a gap is one insertion until the caret moves** (`Session`, round 14). A space alone
does not say which of the gap's places in the text it is for, the word after it does; and an
Android keyboard or an input method replaces its word with every key. So everything typed since
the click (the run) is placed again as a whole, against the line as it was, with every key,
Backspace, autocorrection and revision of a composition. Text outside the run never moves, and
Backspace to nothing gives the line back exactly. If half a word turns the line around, the run is
kept and placed again when the line turns back. Text longer than 256 bytes, a line break, or
moving the caret ends the session.

- Punctuation goes to the word it touches: a closing mark after it, an opening bracket before it.
- A space typed at the end of a word, or after a word typed at the beginning of one, stands between
  the two on screen (`Gap::separates`).
- Typing over a selection is typing in the gap it leaves (`Gap::over`, round 15): the rest stays as
  it stood around it, and what is typed stands where the selected text stood, a bare number next to
  another number too. A selection that is in pieces on screen is replaced in the text.
- Backspace and Delete in a gap remove the character the person sees at the caret
  (`bidi_caret::erase`, round 15). Where languages meet, the character before the caret in the text
  can be on the far side of a phrase; pressed again, the key goes on the way it began. What stays
  does not move.
- A word typed one space away from a phrase leaves the phrase, and its last mark, as they were
  (round 15).
- A click more than 8 pixels past either end of a line is End or Home, not a gap.
- An island follows the edits around it (`follow_edit`) and is dropped only when the line looks
  the same without it.

Measured on 167 messages (labelled and development), every gap clicked from both sides, nothing
left out:

| | in the gap | beside a space at the gap | elsewhere |
|---|---|---|---|
| one letter, digit or space of each language (44 140) | 99.0 % | 1.0 % | 0 |
| the same, round 13 | 97.6 % | 1.9 % | 0.6 % |
| 8 words and pairs of words, typed letter by letter (70 624) | 99.3 % | 0.7 % | 0 |

Of the 176 560 letters typed after the first of a run, 244 (0.14 %, all the "y" of " yes") appear
one space away from the drawn caret: "y" is a word too, and the phrase around the gap may take it
in. Punctuation (12 008 cases) always appears in the gap; in 119 it is written apart from the word it
touches there. In the real composer, in a test window (not part of the repository's tests), round 15:
4 272 words by keys and by composition, 0 wrong, 12 turned the line around; the same in a one-line
box, 2 136 words, 0 wrong, 0 turned; composing gave the same text as typing in 336 of 336. Typing
over a selected word, 207 cases: 201 keep everything else in its place, 6 turn the line around.
Backspace, Delete and their word forms, 15 386 presses: 0 remove something away from the caret (166
at the end of a line, where the caret stands past an embedded word); 81 turn the line around; after
20 the caret stands one letter on, where the letters left join into one shape ("ل" and "ا" into
"لا") that has no place for a caret inside. 712 double clicks and 1 110 arrow steps: 0 wrong.

Cost of a key in a gap, release build, in a single 4 000-byte paragraph: median at most 1.0 ms,
worst 10.2 ms (round 14, measured on the same machine at the same time: 1.0 to 1.5 and 10.3 ms);
drawing the caret 0.5 ms. In texts over 1 200 bytes only
the 400 bytes on either side are laid out to decide (`surroundings`).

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

**The other text boxes** (round 15): the chat search, the search in a chat, the emoji search and
the new-chat dialog's name and description are the same editor on one line
(`SmartInput::single_line`, inside the kit's bar or field: `search_field`, `text_field`), so caret,
arrows, selection, typing and deleting work as in the composer. Line breaks become spaces, a long
text slides under the box to keep the caret in view, Enter is the box's own. A box keeps the
direction it began in while a letter of that direction is left (`bidi::field_directions`): a few
words are not a sentence, and the message model turned a search over after its second word.

**The direction button** (`direction_button`, round 17) does for a finger or a mouse what
Ctrl+Shift+D does for the keyboard. It shows the direction the line is written in (¶ with an
arrow), stands in the composer beside the emoji button (above it once the tools fold) and at the end
of the dialog's name and description boxes, and is there only while a paragraph has letters of both
directions or a direction was set by hand. A press turns the text over and fills the button; the
next returns to automatic. The box keeps the focus, so a phone's keyboard stays up. The search
boxes do not have it: what is searched for is the same in either direction.

**A name keeps the direction its box shows** (`bidi_labels::name_as_written`, round 17), whether set
by hand or kept from its first letter after a word was put in front: when that differs from what
the finished name would get by itself, it is stored with a direction mark in front. Initials, first
names, the handle made from a name and searches ignore the mark.

**Direction flag** (reworked in round 18): a small flag on top of the caret points the way the next
letter runs. That is the direction of the keyboard's language, or of the last letter typed where the
platform does not tell; it does not depend on where the caret stands. The flag is there when the line
mixes directions or the next letter runs against the line. Until round 17 it followed the text beside
the caret, so after a click it could point away from the language about to be typed.

**An empty box begins on the side of the keyboard's language** (round 18), and so does a line
without a word yet ("7", "("): switching the keyboard moves the caret across before a letter is
typed, instead of with the first letter. Pasting no longer changes the language being typed.

Checked in the composer's test window: in 1 524 states (after typing, clicks, arrows, deleting,
pasting, undo; 34 texts) a letter of either language is typed.

| | Round 17 | Round 18 |
|---|---|---|
| The flag points the wrong way | 525 | 0 |
| No flag though the letter runs against the line | 213 | 0 |
| The caret jumps across the box with that letter | 43 | 11 |
| The letter appears away from the caret | 43 | 26 |

The 11 are lines whose direction that letter changes. The 26 are mostly an Arabic letter after a number:
there the caret stands where the next digit goes, and a letter begins on the number's other side.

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
- The real messages it is measured on are public posts, questions to chatbots and public group chats; private chats between people
  are not public. The group chats are where it is wrong most often (457 of 478 right). One person, the
  implementor, labelled them. A set from native speakers who mix languages would give a better estimate.
- Some messages have no right answer: the same sentence in both languages, or two names side by side. No
  method can be right about those, only steady.
- Of the studied messages, still wrong: "صارلي ساعة waiting for the bus", "رقمي الجديد 0790000000 save
  it", "just landed, الحمد لله على كل شي" and "good game guys, يعطيكم العافية".
- In a chat of the other language a message is read wrong a little more often than by itself, and its line turns
  needlessly more often while it is typed (419 to 314 in 16 830; round 20 822, round 19 406). How often people write so in private chats is not known;
  in two public groups it was 1 and 6 of 100.
- The chat turns few of the messages that can be read either way (15 of 138): "old photos الجامعة" and "movie night فيلم" stay left to
  right in an Arabic chat too. The direction button turns them; the same line then stands so whenever it is written again in that chat, and a few such
  corrections teach the kind.
- The reader learnt from Arabic, Hebrew, Persian and Urdu only; other right-to-left languages gain
  nothing from it. Its judge for real messages was a larger network, which is wrong at times too.
- After a long pasted passage in the other language with an order typed after it, the line may still stand
  the other way ("What round 19 tried"); the direction button turns it.
- Verb forms are known for common verbs of Arabic (standard and Levantine, Gulf and Egyptian
  beginnings and endings; since round 20 North African ones too, "نهدرو", "كيدير", "ماعرفتش"), Hebrew and Persian; Urdu has a list of words only. A verb without an
  ending or beginning of its own ("شغل") is taken for a noun.
- A line that opens with words of one language and goes on in the other still turns once more than
  needed in about one message in ninety of other people's text, more often in a chat of the other
  language.
- Composing keyboards were checked through the calls Android and input methods make, not on a
  phone.
- Words typed in order ("hello", then "عربي", then "world", inside Arabic), with no grammar cue
  and no earlier "hello world" in the chat, read as the sentence does: in order, nothing says
  they are one English phrase. Typing the Arabic word inside an existing "hello world" makes the
  island. There is no command yet to make or undo an island by hand.
- Islands reach other apps as Unicode isolates; apps that ignore isolates (like DirectWrite
  without Hushpeer's pinning) show the default order there.
- The grammar lists (`LTR_CONTINUING`, `RTL_CONTINUING`) cover English, the main Latin-script
  languages, Arabic, Persian and Hebrew.
- A one-word exclamation gives its mark to the line ("Thanks! תודה" draws the "!" on the left of
  "Thanks"), as plain Unicode does; abbreviations are a short list (`is_abbreviated`).
- A number after an English name inside Arabic always joins the name ("John 3 مرات" shows
  "John 3"), as plain Unicode does; it cannot be told apart from "iPhone 15".
- The opening formulas are a hand-made list (Arabic, Hebrew, Persian, Urdu, English and a few
  European greetings and openers); an unlisted one counts as ordinary words.
- The direction button was tried on Linux with a mouse, not on a phone.
- When the platform reports a keyboard layout change, the caret after trailing spaces follows
  the new typing direction. Unknown layouts fall back to the most recently typed letter.
