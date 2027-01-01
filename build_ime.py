"""Rebuild the Launcher's checked-in offline dictionaries, outside the card build.

Pass clean checkouts of amzxyz/rime-wanxiang-data and google/mozc at the pinned
revisions below, in order (or `--zh-only <wanxiang>` to rebuild only zh.bin and
update the Chinese notice block while preserving ja.bin and Mozc notices).
Only Python's standard library and git are needed. See README.md for sources.
"""

from collections import defaultdict
import math
from pathlib import Path
import re
import struct
import subprocess
import sys
import unicodedata


WANXIANG = "eec6c4d597d86b2eddf7df744e94e83a42921a6d"
MOZC = "849994351a2f420191d147ae61ddd97b573c6c0b"
ROOT = Path(__file__).resolve().parent
DEST = ROOT / "assets" / "ime"
FALLBACK_FONT = ROOT / "fonts" / "DroidSansFallbackFull.ttf"

RYZH_MAGIC = b"RYZH"
RYZH_VERSION = 2
MAX_READING = 32
PREFIX_SCAN_LIMIT = 256

# Canonical Mandarin Pinyin syllables (including lv/nv/lve/nve/lue/nue aliases).
# Excludes dialectal consonant-only syllables (m, n, ng, hm, hng) at build time
# so multi-syllable Viterbi segmentation never produces spurious splits.
VALID_SYLLABLES = frozenset(
    """
    a ai an ang ao
    ba bai ban bang bao bei ben beng bi bian biao bie bin bing bo bu
    ca cai can cang cao ce cen ceng cha chai chan chang chao che chen cheng chi chong chou chu chua chuai chuan chuang chui chun chuo ci cong cou cu cuan cui cun cuo
    da dai dan dang dao de dei den deng di dia dian diao die ding diu dong dou du duan dui dun duo
    e ei en eng er
    fa fan fang fei fen feng fiao fo fou fu
    ga gai gan gang gao ge gei gen geng gong gou gu gua guai guan guang gui gun guo
    ha hai han hang hao he hei hen heng hong hou hu hua huai huan huang hui hun huo
    ji jia jian jiang jiao jie jin jing jiong jiu ju juan jue jun
    ka kai kan kang kao ke kei ken keng kong kou ku kua kuai kuan kuang kui kun kuo
    la lai lan lang lao le lei leng li lia lian liang liao lie lin ling liu lo long lou lu luan lue lun luo lv lve
    ma mai man mang mao me mei men meng mi mian miao mie min ming miu mo mou mu
    na nai nan nang nao ne nei nen neng ni nian niang niao nie nin ning niu nong nou nu nuan nue nun nuo nv nve
    o ou
    pa pai pan pang pao pei pen peng pi pian piao pie pin ping po pou pu
    qi qia qian qiang qiao qie qin qing qiong qiu qu quan que qun
    ran rang rao re ren reng ri rong rou ru rua ruan rui run ruo
    sa sai san sang sao se sen seng sha shai shan shang shao she shei shen sheng shi shou shu shua shuai shuan shuang shui shun shuo si song sou su suan sui sun suo
    ta tai tan tang tao te tei teng ti tian tiao tie ting tong tou tu tuan tui tun tuo
    wa wai wan wang wei wen weng wo wu
    xi xia xian xiang xiao xie xin xing xiong xiu xu xuan xue xun
    ya yan yang yao ye yi yin ying yo yong you yu yuan yue yun
    za zai zan zang zao ze zei zen zeng zha zhai zhan zhang zhao zhe zhei zhen zheng zhi zhong zhou zhu zhua zhuai zhuan zhuang zhui zhun zhuo zi zong zou zu zuan zui zun zuo
    """.split()
)

TONE_MAP = str.maketrans(
    {
        "ā": "a", "á": "a", "ǎ": "a", "à": "a",
        "ō": "o", "ó": "o", "ǒ": "o", "ò": "o",
        "ē": "e", "é": "e", "ě": "e", "è": "e", "ê": "e", "ế": "e", "ề": "e",
        "ī": "i", "í": "i", "ǐ": "i", "ì": "i",
        "ū": "u", "ú": "u", "ǔ": "u", "ù": "u",
        "ǖ": "v", "ǘ": "v", "ǚ": "v", "ǜ": "v", "ü": "v",
        "ń": "n", "ň": "n", "ǹ": "n", "ḿ": "m",
    }
)


