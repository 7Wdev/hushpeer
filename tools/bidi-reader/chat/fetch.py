"""Reads public collections of messages and keeps those with words of both directions.

    python fetch.py TEXTS [FILES [SOURCE ...]]

Writes TEXTS/chats/<source>.txt, one message a line, without user names, links, addresses and phone
numbers, and TEXTS/chats/answered.*.tsv: questions to a chatbot with the direction it answered in.
A file is deleted as soon as it is read. FILES limits how many files of each collection are read
(all: about 60 GB pass through); with SOURCEs only those are read, so that several can run side by side. README.md names the collections and their licences.
"""

import csv
import json
import os
import re
import sys
import time

import pyarrow.parquet as parquet
import requests

from texts import RTL, clean, key, mixed, sealed, write

T, MOST = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 10**6
ONLY = sys.argv[3:]
HUB = "https://huggingface.co"
SOURCES = {
    "tweets": [("Zenodo-ML/Twitter100m-Tweets", "tweet")],
    "chatbot": [("allenai/WildChat-1M", None), ("allenai/WildChat-4.8M", None)],
    "bluesky": [("alpindale/two-million-bluesky-posts", "text")],
    "hebrew comments": [("HebArabNlpProject/HebrewSentiment", "text")],
    "persian reviews": [("aictsharif/persian-sentiment-comments", "Text")],
    "algerian comments": [("Abdou/dz-sentiment-yt-comments", "text")],
    "delivery tweets": [("Musaed1/hungerstation_tweets_2025_q3", "Text")],
}
# What is asked about a language says nothing about the language of the answer.
ABOUT = re.compile(
    r"ترجم|translat|بالعربي|بالانجليزي|بالإنجليزي|اللغة|الانجليزية|الإنجليزية|معنى|معني|ما هو|ماهو|ماهي|ما هي|"
    r"\barabic\b|\benglish\b|persian|farsi|hebrew|urdu|فارسی|انگلیسی|תרגם|תרגום|באנגלית|בעברית|انگریزی|اردو|عربی|"
    r"عربي|\bmean|\bsay\b|\bword|rewrite|paraphras|صحح|grammar|عد صياغة|أعد كتابة",
    re.I,
)
web = requests.Session()
web.headers["User-Agent"] = "dataset-fetch/1.0"


def ask(url, **more):
    """An answer, after waiting where the site asks for patience or has a bad moment."""
    for again in range(12):
        try:
            r = web.get(url, timeout=120, **more)
            if r.status_code != 429 and r.status_code < 500:
                r.raise_for_status()
                return r
            pause = int(r.headers.get("Retry-After") or 0)
        except requests.ConnectionError:
            pause = 0
        time.sleep(max(pause, min(300, 5 * 2**again)))
    raise SystemExit(f"no answer: {url}")


def files(repository):
    found = ask(f"{HUB}/api/datasets/{repository}/tree/main?recursive=true")
    return sorted(f["path"] for f in found.json() if f["path"].endswith((".parquet", ".jsonl", ".csv")))


def fetch(url, path):
    """A file, going on where a broken connection left off."""
    with open(path, "wb") as f:
        while True:
            at = f.tell()
            try:
                with ask(url, stream=True, headers={"Range": f"bytes={at}-"}) as r:
                    size = int(r.headers["Content-Range"].rsplit("/", 1)[1]) if r.status_code == 206 else None
                    if size is None:
                        f.seek(0)
                        f.truncate()
                    for piece in r.iter_content(1 << 22):
                        f.write(piece)
                if size is None or f.tell() == size:
                    return
            except (requests.ConnectionError, requests.exceptions.ChunkedEncodingError):
                pass


def rows(path, column):
    """The texts of a file; for conversations each question with the share of right-to-left letters
    in its answer."""
    if path.endswith(".jsonl"):
        yield from ((json.loads(line).get(column), None) for line in open(path, encoding="utf8"))
        return
    if path.endswith(".csv"):
        yield from ((row.get(column), None) for row in csv.DictReader(open(path, encoding="utf-8-sig")))
        return
    table = parquet.ParquetFile(path)
    for g in range(table.num_row_groups):
        if column:
            yield from ((t, None) for t in table.read_row_group(g, columns=[column]).column(0).to_pylist())
            continue
        d = table.read_row_group(g, columns=["conversation", "toxic"])
        for turns, toxic in zip(d["conversation"].to_pylist(), d["toxic"].to_pylist()):
            for a, b in zip(turns, turns[1:]) if not toxic else ():
                question, answer = (a["content"] or "").strip(), b["content"] or ""
                rtl, latin = len(RTL.findall(answer)), len(re.findall("[A-Za-z]", answer))
                if (a["role"], b["role"]) == ("user", "assistant") and "\n" not in question and rtl + latin >= 20:
                    yield question, rtl / (rtl + latin)


os.makedirs(f"{T}/chats", exist_ok=True)
for source, repositories in SOURCES.items():
    if ONLY and source not in ONLY:
        continue
    seen, answered = set(), []
    with open(f"{T}/chats/{source}.txt", "w", encoding="utf8") as out:
        for repository, column in repositories:
            for name in files(repository)[:MOST]:
                path = f"{T}/chats/part.{source}{os.path.splitext(name)[1]}"
                fetch(f"{HUB}/datasets/{repository}/resolve/main/{name}", path)
                for t, answer in rows(path, column):
                    if t and RTL.search(t) and mixed(t := clean(" ".join(t.split("\n")))) and (k := key(t)) not in seen:
                        seen.add(k)
                        out.write(t + "\n")
                        if answer is not None and not ABOUT.search(t) and not 0.02 < answer < 0.5:
                            answered.append(("answer", answer >= 0.5, t))
                os.remove(path)
                print(source, name, len(seen), flush=True)
    if answered:
        for name, half in (("open", False), ("sealed", True)):
            write(f"{T}/chats/answered.{name}.tsv", [r for r in answered if sealed(r[2]) == half])
