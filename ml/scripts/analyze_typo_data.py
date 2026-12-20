#!/usr/bin/env python3
"""
AI Hub 71560 오탈자 데이터(TL_typo, VL_typo)의
PC 쿼티 필터링, 두벌식 키 시퀀스 기반 물리 오류 유형 분석,
조합 깨짐(Tier 1) vs 완성형(Tier 2) 분포, TL/VL 중복 검증 스크립트.
"""
from __future__ import annotations

import json
import math
import re
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXTRACTED = ROOT / "ml" / "data" / "extracted"

# 두벌식 키 <-> 자모 매핑
KEY_TO_JAMO = dict(zip(
    "qwertyuiopasdfghjklzxcvbnmQWERTYUIOP",
    "ㅂㅈㄷㄱㅅㅛㅕㅑㅐㅔㅁㄴㅇㄹㅎㅗㅓㅏㅣㅋㅌㅊㅍㅠㅜㅡㅃㅉㄸㄲㅆㅛㅕㅑㅒㅖ",
))
JAMO_TO_KEY: dict[str, str] = {}
for _k, _v in KEY_TO_JAMO.items():
    if _v not in JAMO_TO_KEY or _k.islower():
        JAMO_TO_KEY[_v] = _k

CHO = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ"
JUNG = "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ"
JONG = [""] + list("ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ")
SPLIT = {
    "ㅘ": "ㅗㅏ", "ㅙ": "ㅗㅐ", "ㅚ": "ㅗㅣ", "ㅝ": "ㅜㅓ", "ㅞ": "ㅜㅔ",
    "ㅟ": "ㅜㅣ", "ㅢ": "ㅡㅣ",
    "ㄳ": "ㄱㅅ", "ㄵ": "ㄴㅈ", "ㄶ": "ㄴㅎ", "ㄺ": "ㄹㄱ", "ㄻ": "ㄹㅁ",
    "ㄼ": "ㄹㅂ", "ㄽ": "ㄹㅅ", "ㄾ": "ㄹㅌ", "ㄿ": "ㄹㅍ", "ㅀ": "ㄹㅎ",
    "ㅄ": "ㅂㅅ",
}

# QWERTY 2D 물리 좌표 (표준 스태거드 키보드)
QWERTY_ROWS = [
    ("qwertyuiop", 0.0, 0.0),
    ("asdfghjkl", 0.25, 1.0),
    ("zxcvbnm", 0.75, 2.0),
]
KEY_POS: dict[str, tuple[float, float]] = {}
for row_str, x_off, y in QWERTY_ROWS:
    for idx, ch in enumerate(row_str):
        KEY_POS[ch] = (x_off + idx, y)


def is_adjacent_key(a: str, b: str, max_dist: float = 1.55) -> bool:
    al, bl = a.lower(), b.lower()
    if al == bl:
        return False
    if al not in KEY_POS or bl not in KEY_POS:
        return False
    ax, ay = KEY_POS[al]
    bx, by = KEY_POS[bl]
    return math.hypot(ax - bx, ay - by) <= max_dist


def decompose_hangul(text: str) -> str:
    out: list[str] = []
    for ch in text:
        if "가" <= ch <= "힣":
            code = ord(ch) - 0xAC00
            cho, jung, jong = code // 588, (code % 588) // 28, code % 28
            out.append(CHO[cho])
            out.append(SPLIT.get(JUNG[jung], JUNG[jung]))
            if jong:
                out.append(SPLIT.get(JONG[jong], JONG[jong]))
        elif ch in SPLIT:
            out.append(SPLIT[ch])
        else:
            out.append(ch)
    return "".join(out)


def hangul_to_keys(text: str) -> str | None:
    """한글(완성형+호환자모)만으로 이뤄진 토큰을 두벌식 키열로 변환. 그 외 문자 포함 시 None."""
    jamos = decompose_hangul(text)
    keys: list[str] = []
    for j in jamos:
        k = JAMO_TO_KEY.get(j)
        if k is None:
            return None
        keys.append(k)
    return "".join(keys)


def has_standalone_jamo(text: str) -> bool:
    return any("ㄱ" <= ch <= "ㅣ" for ch in text)


def osa_distance(a: str, b: str) -> int:
    """Optimal String Alignment (Damerau-Levenshtein with adjacent transposition)."""
    la, lb = len(a), len(b)
    if abs(la - lb) > 3:
        return abs(la - lb) + 1
    dp = [[0] * (lb + 1) for _ in range(la + 1)]
    for i in range(la + 1):
        dp[i][0] = i
    for j in range(lb + 1):
        dp[0][j] = j
    for i in range(1, la + 1):
        for j in range(1, lb + 1):
            cost = 0 if a[i - 1] == b[j - 1] else 1
            dp[i][j] = min(
                dp[i - 1][j] + 1,
                dp[i][j - 1] + 1,
                dp[i - 1][j - 1] + cost,
            )
            if i > 1 and j > 1 and a[i - 1] == b[j - 2] and a[i - 2] == b[j - 1]:
                dp[i][j] = min(dp[i][j], dp[i - 2][j - 2] + 1)
    return dp[la][lb]