def font_bmp_cjk(path):
    """Return BMP CJK Unified Ideographs covered by the bundled fallback TTF."""
    data = path.read_bytes()
    num_tables = struct.unpack_from(">H", data, 4)[0]
    cmap_off = None
    for i in range(num_tables):
        off = 12 + i * 16
        if data[off : off + 4] == b"cmap":
            cmap_off = struct.unpack_from(">I", data, off + 8)[0]
            break
    if cmap_off is None:
        raise RuntimeError(f"cmap table missing in {path}")
    num_sub = struct.unpack_from(">H", data, cmap_off + 2)[0]
    codepoints = set()
    for i in range(num_sub):
        _, _, rel = struct.unpack_from(">HHI", data, cmap_off + 4 + i * 8)
        sub = cmap_off + rel
        fmt = struct.unpack_from(">H", data, sub)[0]
        if fmt == 4:
            seg_count = struct.unpack_from(">H", data, sub + 6)[0] // 2
            end_off = sub + 14
            start_off = end_off + 2 * seg_count + 2
            for s in range(seg_count):
                end_c = struct.unpack_from(">H", data, end_off + 2 * s)[0]
                start_c = struct.unpack_from(">H", data, start_off + 2 * s)[0]
                if start_c != 0xFFFF:
                    codepoints.update(range(start_c, end_c + 1))
        elif fmt == 12:
            n_groups = struct.unpack_from(">I", data, sub + 12)[0]
            for g in range(n_groups):
                start_c, end_c, _ = struct.unpack_from(">III", data, sub + 16 + g * 12)
                codepoints.update(range(start_c, end_c + 1))
    return {chr(cp) for cp in codepoints if 0x4E00 <= cp <= 0x9FFF}


def normalize_syllable(raw):
    s = unicodedata.normalize("NFC", raw).lower().translate(TONE_MAP)
    s = "".join(ch for ch in unicodedata.normalize("NFD", s) if unicodedata.category(ch) != "Mn")
    if s.startswith(("jv", "qv", "xv", "yv")):
        s = s[0] + "u" + s[2:]
    return s


def parse_rime_dict(path, allowed_chars):
    in_body = False
    entries = []
    with path.open(encoding="utf-8") as source:
        for line in source:
            line = line.rstrip("\r\n")
            if not in_body:
                if line == "...":
                    in_body = True
                continue
            if not line or line.startswith("#"):
                continue
            parts = line.split("\t")
            if len(parts) < 2:
                continue
            word = parts[0]
            if not word or not all(ch in allowed_chars for ch in word):
                continue
            syllables = [normalize_syllable(s) for s in parts[1].split()]
            if len(syllables) != len(word) or not all(s in VALID_SYLLABLES for s in syllables):
                continue
            freq = int(parts[2]) if len(parts) >= 3 and parts[2].isdigit() else 0
            entries.append((word, tuple(syllables), freq))
    return entries


def pack_scored_table(rows):
    """Pack sorted rows into the shared zero-copy ScoredTable format.

    Layout:
      u32 count
      [u32; count + 1] offsets (relative to payload start)
      payload rows:
        u8 key_len | key utf-8 | u8 min_cost | repeat(u8 word_len | u8 cost | word utf-8)
    """
    keys = sorted(rows)
    count = len(keys)
    header = bytearray(4 + 4 * (count + 1))
    struct.pack_into("<I", header, 0, count)
    payload = bytearray()
    for i, key in enumerate(keys):
        struct.pack_into("<I", header, 4 + i * 4, len(payload))
        kb = key.encode("utf-8")
        assert 0 < len(kb) <= MAX_READING, f"invalid key length: {key!r}"
        items = sorted(rows[key].items(), key=lambda item: (item[1], item[0]))
        assert items, f"empty row for {key!r}"
        min_cost = items[0][1]
        assert 1 <= min_cost <= 255
        payload.append(len(kb))
        payload.extend(kb)
        payload.append(min_cost)
        for word, cost in items:
            wb = word.encode("utf-8")
            assert 0 < len(wb) <= 255 and 1 <= cost <= 255
            payload.append(len(wb))
            payload.append(cost)
            payload.extend(wb)
    struct.pack_into("<I", header, 4 + count * 4, len(payload))
    return bytes(header) + bytes(payload), count


def write_v1_table(name, rows):
    # Legacy v1 offset table (kept for ja.bin): N+1 little-endian byte offsets
    # followed by sorted "reading value ..." UTF-8 records.
    data = bytearray(4 * (len(rows) + 1))
    for i, key in enumerate(sorted(rows)):
        struct.pack_into("<I", data, i * 4, len(data))
        data.extend(f"{key} {rows[key]}".encode("utf-8"))
    struct.pack_into("<I", data, len(rows) * 4, len(data))
    (DEST / name).write_bytes(data)
    print(f"{name}  {len(rows):,} readings  {len(data):,} bytes")


