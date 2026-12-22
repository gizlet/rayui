"""Rebuild the Launcher's checked-in offline dictionaries, outside the card build.

Pass clean checkouts of the Android PinyinIME and Mozc revisions below, in order.
Only Python's standard library and git are needed. See README.md for sources.
"""

from collections import defaultdict
from pathlib import Path
import re
import struct
import subprocess
import sys


PINYIN = "49aebad1c1cfbbcaa9288ffed5161e79e57c3679"
MOZC = "849994351a2f420191d147ae61ddd97b573c6c0b"
DEST = Path(__file__).resolve().parent / "assets" / "ime"


def write_table(name, rows):
    # N+1 little-endian byte offsets, then sorted UTF-8 records. Binary search
    # reads mapped pages on demand without expanding the dictionary on the card.
    data = bytearray(4 * (len(rows) + 1))
    for i, key in enumerate(sorted(rows)):
        struct.pack_into("<I", data, i * 4, len(data))
        data.extend(f"{key} {rows[key]}".encode("utf-8"))
    struct.pack_into("<I", data, len(rows) * 4, len(data))
    (DEST / name).write_bytes(data)
    print(f"{name}  {len(rows):,} readings  {len(data):,} bytes")


def ranked(entries):
    return {key: " ".join(sorted(words, key=lambda w: (words[w], w))) for key, words in entries.items()}


def chinese(root):
    entries = defaultdict(dict)
    path = root / "jni/data/rawdict_utf16_65105_freq.txt"
    for line in path.read_text(encoding="utf-16").splitlines():
        word, freq, _, *syllables = line.split()
        # Keep both xian and xi'an. The apostrophe disambiguates syllable
        # boundaries before a vowel. Keyboards also use v for ü.
        key = "".join(syllables)
        split = syllables[0] + "".join(("'" if s[0] in "aeo" else "") + s for s in syllables[1:])
        for reading in {key, split, key.replace("lue", "lve").replace("nue", "nve")}:
            words = entries[reading]
            words[word] = min(words.get(word, 0), -float(freq))
    # Local terms and a few readings where the product's context matters.
    for key, word in [("zhizi", "质子"), ("zizhudaweiwang", "自助大胃王"), ("lv", "绿")]:
        entries[key][word] = -float("inf")
    return ranked(entries)


def japanese(root):
    data = root / "src/data/dictionary_oss"
    filters = [tuple(re.compile(x) for x in line.split("\t"))
               for line in (data / "dictionary_filter.tsv").read_text(encoding="utf-8").splitlines()
               if line and not line.startswith("#")]
    reading = re.compile("[ぁ-ゖー]{1,10}")
    spelling = re.compile("[一-鿿々ぁ-ゖァ-ヶー]{1,8}")
    kanji = re.compile("[一-鿿]")
    entries = defaultdict(dict)
    # Only common whole readings with kanji. Hiragana and katakana can always
    # be synthesized. Avoid carrying a sentence model or inflection engine.
    for number in range(10):
        with (data / f"dictionary{number:02}.txt").open(encoding="utf-8") as source:
            for line in source:
                key, _, _, cost, word, *_ = line.rstrip("\n").split("\t")
                cost = int(cost)
                if cost > 5200 or not reading.fullmatch(key) or not spelling.fullmatch(word) or not kanji.search(word):
                    continue
                if any(k.fullmatch(key) and v.fullmatch(word) for k, v in filters):
                    continue
                words = entries[key]
                words[word] = min(words.get(word, cost), cost)
    rows = ranked(entries)
    # ASCII keys share the table with kana readings. Retain the unconsumed
    # suffix of a rule (e.g. kk → っ + k) for the next syllable.
    table = root / "src/data/preedit/romanji-hiragana.tsv"
    for line in table.read_text(encoding="utf-8").splitlines():
        key, kana, *carry = line.split("\t")
        if re.fullmatch("[ぁ-ゖヵヶー]+", kana):
            assert not carry or (len(carry) == 1 and key.endswith(carry[0]) and len(carry[0]) < len(key))
            rows[key] = " ".join([kana, *carry])
    return rows


def main(android, mozc):
    for repo, rev in [(android, PINYIN), (mozc, MOZC)]:
        if subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"], text=True).strip() != rev:
            sys.exit(f"Check out {rev} in {repo} first")
    DEST.mkdir(parents=True, exist_ok=True)
    write_table("zh.bin", chinese(android))
    write_table("ja.bin", japanese(mozc))
    notices = (
        f"Chinese conversions derived from Android PinyinIME {PINYIN}.\n"
        "Gizlet changes include grouping and ranking by spelling, aliases and local vocabulary.\n"
        + (android / "NOTICE").read_text(encoding="utf-8").rstrip() + "\n\n"
        + f"Japanese conversions derived from Mozc {MOZC}.\n"
        "Gizlet uses a filtered, ranked subset of the open dictionary and romanization rules.\n\n"
        + (mozc / "LICENSE").read_text(encoding="utf-8").rstrip() + "\n"
    )
    (DEST / "NOTICES.txt").write_text(notices, encoding="utf-8")


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
