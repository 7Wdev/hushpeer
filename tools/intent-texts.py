#!/usr/bin/env python3
"""Builds the public texts the writing-direction model is trained and measured on.

The texts mix Arabic, Hebrew, Persian or Urdu with Latin script and were written by other people
(docs/ui/bidi-intent.md, "Training" and "Evaluation"). They are downloaded, never committed:

- MASSIVE 1.1 (Amazon; CC BY 4.0; FitzGerald et al., 2022; built on SLURP, CC BY 4.0): requests to
  a voice assistant. Used as written, and once more with one marked part (a name, a place, a song)
  exchanged with the same part of the English sentence, which gives both directions. No one wrote
  those mixtures as they stand; both halves are people's own.
- Wikipedia (wiki40b, validation split; CC BY-SA): sentences with letters of both directions.

    python -I tools/intent-texts.py DIRECTORY

writes to DIRECTORY (about 670 MB of downloads, kept there for the next run):

- train.tsv: learnt from (`HUSHPEER_TRAIN` of `train_intent_model`).
- dev.tsv: may be studied (`HUSHPEER_TEXTS` of `score_texts_of_others`).
- sealed.tsv: scored in totals only; do not read its messages or choose anything by its score.

A line is: name of the set, 1 for right to left or 0, text. The direction is that of the language
the sentence was written in.
"""

import json
import os
import random
import re
import struct
import sys
import tarfile
import urllib.request

MASSIVE = "https://amazon-massive-nlu-dataset.s3.amazonaws.com/amazon-massive-dataset-1.1.tar.gz"
WIKI = "https://storage.googleapis.com/tfds-data/datasets/wiki40b/{0}/1.3.0/wiki40b-validation.tfrecord-{1:05}-of-{2:05}"
WIKI_FILES = {"ar": 1, "he": 1, "fa": 1, "en": 8}
LOCALES = ["ar-SA", "he-IL", "fa-IR", "ur-PK"]
SEED = 20261222

RTL = re.compile("[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufeff]")
LATIN = re.compile("[A-Za-z\u00c0-\u024f]{2,}")
SLOT = re.compile(r"\[\s*(\w+)\s*:\s*([^\]]+?)\s*\]")


def mixed(text):
    return bool(LATIN.search(text)) and len(RTL.findall(text)) > 1


def download(url, path):
    if not os.path.exists(path):
        print("downloading", url)
        urllib.request.urlretrieve(url, path + ".part")
        os.replace(path + ".part", path)
    return path


# wiki40b is TFRecord files of tf.train.Example messages; this reads just enough of both.


def records(path):
    data = open(path, "rb").read()
    at = 0
    while at < len(data):
        (length,) = struct.unpack("<Q", data[at : at + 8])
        yield data[at + 12 : at + 12 + length]
        at += 16 + length


def varint(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        at += 1
        value |= (byte & 127) << shift
        shift += 7
        if byte < 128:
            return value, at


def fields(data):
    at = 0
    while at < len(data):
        key, at = varint(data, at)
        if key & 7 == 2:
            length, at = varint(data, at)
            yield key >> 3, data[at : at + length]
            at += length
        elif key & 7 == 0:
            value, at = varint(data, at)
            yield key >> 3, value
        else:
            return


def article(record):
    for _, features in fields(record):
        for _, entry in fields(features):
            pair = dict(fields(entry))
            if pair.get(1) == b"text":
                for _, values in fields(pair[2]):
                    for _, value in fields(values):
                        return value.decode("utf8")
    return ""


def wikipedia(folder, rng):
    """Up to 1,200 sentences of each language: (two thirds, one third)."""
    study, sealed = [], []
    for language, count in WIKI_FILES.items():
        sentences = []
        for n in range(count):
            path = download(WIKI.format(language, n, count), os.path.join(folder, f"wiki-{language}-{n}.tfrecord"))
            for record in records(path):
                for paragraph in re.split("_START_[A-Z]+_|_NEWLINE_|\n", article(record)):
                    if not mixed(paragraph):
                        continue
                    for sentence in re.split(r"(?<=[.!?؟])\s+", paragraph):
                        sentence = sentence.strip()
                        if mixed(sentence) and 3 <= len(sentence.split()) <= 25 and "\t" not in sentence:
                            sentences.append(sentence)
        rng.shuffle(sentences)
        lines = [(language + "-wiki", int(language != "en"), s) for s in sentences[:1200]]
        cut = len(lines) * 2 // 3
        study += lines[:cut]
        sealed += lines[cut:]
    return list(dict.fromkeys(study)), list(dict.fromkeys(sealed))


def exchanged(massive, rng):
    """The sentences with one marked part taken from the other language, by partition."""
    out = {"train": [], "dev": [], "test": []}
    english = {r["id"]: r for r in massive["en-US"]}
    for locale in LOCALES:
        for own in massive[locale]:
            other = english.get(own["id"])
            if not other:
                continue
            a, b = dict(SLOT.findall(own["annot_utt"])), dict(SLOT.findall(other["annot_utt"]))
            both = [k for k in a if k in b and RTL.search(a[k]) and not LATIN.search(a[k]) and LATIN.search(b[k])]
            if not both:
                continue
            part = rng.choice(both)

            def put(sentence, value):
                return " ".join(SLOT.sub(lambda m: value if m[1] == part else m[2], sentence).split())

            language = locale[:2]
            for name, rtl, text in (
                (language + "-swap", 1, put(own["annot_utt"], b[part])),
                ("en-" + language + "-swap", 0, put(other["annot_utt"], a[part])),
            ):
                if mixed(text):
                    out[own["partition"]].append((name, rtl, text))
    return {k: list(dict.fromkeys(v)) for k, v in out.items()}


def main(folder):
    os.makedirs(folder, exist_ok=True)
    massive = {}
    with tarfile.open(download(MASSIVE, os.path.join(folder, "massive.tar.gz"))) as archive:
        for locale in LOCALES + ["en-US"]:
            lines = archive.extractfile(f"1.1/data/{locale}.jsonl").read().decode("utf8").splitlines()
            massive[locale] = [json.loads(line) for line in lines]
    chat = {"train": [], "dev": [], "test": []}
    for locale in LOCALES:
        for r in massive[locale]:
            if mixed(r["utt"]):
                chat[r["partition"]].append((locale[:2] + "-chat", 1, r["utt"].strip()))
    chat = {k: list(dict.fromkeys(v)) for k, v in chat.items()}
    study, sealed = wikipedia(folder, random.Random(SEED))
    swapped = exchanged(massive, random.Random(SEED))
    # Of the Wikipedia sentences that are not sealed, every third may be studied.
    files = {
        "train": chat["train"] + [x for i, x in enumerate(study) if i % 3] + swapped["train"],
        "dev": chat["dev"] + study[::3] + swapped["dev"],
        "sealed": chat["test"] + sealed + swapped["test"],
    }
    for name, lines in files.items():
        with open(os.path.join(folder, name + ".tsv"), "w", encoding="utf8", newline="\n") as f:
            f.writelines(f"{set_name}\t{rtl}\t{text}\n" for set_name, rtl, text in lines)
        print(name, len(lines))


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