def classify_dist1(obs: str, cor: str) -> str:
    """키 편집거리 1인 (obs, cor)의 물리적 오류 유형 분류."""
    lo, lc = len(obs), len(cor)
    if lo == lc:
        diffs = [i for i in range(lo) if obs[i] != cor[i]]
        if len(diffs) == 1:
            i = diffs[0]
            if obs[i].lower() == cor[i].lower():
                return "shift_miss" if obs[i].islower() else "shift_extra"
            if is_adjacent_key(obs[i], cor[i]):
                return "adjacent_sub"
            return "non_adj_sub"
        if len(diffs) == 2 and diffs[1] == diffs[0] + 1:
            i = diffs[0]
            if obs[i] == cor[i + 1] and obs[i + 1] == cor[i]:
                return "transposition"
            # shift 지연/조기: 예) Rk vs rK
            if obs[i].lower() == cor[i].lower() and obs[i + 1].lower() == cor[i + 1].lower():
                return "shift_delay"
    elif lo + 1 == lc:
        return "delete_1key"
    elif lo == lc + 1:
        # 중복 연타인지 확인
        for i in range(lo):
            if obs[:i] + obs[i + 1:] == cor:
                if (i > 0 and obs[i] == obs[i - 1]) or (i + 1 < lo and obs[i] == obs[i + 1]):
                    return "double_tap"
                return "insert_1key"
    return "other_d1"


def analyze_split(name: str, json_path: Path) -> set[str]:
    print(f"\n{'='*70}\n[{name}] {json_path.name}\n{'='*70}")
    raw = json.loads(json_path.read_text(encoding="utf-8"))
    items = raw["data"]
    print(f"Total sentences: {len(items):,}")

    iface_kb = Counter()
    pc_items = []
    cor_sents: set[str] = set()
    for it in items:
        meta = it.get("metadata_info", {})
        iface = meta.get("interface", "?")
        kb = meta.get("keyboard", "?")
        iface_kb[(iface, kb)] += 1
        if iface == "pc" and kb == "쿼티":
            pc_items.append(it)
            cor_sents.add(it["annotation"]["cor_sentence"].strip())

    print("Interface x Keyboard distribution:")
    for (iface, kb), cnt in iface_kb.most_common():
        print(f"  {iface:10s} | {kb:10s} : {cnt:,}")

    print(f"\nPC QWERTY sentences: {len(pc_items):,} (unique cor_sentence: {len(cor_sents):,})")

    err_scope = Counter()
    tier_counts = Counter()
    dist_counts = Counter()
    d1_types = Counter()
    d1_by_tier = defaultdict(Counter)
    examples: dict[str, list[tuple[str, str, str, str]]] = defaultdict(list)

    for it in pc_items:
        for err in it["annotation"].get("errors", []):
            et = (err.get("err_text") or "").strip()
            ct = (err.get("cor_text") or "").strip()
            if not et or not ct or et == ct:
                continue
            if " " in et or " " in ct:
                err_scope["multi_word_or_spacing"] += 1
                continue
            ek = hangul_to_keys(et)
            ck = hangul_to_keys(ct)
            if ek is None or ck is None:
                err_scope["non_pure_hangul_token"] += 1
                continue
            err_scope["single_hangul_token"] += 1

            tier = "Tier1_broken_jamo" if has_standalone_jamo(et) else "Tier2_complete_syll"
            tier_counts[tier] += 1

            d = osa_distance(ek, ck)
            d_bucket = str(d) if d <= 3 else "4+"
            dist_counts[d_bucket] += 1

            if d == 1:
                t = classify_dist1(ek, ck)
                d1_types[t] += 1
                d1_by_tier[tier][t] += 1
                if len(examples[t]) < 6:
                    examples[t].append((et, ct, ek, ck))
            elif d == 2:
                # 대소문자 무시 거리 체크 (Shift 지연 등)
                if ek.lower() == ck.lower():
                    d1_types["shift_multi_or_delay(d2)"] += 1
                    d1_by_tier[tier]["shift_multi_or_delay(d2)"] += 1
                    if len(examples["shift_multi_or_delay(d2)"]) < 6:
                        examples["shift_multi_or_delay(d2)"].append((et, ct, ek, ck))

    total_errs = sum(err_scope.values())
    print(f"\nError token scope (total {total_errs:,}):")
    for k, v in err_scope.most_common():
        print(f"  {k:25s}: {v:7,} ({v/total_errs*100:5.1f}%)")

    n_single = err_scope["single_hangul_token"]
    print(f"\nSingle Hangul token — Tier split (n={n_single:,}):")
    for k, v in tier_counts.most_common():
        print(f"  {k:25s}: {v:7,} ({v/n_single*100:5.1f}%)")

    print(f"\nKey-level OSA edit distance (n={n_single:,}):")
    for k in ["1", "2", "3", "4+"]:
        v = dist_counts[k]
        print(f"  dist {k:3s}: {v:7,} ({v/n_single*100:5.1f}%)")

    print("\nDistance-1 (+ shift_delay) physical error breakdown:")
    d1_total = sum(d1_types.values())
    for k, v in d1_types.most_common():
        t1 = d1_by_tier["Tier1_broken_jamo"][k]
        t2 = d1_by_tier["Tier2_complete_syll"][k]
        print(f"  {k:25s}: {v:6,} ({v/n_single*100:5.1f}% of single, {v/d1_total*100:5.1f}% of d1)  [Tier1:{t1:,} / Tier2:{t2:,}]")

    print("\nRepresentative examples:")
    for k, exs in examples.items():
        sample_str = ", ".join(f"{et}→{ct}({ek}→{ck})" for et, ct, ek, ck in exs[:5])
        print(f"  {k:25s}: {sample_str}")

    return cor_sents


def main() -> None:
    tl_sents = analyze_split("TL_typo", EXTRACTED / "TL_typo" / "오탈자.json")
    vl_sents = analyze_split("VL_typo", EXTRACTED / "VL_typo" / "오탈자.json")
    overlap = tl_sents & vl_sents
    print(f"\n{'='*70}")
    print(f"Unique PC QWERTY cor_sentence — TL: {len(tl_sents):,}, VL: {len(vl_sents):,}, Overlap: {len(overlap):,}")


if __name__ == "__main__":
    main()
