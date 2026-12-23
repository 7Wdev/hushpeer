# Training the word reader

`crates/hushpeer-core/src/bidi_reader.bin` holds the weights of the small network in
`bidi_reader.rs` that looks for the word that carries a message in two languages
(`docs/ui/bidi-intent.md`, section 1, "The reader"). These programs make that file. The app needs
none of them, and none of the text is in the repository: only the 78 456 bytes of weights are.

## The text

| What | Messages | Where from | Licence |
|---|---|---|---|
| Hand-written and generated messages | 9 085 | `intent_blind.rs`, `intent_corpus.rs`, `intent_training.rs` | this repository's |
| Requests and Wikipedia sentences | 61 812 | `tools/intent-texts.py` (`train.tsv`) | MASSIVE 1.1: CC BY 4.0; Wikipedia: CC BY-SA |
| Requests with shared phrases exchanged | 160 422 | `slots.py`, from MASSIVE's training part in 13 languages | CC BY 4.0 |
| Mixed sentences | 639 192 | `pairs.py`, `align`, `mix.py`, from MASSIVE and from short sentences of MultiNLI with their machine translations into Arabic and Urdu (Google's XTREME, `XNLI/translate-train`) | see below |

The README of the XTREME translations says that most MultiNLI sentences are released under the
OANC's licence and refers to an appendix of a LICENSE file for the others; that file is not beside
the data, so the terms of the rest were **not** checked. The sentences are read to train and
are not passed on.

A mixed sentence is made by exchanging a stretch that hangs on the main verb with the same
stretch of the translation, never the verb itself, so the language of the sentence is known.
Greetings of the other language are put in front, Arabic is partly rewritten as it is
spoken, and of two sentences side by side the longer one gives the label.

## Making the weights

Needs Rust, Python (3.13.18 was used) with `numpy` 2.5.5, `jax` 0.12.2 and `optax` 0.2.9, and for
`mix.py` also `spacy` 3.8 with its model `en_core_web_sm` 3.8.0. About 3 GB of disk. On four cores
the mixtures take a minute and a half and the training half a minute.

```
T=<a directory>                      # everything below is read from and written to it
python -I tools/intent-texts.py $T/real
X=https://storage.googleapis.com/xtreme_translations/XNLI/translate-train
curl -o $T/en-ar.tsv $X/en-ar-translated.tsv
curl -o $T/en-ur.tsv $X/en-ur-translated.tsv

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
target/release/describe $T/own.tsv $T/own.bin 1
target/release/describe $T/real/train.tsv $T/real.bin 1
target/release/describe $T/mix.tsv $T/mix.bin 1
python train.py $T ../../crates/hushpeer-core/src/bidi_reader.bin
```

The random numbers are fixed: made twice on one machine, the file was the same to the last byte.
Another processor or version of `jax` may round differently. Afterwards train the evidence beside
it again (`train_intent_model`, `docs/ui/bidi-intent.md`, "Training") and run all tests.

A change to what the reader sees (`describe`, `pieces`, or the word lists behind them) needs the
weights to be made again, from `describe` on.