def write_zh_v2(lex, pref, abbr):
    s_lex, n_lex = pack_scored_table(lex)
    s_pref, n_pref = pack_scored_table(pref)
    s_abbr, n_abbr = pack_scored_table(abbr)

    header_len = 32
    lex_off = header_len
    pref_off = lex_off + len(s_lex)
    abbr_off = pref_off + len(s_pref)
    header = struct.pack(
        "<4sHHIIIIII",
        RYZH_MAGIC,
        RYZH_VERSION,
        0,
        lex_off,
        len(s_lex),
        pref_off,
        len(s_pref),
        abbr_off,
        len(s_abbr),
    )
    blob = header + s_lex + s_pref + s_abbr
    (DEST / "zh.bin").write_bytes(blob)
    print(
        f"zh.bin  RYZH v{RYZH_VERSION}  "
        f"LEX={n_lex:,} ({len(s_lex):,} B)  "
        f"PREF={n_pref:,} ({len(s_pref):,} B)  "
        f"ABBR={n_abbr:,} ({len(s_abbr):,} B)  "
        f"total={len(blob):,} bytes ({len(blob) / 1024 / 1024:.2f} MiB)"
    )


def chinese(root):
    allowed_chars = font_bmp_cjk(FALLBACK_FONT)
    dicts_dir = root / "dicts"
    merged = {}
    for filename in ("zi.dict.yaml", "jichu.dict.yaml", "duoyin.dict.yaml", "diming.dict.yaml"):
        for word, syls, freq in parse_rime_dict(dicts_dir / filename, allowed_chars):
            key = (word, syls)
            if freq > merged.get(key, -1):
                merged[key] = freq

    # Local terms where product context matters (same minimal overlay as v1).
    for word, syls, freq in [
        ("质子", ("zhi", "zi"), 400_000),
        ("自助大胃王", ("zi", "zhu", "da", "wei", "wang"), 80_000),
        ("绿", ("lv",), 120_000),
    ]:
        key = (word, syls)
        merged[key] = max(merged.get(key, 0), freq)

    # Compact modern lexicon budget (~1.94 MiB uncompressed, ~0.96 MiB compressed):
    # preserves all common single chars plus ~75k high-frequency 2-5 char modern & gaming terms.
    kept = []
    for (word, syls), freq in merged.items():
        length = len(word)
        if (
            (length == 1 and freq >= 30)
            or (length == 2 and freq >= 850)
            or (length == 3 and freq >= 1150)
            or (length == 4 and freq >= 1800)
            or (length == 5 and freq >= 5000)
        ):
            if len("".join(syls)) <= MAX_READING:
                kept.append((word, syls, freq))

    total_mass = sum(freq for _, _, freq in kept)
    if total_mass <= 0:
        raise RuntimeError("No Chinese entries survived filtering")

    def freq_to_cost(freq):
        p = max(freq, 1) / total_mass
        return max(1, min(255, round(-10.0 * math.log(p))))

    # 1. LEX: full pinyin (with apostrophe disambiguation before a/e/o and lue/lve aliases).
    lex = defaultdict(dict)
    for word, syls, freq in kept:
        cost = freq_to_cost(freq)
        joined = "".join(syls)
        split = syls[0] + "".join(("'" if s[0] in "aeo" else "") + s for s in syls[1:])
        readings = {joined, split}
        if "lue" in joined or "nue" in joined:
            readings.add(joined.replace("lue", "lve").replace("nue", "nve"))
        if "lve" in joined or "nve" in joined:
            readings.add(joined.replace("lve", "lue").replace("nve", "nue"))
        for reading in readings:
            if len(reading) <= MAX_READING and cost < lex[reading].get(word, 256):
                lex[reading][word] = cost

    # Cap multi-syllable homophone tails while keeping single-syllable coverage broad.
    for key in list(lex):
        limit = 90 if key in VALID_SYLLABLES else 16
        if len(lex[key]) > limit:
            lex[key] = dict(sorted(lex[key].items(), key=lambda item: (item[1], item[0]))[:limit])

    # 2. PREF: precompute exact top-12 completions for every plain prefix whose
    # full range in LEX (including exact key and apostrophe keys) exceeds PREFIX_SCAN_LIMIT,
    # guaranteeing worst-case O(log N + 256) runtime lookup with zero truncation.
    pref_counts = defaultdict(int)
    for key in lex:
        for length in range(1, len(key) + 1):
            prefix = key[:length]
            if "'" not in prefix:
                pref_counts[prefix] += 1
    hot_prefixes = {p for p, cnt in pref_counts.items() if cnt > PREFIX_SCAN_LIMIT}

    pref = defaultdict(dict)
    for key in lex:
        if "'" in key:
            continue
        top_items = sorted(lex[key].items(), key=lambda item: (item[1], item[0]))[:3]
        for length in range(1, len(key)):
            prefix = key[:length]
            if prefix in hot_prefixes:
                for word, cost in top_items:
                    if cost < pref[prefix].get(word, 256):
                        pref[prefix][word] = cost
    pref = {
        p: dict(sorted(words.items(), key=lambda item: (item[1], item[0]))[:12])
        for p, words in pref.items()
    }

    # 3. ABBR: syllable-initial abbreviations (2..=6 syllables) + high-freq zh/ch/sh clusters.
    abbr = defaultdict(dict)
    for word, syls, freq in kept:
        n_syls = len(syls)
        if not (2 <= n_syls <= 6):
            continue
        if (n_syls == 2 and freq < 2500) or (n_syls == 3 and freq < 1500) or (n_syls >= 4 and freq < 2000):
            continue
        cost = freq_to_cost(freq)
        initials = "".join(s[0] for s in syls)
        if cost < abbr[initials].get(word, 256):
            abbr[initials][word] = cost
        if n_syls == 2 and freq >= 12_000:
            c0 = syls[0][:2] if syls[0][:2] in ("zh", "ch", "sh") else syls[0][0]
            c1 = syls[1][:2] if syls[1][:2] in ("zh", "ch", "sh") else syls[1][0]
            for cluster_key in {c0 + syls[1][0], syls[0][0] + c1, c0 + c1}:
                if cluster_key != initials and cost < abbr[cluster_key].get(word, 256):
                    abbr[cluster_key][word] = cost
    abbr = {
        k: dict(sorted(words.items(), key=lambda item: (item[1], item[0]))[:8])
        for k, words in abbr.items()
    }

    return lex, pref, abbr


