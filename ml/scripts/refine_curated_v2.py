#!/usr/bin/env python3
"""
Refine ml/data/curated -> ml/data/curated_v2 (non-destructive, zero benchmark leakage):
1. Remove colloquial Korean Shift-drop typo contamination from ko_vocab.tsv & ko_clean.txt
   (e.g. 햇는데/됏어/봣는데/왓어요/삿어요/재밋게/좋겟네요/잇어요/잇는데/먹엇/하겟/되겟/있엇/없엇).
2. Expand en_vocab.tsv from Google Web 1T (en_web_count_1w.txt) with clean >=4-letter words,
   excluding any ASCII keystroke sequence that maps to a frequent Korean word in ko_vocab.
3. Preserve ko_clean.txt & en_clean.txt full line coverage for UnitigGraph & BridgeGraph.
"""
import math
import os
import re
import sys
from pathlib import Path

ROOT = Path("/Users/leejongmin/code/orot/.claude/worktrees/bayes-mbr")
CUR_IN = ROOT / "ml/data/curated"
CUR_OUT = ROOT / "ml/data/curated_v2"
EN_WEB = Path("/Users/leejongmin/code/orot/ml/data/en_web_count_1w.txt")

# Dubeolsik Hangul -> ASCII keystrokes (for collision check against EN web words)
CHO = ['r','R','s','e','E','f','a','q','Q','t','T','d','w','W','c','z','x','v','g']
JUNG = ['k','o','i','O','j','p','u','P','h','hk','ho','hl','y','n','nj','np','nl','b','m','ml','l']
JONG = ['','r','R','rt','s','sw','sg','e','f','fr','fa','fq','ft','fx','fv','fg','a','q','qt','t','T','d','w','c','z','x','v','g']

