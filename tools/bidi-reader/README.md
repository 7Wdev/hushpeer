# Training the word reader

`crates/hushpeer-core/src/bidi_reader.bin` holds the weights of the small network in
`bidi_reader.rs` that looks for the word that carries a message in two languages
(`docs/ui/bidi-intent.md`, section 1, "The reader"). These programs make that file. The app needs
none of them, and none of the text is in the repository: only the 290 040 bytes of weights are.

## How the reader learns (rounds 19 and 20)

Real messages in two languages come without a label, and nobody can label a hundred thousand of them
by hand. So two large networks, the *teachers*, learn first, from messages whose language is known
because of how they were made and from 799 real ones judged by hand; then they judge real messages, and
the small reader learns from the average of their odds (*distillation*). The teachers are
multilingual-e5-small (12 layers of 384, 118 million numbers) and multilingual-e5-base (12 layers of
768, 278 million; both MIT). In round 19 the small one taught alone. They are needed only here: they are
neither in the repository nor in the app.

## The text

| What | Messages | Where from | Licence |
|---|---|---|---|
| Hand-written and generated messages | 9 085 | `intent_blind.rs`, `intent_corpus.rs`, `intent_training.rs` | this repository's |
| Requests and Wikipedia sentences | 61 812 | `tools/intent-texts.py` (`train.tsv`) | MASSIVE 1.1: CC BY 4.0; Wikipedia: CC BY-SA |
| Requests with shared phrases exchanged | 160 422 | `slots.py`, from MASSIVE's training part in 13 languages | CC BY 4.0 |
| Mixed sentences | 639 192 | `pairs.py`, `align`, `mix.py`, from MASSIVE and from short sentences of MultiNLI with their machine translations into Arabic and Urdu (Google's XTREME, `XNLI/translate-train`) | see below |
| Real messages, judged by the teachers | 42 173 | `chat/fetch.py`, see the next table | see there |
| Real messages, judged by hand | 799 | `chat/labels.tsv` | the labels: this repository's |
| Orders and remarks around real passages, wishes beside real sentences | 25 000 | `chat/make.py`, `chat/phrases.json` | the phrases: this repository's |
| Greetings with a word of the other language: a name (the greeting decides) or the first word of a sentence (the sentence does) | 12 906 | the same | this repository's |
| Sentences about a word of the other language ("what does ... mean") | 8 927 | the same | the phrases: this repository's |
| Code, labels and announcements around something of the other language | 8 987 | the same, with short pieces of the texts above | the phrases: this repository's |
| Short lines as people write them to each other, with something of the other language in them (for the teachers only) | 4 500 | the same, with short sentences of the texts above | the phrases: this repository's |
| Passages of real messages and of the texts above, combined at random, judged by the teachers | 149 809 | the same | as their sources |

Real messages, from public collections on huggingface.co. Only those with words of both
directions count; user names, links, e-mail addresses and phone numbers are taken out before anything
is written to disk.

| Collection | Read | With words of both directions | Licence |
|---|---|---|---|
| `Zenodo-ML/Twitter100m-Tweets` | 88 million tweets | 71 314 | CC BY 4.0 |
| `allenai/WildChat-1M`, part of `allenai/WildChat-4.8M` | questions to a chatbot | 12 039 | ODC-BY |
| `alpindale/two-million-bluesky-posts` | 2 million posts | 656 | Apache 2.0 |
| `Abdou/dz-sentiment-yt-comments` | Algerian comments on videos | 1 215 | MIT |
| `Musaed1/hungerstation_tweets_2025_q3` | tweets to a delivery service | 684 | CC BY 4.0 |
| `aictsharif/persian-sentiment-comments` | shop reviews | 230 | Apache 2.0 |
| `HebArabNlpProject/HebrewSentiment` | comments | 210 | "other" |

Half of these messages (`sealed` in `texts.py`: a hash of the text decides) are never learnt from and
only scored in totals. **Nobody's message is in the repository**: `chat/labels.tsv` names each by a
hash. 65 messages of the benchmark come from a collection of public Discord servers
(`ManBib/Discord-Unveiled-Extracted`). Because of doubts whether the people in it would agree, it is
used to measure: no weight has learnt from it. Reading what was wrong in its studied half did show which
words the lists lacked and which kinds of chat line to make up, so only its sealed half is a fair test. `fetch.py` does not read it, so a benchmark made again
has 567 messages instead of 632.

The README of the XTREME translations says that most MultiNLI sentences are released under the
OANC's licence and refers to an appendix of a LICENSE file for the others; that file is not beside
the data, so the terms of the rest were **not** checked. The sentences are read to train and
are not passed on.

A mixed sentence is made by exchanging a stretch that hangs on the main verb with the same
stretch of the translation, never the verb itself, so the language of the sentence is known.
Greetings of the other language are put in front, Arabic is partly rewritten as it is
spoken, and of two sentences side by side the longer one gives the label.

## Making the weights

Needs Rust, Python (3.13.18 was used) with `numpy` 2.5.5, `jax` 0.12.2 and `optax` 0.2.9, for
`mix.py` also `spacy` 3.8 with its model `en_core_web_sm` 3.8.0, for the teacher `tokenizers` 1.0 and
`safetensors`, and for `fetch.py` `requests` and `pyarrow`. About 5 GB of disk. On four cores the
mixtures take a minute and a half, the small teacher's two lessons 20 minutes and its judgements 16, the large
one's 65 and 50, and the reader 5. Judging is five times as fast with glibc told to keep its memory
(`MALLOC_MMAP_THRESHOLD_=8589934592 MALLOC_TRIM_THRESHOLD_=17179869184 MALLOC_TOP_PAD_=268435456 MALLOC_ARENA_MAX=4`);
those times are with it. `fetch.py` reads about 25 GB over the network and keeps 20 MB; it waits
when the site asks it to.

```
T=<a directory>                      # everything below is read from and written to it
python -I tools/intent-texts.py $T/real
X=https://storage.googleapis.com/xtreme_translations/XNLI/translate-train
curl -o $T/en-ar.tsv $X/en-ar-translated.tsv
curl -o $T/en-ur.tsv $X/en-ur-translated.tsv
mkdir -p $T/real/massive && tar xzf $T/real/massive.tar.gz -C $T/real/massive

cd tools/bidi-reader
M=$T/real/massive/1.1/data
cargo build --release
python -I pairs.py $T $M
for l in ar ur he fa; do target/release/align $T/pairs.$l.tsv $T/links.$l.tsv; done
python -I slots.py $T $M
for part in "ar 0 4" "ar 1 4" "ar 2 4" "ar 3 4" "ur 0 2" "ur 1 2" "he 0 1" "fa 0 1"; do
  python mix.py $T <en_core_web_sm-3.8.0> $part
done
cat $T/mix.??.*.tsv $T/mix.slots.tsv | awk -F'\t' '!seen[$3]++' > $T/mix.tsv

(cd ../.. && HUSHPEER_OWN=$T/own.tsv cargo test --release -p hushpeer-core --lib write_reader_texts -- --ignored)

E=<small/ and base/, each with model.safetensors and tokenizer.json of
   huggingface.co/intfloat/multilingual-e5-small and -base>
python chat/fetch.py $T
python -I chat/make.py $T lessons
python -I chat/make.py $T combine 150000
for m in small base; do
  python chat/teacher.py $T $E/$m learn $T/lesson1.tsv $T/$m.1.npz
  python chat/teacher.py $T $E/$m learn $T/lesson2.tsv $T/$m.2.npz $T/$m.1.npz
  python chat/teacher.py $T $E/$m judge $T/$m.2.npz $T/ask.tsv $T/ask.$m.npy
  python chat/teacher.py $T $E/$m judge $T/$m.2.npz $T/ask.combined.tsv $T/ask.combined.$m.npy
done
python -I chat/make.py $T join

target/release/describe $T/own.tsv $T/own.bin 1
target/release/describe $T/real/train.tsv $T/real.bin 1
target/release/describe $T/mix.tsv $T/mix.bin 1
target/release/describe $T/chats.tsv $T/chats.bin 1
python train.py $T ../../crates/hushpeer-core/src/bidi_reader.bin
```

The random numbers are fixed: made twice on one machine, the reader was the same to the last byte in
rounds 18 and 20. Another processor or version of `jax` may round differently. Afterwards train the evidence
beside it again (`train_intent_model`, `docs/ui/bidi-intent.md`, "Training"), with
`HUSHPEER_TRAIN` the texts of `$T/real/train.tsv` and `$T/talk.tsv` in one file, and run all tests.

In round 20 `fetch.py` read every collection of the table afresh. The two group chats of the second benchmark (`sealed20` and
`measured` in `labels.tsv`), `ManBib/Discord-Unveiled-Extracted` and `asce3/algerian-chat-messages` (an Algerian Telegram group, MIT),
are read by hand and kept outside `$T/chats` while anything is trained, so that nothing learns from them; `chat/bench.py $T sealed20` looks for
them there as `discord.txt` and `telegram.txt`.

Two programs measure what a score of whole messages does not show. Both take files of lines `kind TAB 1 for right to left TAB message`:

```
target/release/turns TEXTS...               # each message typed letter by letter, in five kinds of chat
target/release/habits SENT PEOPLE TEXTS...  # a person's own model after SENT messages, without and with the direction button
```