def ranked(entries):
    return {key: " ".join(sorted(words, key=lambda w: (words[w], w))) for key, words in entries.items()}


def japanese(root):
    data = root / "src/data/dictionary_oss"
    filters = [
        tuple(re.compile(x) for x in line.split("\t"))
        for line in (data / "dictionary_filter.tsv").read_text(encoding="utf-8").splitlines()
        if line and not line.startswith("#")
    ]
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


def chinese_notice_block(wanxiang):
    return (
        f"Chinese conversions derived from amzxyz/rime-wanxiang-data {WANXIANG}\n"
        "(https://github.com/amzxyz/rime-wanxiang-data, dicts/{zi,jichu,duoyin,diming}.dict.yaml),\n"
        "licensed under Creative Commons Attribution 4.0 International (CC BY 4.0).\n"
        "Gizlet changes include stripping tone marks, restricting entries to standard Mandarin\n"
        "syllables and bundled BMP CJK glyphs, frequency-based pruning and quantization into\n"
        "RYZH v2 full/prefix/abbreviation tables, and minimal local vocabulary.\n\n"
        + (wanxiang / "LICENSE").read_text(encoding="utf-8").rstrip()
    )


def japanese_notice_block(mozc):
    return (
        f"Japanese conversions derived from Mozc {MOZC}.\n"
        "Gizlet uses a filtered, ranked subset of the open dictionary and romanization rules.\n\n"
        + (mozc / "LICENSE").read_text(encoding="utf-8").rstrip()
    )


def verify_rev(repo, rev):
    actual = subprocess.check_output(["git", "-C", repo, "rev-parse", "HEAD"], text=True).strip()
    if actual != rev:
        sys.exit(f"Check out {rev} in {repo} first (found {actual})")


def main(argv):
    DEST.mkdir(parents=True, exist_ok=True)
    if len(argv) == 2 and argv[0] == "--zh-only":
        wanxiang = Path(argv[1])
        verify_rev(wanxiang, WANXIANG)
        lex, pref, abbr = chinese(wanxiang)
        write_zh_v2(lex, pref, abbr)
        notices_path = DEST / "NOTICES.txt"
        existing = notices_path.read_text(encoding="utf-8")
        marker = f"Japanese conversions derived from Mozc {MOZC}."
        pos = existing.find(marker)
        if pos < 0:
            sys.exit(f"Existing NOTICES.txt missing expected Mozc marker: {marker}")
        notices = chinese_notice_block(wanxiang) + "\n\n" + existing[pos:].rstrip() + "\n"
        notices_path.write_text(notices, encoding="utf-8")
        return

    if len(argv) != 2:
        sys.exit("usage: build_ime.py <rime-wanxiang-data> <mozc> | build_ime.py --zh-only <rime-wanxiang-data>")

    wanxiang, mozc = Path(argv[0]), Path(argv[1])
    verify_rev(wanxiang, WANXIANG)
    verify_rev(mozc, MOZC)
    lex, pref, abbr = chinese(wanxiang)
    write_zh_v2(lex, pref, abbr)
    write_v1_table("ja.bin", japanese(mozc))
    notices = chinese_notice_block(wanxiang) + "\n\n" + japanese_notice_block(mozc) + "\n"
    (DEST / "NOTICES.txt").write_text(notices, encoding="utf-8")


if __name__ == "__main__":
    main(sys.argv[1:])