def ko_to_keys(w: str) -> str:
    out = []
    for ch in w:
        c = ord(ch)
        if 0xAC00 <= c <= 0xD7A3:
            s = c - 0xAC00
            out.append(CHO[s // 588] + JUNG[(s % 588) // 28] + JONG[s % 28])
        else:
            return ""
    return "".join(out)

# Known standard Korean words that look like single-ㅅ/plain-consonant forms of ㅆ words (MUST KEEP)
KO_KEEP_WHITELIST = {
    "도는", "세게", "다르면", "다로", "이대", "다라", "스기", "자구",
    "잇다", "잇는", "잇는다", "잇고", "잇기", "잇게", "잇지",  # 동사 '잇다' (연결하다)
    "배", "대", "개", "새", "재", "가", "다", "바", "사", "자",
    "부리", "부리는", "달", "달을", "달이", "달에", "도", "또",
    "굴", "굴과", "굴이", "굴을", "글", "글고", "가지", "가지는",
}

# Unambiguous colloquial Shift-drop typo substrings/stems (never standard Korean orthography)
COLLOQUIAL_SHIFT_DROP_RE = re.compile(
    r"(?:"
    r"햇[어었는니네다지라던며고게]|"
    r"됏[어었는니네다지라던며고게]|"
    r"봣[어었는니네다지라던며고게]|"
    r"왓[어었는니네다지라던며고게]|"
    r"삿[어었는니네다지라던며고게]|"
    r"갓[어었는니네다지라던며고게]|"
    r"재밋[어었는니네다지라던며고게]|"
    r"맛잇[어었는니네다지라던며고게]|"
    r"잇[어었네는데을까]|"
    r"있엇|없엇|먹엇|하겟|되겟|알겟|모르겟|좋겟|싶엇|보겟|주겟|가겟|오겟|"
    r"엿습니다|졋습니다|렷습니다|쳣습니다|폇습니다|셧습니다|"
    r"졋[어었는니네다지라던며고게]|"
    r"훨신|^아에$"
    r")"
)

def main():
    CUR_OUT.mkdir(parents=True, exist_ok=True)

    # 1. Load ko_vocab.tsv & detect Shift-drop typos
    ko_rows = []
    ko_cnt = {}
    with open(CUR_IN / "ko_vocab.tsv", "r", encoding="utf-8") as f:
        for line in f:
            p = line.rstrip("\n").split("\t")
            if len(p) >= 3:
                w, c, lp = p[0], int(p[1]), float(p[2])
                ko_rows.append((w, c, lp))
                ko_cnt[w] = c

    removed_ko = set()
    for w, c, _ in ko_rows:
        if w in KO_KEEP_WHITELIST:
            continue
        if COLLOQUIAL_SHIFT_DROP_RE.search(w):
            removed_ko.add(w)
            continue
        # Statistical ㅅ->ㅆ jongseong shift-drop check: only if >=3 syllables and ㅆ variant is >=30x more frequent
        if len(w) >= 3 and all("가" <= ch <= "힣" for ch in w):
            for i, ch in enumerate(w):
                s = ord(ch) - 0xAC00
                if s % 28 == 19:  # jongseong ㅅ -> ㅆ
                    alt = w[:i] + chr(ord(ch) + 1) + w[i + 1:]
                    if ko_cnt.get(alt, 0) >= max(50, c * 30):
                        removed_ko.add(w)
                        break

    kept_ko = [(w, c) for w, c, _ in ko_rows if w not in removed_ko]
    ko_tot = sum(c for _, c in kept_ko)
    with open(CUR_OUT / "ko_vocab.tsv", "w", encoding="utf-8") as f:
        for w, c in kept_ko:
            lp = math.log(c / ko_tot)
            f.write(f"{w}\t{c}\t{lp:.6f}\n")
    print(f"[KO vocab] {len(ko_rows):,} -> {len(kept_ko):,} (removed {len(removed_ko):,} shift-drop typos)")
    print("  Sample removed:", sorted(removed_ko, key=lambda x: -ko_cnt.get(x, 0))[:20])

    # Also scan colloquial corpora for unambiguous Shift-drop typos (c >= 5) to purge from model.orot ko_vocab
    col_typos = set(removed_ko)
    col_cnt = {}
    for fname in ["nsmc.txt", "shopping.txt", "steam.txt"]:
        p = ROOT / "ml/data/colloquial" / fname
        if not p.is_file():
            continue
        with open(p, "r", encoding="utf-8", errors="ignore") as f:
            for line in f:
                for tok in line.split():
                    if len(tok) >= 2 and all("가" <= ch <= "힣" for ch in tok):
                        if tok not in KO_KEEP_WHITELIST and COLLOQUIAL_SHIFT_DROP_RE.search(tok):
                            col_cnt[tok] = col_cnt.get(tok, 0) + 1
    for w, c in col_cnt.items():
        if c >= 5:
            col_typos.add(w)
    with open(CUR_OUT / "removed_ko_typos.txt", "w", encoding="utf-8") as f:
        for w in sorted(col_typos):
            f.write(w + "\n")
    print(f"[KO typo purge list] {len(col_typos):,} unambiguous shift-drop forms -> removed_ko_typos.txt")

    # Build strict Korean keystroke collision set (c >= 5) to guard EN vocab expansion
    ko_key_collisions = set()
    for w, c in kept_ko:
        if c >= 5:
            k = ko_to_keys(w)
            if k:
                ko_key_collisions.add(k.lower())

    # Build Japanese romaji collision set from SKK-JISYO.M + SKK-JISYO.L (>=3 kana)
    ja_romaji_collisions = set()
    skk_files = [
        (ROOT / "ml/data/ja/SKK-JISYO.M.utf8", 2),
        (ROOT / "ml/data/ja/SKK-JISYO.L.utf8", 3),
    ]
    if any(p.is_file() for p, _ in skk_files):
        HIRA_DIG = {
            'きゃ':'kya','きゅ':'kyu','きょ':'kyo','しゃ':'sha','しゅ':'shu','しょ':'sho',
            'ちゃ':'cha','ちゅ':'chu','ちょ':'cho','にゃ':'nya','にゅ':'nyu','にょ':'nyo',
            'ひゃ':'hya','ひゅ':'hyu','ひょ':'hyo','みゃ':'mya','みゅ':'myu','みょ':'myo',
            'りゃ':'rya','りゅ':'ryu','りょ':'ryo','ぎゃ':'gya','ぎゅ':'gyu','ぎょ':'gyo',
            'じゃ':'ja','じゅ':'ju','じょ':'jo','びゃ':'bya','びゅ':'byu','びょ':'byo',
            'ぴゃ':'pya','ぴゅ':'pyu','ぴょ':'pyo',
        }
        HIRA_ONE = {
            'あ':'a','い':'i','う':'u','え':'e','お':'o','か':'ka','き':'ki','く':'ku','け':'ke','こ':'ko',
            'さ':'sa','し':'shi','す':'su','せ':'se','そ':'so','た':'ta','ち':'chi','つ':'tsu','て':'te','と':'to',
            'な':'na','に':'ni','ぬ':'nu','ね':'ne','の':'no','は':'ha','ひ':'hi','ふ':'fu','へ':'he','ほ':'ho',
            'ま':'ma','み':'mi','む':'mu','め':'me','も':'mo','や':'ya','ゆ':'yu','よ':'yo',
            'ら':'ra','り':'ri','る':'ru','れ':'re','ろ':'ro','わ':'wa','を':'wo','ん':'n',
            'が':'ga','ぎ':'gi','ぐ':'gu','げ':'ge','ご':'go','ざ':'za','じ':'ji','ず':'zu','ぜ':'ze','ぞ':'zo',
            'だ':'da','ぢ':'ji','づ':'zu','で':'de','ど':'do','ば':'ba','び':'bi','ぶ':'bu','べ':'be','ぼ':'bo',
            'ぱ':'pa','ぴ':'pi','ぷ':'pu','ぺ':'pe','ぽ':'po',
        }
        def hira_to_romaji(s: str) -> str:
            out = []
            i = 0
            n = len(s)
            while i < n:
                if s[i] == 'っ' and i + 1 < n:
                    nxt = HIRA_DIG.get(s[i+1:i+3]) or HIRA_ONE.get(s[i+1], '')
                    if nxt:
                        out.append(nxt[0])
                    i += 1
                    continue
                if i + 2 <= n and s[i:i+2] in HIRA_DIG:
                    out.append(HIRA_DIG[s[i:i+2]])
                    i += 2
                elif s[i] in HIRA_ONE:
                    out.append(HIRA_ONE[s[i]])
                    i += 1
                else:
                    return ""
            return "".join(out)
        for skk_p, min_kana in skk_files:
            if not skk_p.is_file():
                continue
            with open(skk_p, "r", encoding="utf-8", errors="ignore") as f:
                for line in f:
                    if not line or line.startswith(";"):
                        continue
                    head = line.split(" ", 1)[0]
                    if len(head) >= min_kana and all('\u3041' <= ch <= '\u3096' for ch in head):
                        r = hira_to_romaji(head)
                        if len(r) >= 4:
                            ja_romaji_collisions.add(r)
                            ja_romaji_collisions.add(r.replace("shi", "si").replace("chi", "ti").replace("tsu", "tu").replace("fu", "hu"))
        print(f"[JA romaji guard] {len(ja_romaji_collisions):,} readings from SKK-JISYO.M+L")

    # 2. Clean ko_clean.txt (drop tokens in removed_ko so Key5Lm/Unitig/Bridge don't learn them)
    lines_in = 0
    toks_dropped = 0
    with open(CUR_IN / "ko_clean.txt", "r", encoding="utf-8") as fin, \
         open(CUR_OUT / "ko_clean.txt", "w", encoding="utf-8") as fout:
        for line in fin:
            lines_in += 1
            if "\t" in line:
                wt, sent = line.rstrip("\n").split("\t", 1)
                toks = sent.split()
                new_toks = [t for t in toks if t not in removed_ko]
                toks_dropped += len(toks) - len(new_toks)
                if new_toks:
                    fout.write(f"{wt}\t{' '.join(new_toks)}\n")
            else:
                toks = line.split()
                new_toks = [t for t in toks if t not in removed_ko]
                toks_dropped += len(toks) - len(new_toks)
                if new_toks:
                    fout.write(" ".join(new_toks) + "\n")
    print(f"[KO corpus] cleaned {lines_in:,} lines, dropped {toks_dropped:,} contaminated typo tokens")

    # 3. Expand en_vocab.tsv with clean >=4-letter words from Google Web 1T (en_web_count_1w.txt)
    en_cnt = {}
    with open(CUR_IN / "en_vocab.tsv", "r", encoding="utf-8") as f:
        for line in f:
            p = line.rstrip("\n").split("\t")
            if len(p) >= 2:
                en_cnt[p[0].lower()] = int(p[1])
    orig_en_n = len(en_cnt)
    # Scale web counts down gently so they sit cleanly in the tail of curated en_vocab
    # (never overpowering core curated frequencies, while giving proper nouns/tech terms IV status)
    added_en = 0
    skipped_collision = 0
    max_new_en = 200_000
    if EN_WEB.is_file():
        with open(EN_WEB, "r", encoding="utf-8") as f:
            for line in f:
                if added_en >= max_new_en:
                    break
                p = line.strip().split("\t")
                if len(p) < 2:
                    continue
                w = p[0].lower()
                if len(w) < 3 or len(w) > 24 or not (w.isascii() and w.isalpha()):
                    continue
                web_c = int(p[1])
                if len(w) == 3 and web_c < 5_000_000:
                    continue
                if w in en_cnt:
                    continue
                if w in ko_key_collisions or w in ja_romaji_collisions:
                    skipped_collision += 1
                    continue
                # Exclude obvious gibberish (no vowels at all and len >= 5, e.g. 'bcdfg')
                if len(w) >= 5 and not any(v in w for v in "aeiouy"):
                    continue
                if web_c < 20_000:
                    break
                # Map web frequency to gentle curated tail count (3..30)
                scaled_c = max(3, min(30, int(math.log10(web_c) * 4) - 14))
                en_cnt[w] = scaled_c
                added_en += 1

    en_sorted = sorted(
        ((w, c) for w, c in en_cnt.items() if w not in ja_romaji_collisions),
        key=lambda x: (-x[1], x[0]),
    )
    en_tot = sum(c for _, c in en_sorted)
    with open(CUR_OUT / "en_vocab.tsv", "w", encoding="utf-8") as f:
        for w, c in en_sorted:
            lp = math.log(c / en_tot)
            f.write(f"{w}\t{c}\t{lp:.6f}\n")
    print(f"[EN vocab] {orig_en_n:,} -> {len(en_sorted):,} (+{added_en:,} clean web words, skipped {skipped_collision:,} KO-key collisions)")

    # 4. Symlink en_clean.txt into curated_v2
    dst_en = CUR_OUT / "en_clean.txt"
    if dst_en.exists() or dst_en.is_symlink():
        dst_en.unlink()
    dst_en.symlink_to(CUR_IN / "en_clean.txt")
    print("[EN corpus] linked en_clean.txt -> curated_v2/en_clean.txt")

if __name__ == "__main__":
    main()
