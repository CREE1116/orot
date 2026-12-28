#!/usr/bin/env python3
"""한국어·영어 코퍼스 정제 및 감사(Audit) 파이프라인.

원칙:
  1. 벤치마크 누수 0건: web_ko/x1..x5, splits/dev·test, bench_v1/v2 문장 완전 차단.
  2. 한국어 Tier 1 (wiki_ko + AI Hub cor_sentence)로 깨끗한 기준 사전을 구축.
  3. web_ko/train.txt에서 저질 기계번역 스팸 문장을 기준 사전 커버리지·어절 패턴으로 제거.
  4. 한국어 Tier 2 (nsmc/shopping/steam/chatbot)는 실측 오타 블랙리스트(AI Hub) +
     1-edit(Shift/도치/중복) 확률 판정으로 오타를 복원·차단한 뒤 합류.
  5. 영어 Tier 1 (tatoeba_eng) + Tier 2 (so_questions)는 Birkbeck 실측 오타 블랙리스트 +
     1-edit 오타 필터(instntiate 등)를 적용해 개발자 용어는 살리고 오타만 제거.

산출물 (ml/data/curated/):
  - ko_clean.txt   (정제 한국어 문장, Key5Lm/경계통계 학습용)
  - ko_vocab.tsv   (정제 한국어 어휘, word\tcount\tlogp)
  - en_clean.txt   (정제 영어 문장, Key5Lm 학습용)
  - en_vocab.tsv   (정제 영어 어휘, word\tcount\tlogp)
  - audit_report.json
"""
from __future__ import annotations

import json
import math
import os
import re
import sys
import time
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))
from orot_ml.hangul import SHIFT_PAIRS, keys_to_hangul, text_to_keys  # noqa: E402

OUT_DIR = ROOT / "ml/data/curated"

# 정규식
RE_HTML_URL = re.compile(r"<[^>]+>|&[a-zA-Z#0-9]+;|https?://\S+|www\.\S+")
RE_STRAY_JAMO = re.compile(
    r"[가-힣ㄱ-ㅣ]*(?:[가-힣](?!ㅇㅇ)[ㄱ-ㅊㅌㅍㅏ-ㅛㅝ-ㅟㅢㅣㅇ]|(?<!ㅇ)[ㄱ-ㅊㅌㅍㅏ-ㅛㅝ-ㅟㅢㅣ][가-힣])[가-힣ㄱ-ㅣ]*"
)
RE_BROKEN_ALONE = re.compile(r"(?<!\S)[ㄱ-ㅎㅏ-ㅣ]+(?!\S)")
RE_REPEAT = re.compile(r"(.{1,3}?)\1{3,}")
RE_KO_WORD = re.compile(r"[가-힣]+")
RE_EN_WORD = re.compile(r"[A-Za-z]+(?:['’-][A-Za-z]+)*")
RE_WS = re.compile(r"\s+")

ALLOWED_CHOSEONG = {"ㅋㅋ", "ㅎㅎ", "ㅇㅇ", "ㅠㅠ", "ㅜㅜ", "ㄷㄷ", "ㄱㄱ", "ㅇㅈ", "ㄴㄴ", "ㅂㅂ", "ㅅㄱ", "ㅈㅅ"}


def norm_key(s: str) -> str:
    return RE_WS.sub(" ", s.strip())


def load_benchmark_leak_set() -> set[str]:
    """모든 평가셋 문장을 수집해 학습 코퍼스에서 100% 차단한다."""
    leaks: set[str] = set()
    for i in range(1, 6):
        p = ROOT / f"ml/data/web_ko/x{i}.txt"
        if p.exists():
            with p.open(encoding="utf-8", errors="ignore") as f:
                for line in f:
                    s = norm_key(line)
                    if len(s) >= 6:
                        leaks.add(s)
    for name in ("dev.jsonl", "test.jsonl"):
        p = ROOT / "ml/data/splits" / name
        if p.exists():
            with p.open(encoding="utf-8", errors="ignore") as f:
                for line in f:
                    try:
                        d = json.loads(line)
                        for k in ("cor_sentence", "err_sentence", "clean", "target", "text"):
                            v = d.get(k)
                            if isinstance(v, str) and len(v.strip()) >= 6:
                                leaks.add(norm_key(v))
                    except Exception:
                        pass
    for sub in ("bench_v1", "bench_v2"):
        dpath = ROOT / "ml/data" / sub
        if dpath.exists():
            for p in dpath.glob("*.json*"):
                try:
                    raw = p.read_text(encoding="utf-8", errors="ignore")
                    if p.suffix == ".json":
                        obj = json.loads(raw)
                        items = obj if isinstance(obj, list) else obj.get("rows", [])
                        for it in items:
                            if isinstance(it, dict):
                                for k in ("expected", "target", "text", "clean"):
                                    v = it.get(k)
                                    if isinstance(v, str) and len(v.strip()) >= 6:
                                        leaks.add(norm_key(v))
                    else:
                        for line in raw.splitlines():
                            it = json.loads(line)
                            for k in ("expected", "target", "text", "clean"):
                                v = it.get(k)
                                if isinstance(v, str) and len(v.strip()) >= 6:
                                    leaks.add(norm_key(v))
                except Exception:
                    pass
    return leaks


def clean_ko_line(s: str, keep_slang_jamo: bool = False) -> str:
    s = RE_HTML_URL.sub(" ", s)
    s = RE_REPEAT.sub(lambda m: m.group(1) * 2, s)
    s = RE_STRAY_JAMO.sub(" ", s)
    if not keep_slang_jamo:
        s = RE_BROKEN_ALONE.sub(" ", s)
    else:
        s = RE_BROKEN_ALONE.sub(lambda m: m.group(0) if m.group(0) in ALLOWED_CHOSEONG else " ", s)
    toks = []
    for t in s.split():
        ko_parts = RE_KO_WORD.findall(t)
        if any(len(w) > 12 for w in ko_parts):
            continue
        toks.append(t)
    return " ".join(toks).strip()


def ko_neighbors_1edit(w: str) -> list[tuple[str, str]]:
    """관측 한글 단어 w를 만들 수 있는 1-edit 의도 단어(Shift, 도치, 중복)."""
    k = text_to_keys(w)
    if not k or not k.isascii():
        return []
    out: dict[str, str] = {}

    def add(nk: str, op: str) -> None:
        t, broken = keys_to_hangul(nk)
        if not broken and t != w and RE_KO_WORD.fullmatch(t):
            out.setdefault(t, op)

    n = len(k)
    for i, c in enumerate(k):
        if c in SHIFT_PAIRS:
            add(k[:i] + SHIFT_PAIRS[c] + k[i + 1 :], "S")
        if i + 1 < n:
            if c.lower() == k[i + 1].lower() and c.lower() not in "zgb":
                add(k[:i] + k[i + 1 :], "D")
                add(k[: i + 1] + k[i + 2 :], "D")
            if c != k[i + 1]:
                add(k[:i] + k[i + 1] + c + k[i + 2 :], "T")
    return list(out.items())


def en_neighbors_1edit(w: str, vocab_set: set[str]) -> list[str]:
    """영문 소문자 단어 w의 1-edit(삭제/치환/도치/삽입) 이웃 중 vocab_set에 있는 것."""
    n = len(w)
    if n < 3 or n > 24:
        return []
    found: set[str] = set()
    # transpose
    for i in range(n - 1):
        if w[i] != w[i + 1]:
            c = w[:i] + w[i + 1] + w[i] + w[i + 2 :]
            if c in vocab_set:
                found.add(c)
    # delete (w had extra char)
    for i in range(n):
        c = w[:i] + w[i + 1 :]
        if c in vocab_set:
            found.add(c)
    # insert (w missed a char, e.g. instntiate -> instantiate)
    alpha = "abcdefghijklmnopqrstuvwxyz"
    for i in range(n + 1):
        pre, suf = w[:i], w[i:]
        for ch in alpha:
            c = pre + ch + suf
            if c in vocab_set:
                found.add(c)
    # substitute
    for i in range(n):
        pre, suf = w[:i], w[i + 1 :]
        for ch in alpha:
            if ch != w[i]:
                c = pre + ch + suf
                if c in vocab_set:
                    found.add(c)
    found.discard(w)
    return list(found)


def curate_english(leaks: set[str], report: dict) -> tuple[Counter[str], list[str]]:
    print("\n=== [1/2] 영어 코퍼스 정제 ===")
    t0 = time.time()
    seen: set[str] = set()
    en_t1_sents: list[str] = []
    t1_cnt: Counter[str] = Counter()

    # 1) Tatoeba (Tier 1)
    tat_path = ROOT / "ml/data/raw/tatoeba_eng/eng_sentences.tsv"
    tat_in = tat_drop = 0
    with tat_path.open(encoding="utf-8", errors="ignore") as f:
        for line in f:
            parts = line.rstrip("\n").split("\t")
            if len(parts) < 3:
                continue
            tat_in += 1
            s = RE_HTML_URL.sub(" ", parts[2]).strip()
            s = RE_WS.sub(" ", s)
            if len(s) < 4 or len(s) > 300:
                tat_drop += 1
                continue
            # 비ASCII 비율이 높은 문장 제외 (순수 영어 유지)
            non_ascii = sum(1 for c in s if ord(c) > 127)
            if non_ascii > 2:
                tat_drop += 1
                continue
            if s in leaks or s in seen:
                tat_drop += 1
                continue
            seen.add(s)
            en_t1_sents.append(s)
            for w in RE_EN_WORD.findall(s):
                wl = w.lower()
                if 1 <= len(wl) <= 24:
                    t1_cnt[wl] += 1

    print(f"  Tatoeba: in={tat_in:,} kept={len(en_t1_sents):,} drop={tat_drop:,} uniq={len(t1_cnt):,}")

    # 2) Birkbeck 실측 오타 블랙리스트 (Tatoeba <5회 & SO <15회인 순수 오타만 — div/char/dir 등 개발자 키워드 보호)
    birkbeck_raw: set[str] = set()
    bb_path = ROOT / "ml/data/en_birkbeck_missp.dat"
    if bb_path.exists():
        with bb_path.open(encoding="utf-8", errors="ignore") as f:
            for line in f:
                w = line.strip()
                if not w or w.startswith("$"):
                    continue
                wl = w.lower()
                if wl.isalpha() and t1_cnt[wl] < 5:
                    birkbeck_raw.add(wl)

    # 3) StackOverflow titles (Tier 2: 기술 어휘 보강 + 오타 필터)
    so_path = ROOT / "ml/data/raw/so_questions/titles.txt"
    so_in = so_drop = 0
    so_sents_raw: list[str] = []
    so_cnt: Counter[str] = Counter()
    with so_path.open(encoding="utf-8", errors="ignore") as f:
        for line in f:
            so_in += 1
            s = RE_HTML_URL.sub(" ", line).strip()
            s = RE_WS.sub(" ", s)
            if len(s) < 6 or len(s) > 250 or any(ord(c) > 127 for c in s):
                so_drop += 1
                continue
            if s in leaks or s in seen:
                so_drop += 1
                continue
            seen.add(s)
            so_sents_raw.append(s)
            for w in RE_EN_WORD.findall(s):
                wl = w.lower()
                if 1 <= len(wl) <= 24:
                    so_cnt[wl] += 1

    birkbeck_typos = {w for w in birkbeck_raw if so_cnt[w] < 15}
    print(f"  Birkbeck pure typo blacklist (dev-safe): {len(birkbeck_typos):,}")

    # SO 저빈도 오타 탐지: Tatoeba에 0~1회 & SO에서도 <5회인 극저빈도 단어 중 1-edit 이웃이 Tatoeba에서 50배+ 흔한 것
    t1_strong = {w for w, c in t1_cnt.items() if c >= 20}
    so_blocked_typos: dict[str, str] = {}
    for w, c in so_cnt.items():
        if t1_cnt[w] >= 2:
            continue
        if w in birkbeck_typos:
            so_blocked_typos[w] = "birkbeck"
            continue
        if c < 5 and len(w) >= 5:
            nbs = en_neighbors_1edit(w, t1_strong)
            if nbs:
                best_nb = max(nbs, key=lambda x: t1_cnt[x])
                if t1_cnt[best_nb] >= max(80, c * 60):
                    so_blocked_typos[w] = best_nb

    # 오타가 포함된 SO 문장은 오타를 교정하거나 드롭
    so_kept: list[str] = []
    so_typo_sent_drop = 0
    for s in so_sents_raw:
        ws = [w.lower() for w in RE_EN_WORD.findall(s)]
        if any(w in so_blocked_typos for w in ws):
            so_typo_sent_drop += 1
            continue
        so_kept.append(s)

    print(
        f"  SO titles: in={so_in:,} kept={len(so_kept):,} drop_basic={so_drop:,} "
        f"drop_typo_sent={so_typo_sent_drop:,} blocked_words={len(so_blocked_typos):,}"
    )
    sample_en_blocked = list(so_blocked_typos.items())[:25]
    print(f"  [Sample EN blocked typos]: {sample_en_blocked[:12]}")

    # 최종 영어 어휘: Tier 1 (2x) + 정제 SO (1x, count>=3 & not blocked)
    en_vocab: Counter[str] = Counter()
    for w, c in t1_cnt.items():
        if c >= 2 and w not in birkbeck_typos:
            en_vocab[w] += c * 2
    for w, c in so_cnt.items():
        if w in so_blocked_typos or w in birkbeck_typos:
            continue
        if w in en_vocab:
            en_vocab[w] += c
        elif c >= 3 and len(w) >= 2:
            en_vocab[w] += c

    all_en_sents = en_t1_sents + so_kept
    report["en"] = {
        "tatoeba_in": tat_in,
        "tatoeba_kept": len(en_t1_sents),
        "so_in": so_in,
        "so_kept": len(so_kept),
        "so_typo_sent_dropped": so_typo_sent_drop,
        "blocked_typo_words": len(so_blocked_typos),
        "vocab_size": len(en_vocab),
        "sample_blocked": sample_en_blocked,
        "elapsed_sec": round(time.time() - t0, 1),
    }
    return en_vocab, all_en_sents


def load_aihub_extracted(leaks: set[str]) -> list[str]:
    """ml/data/extracted/TL_spacing, TL_spell 에서 누수 없는 AI Hub 표준 한국어 문장 로드."""
    ext = ROOT / "ml/data/extracted"
    out: list[str] = []
    for sub in ("TL_spacing", "TL_spell"):
        sub_dir = ext / sub
        if not sub_dir.exists():
            continue
        for jp in sorted(sub_dir.rglob("*.json")):
            try:
                raw = json.loads(jp.read_text(encoding="utf-8"))
                for it in raw.get("data", []):
                    cs = (it.get("annotation", {}).get("cor_sentence") or "").strip()
                    if cs and norm_key(cs) not in leaks:
                        out.append(cs)
            except Exception:
                continue
    return out


def curate_korean(leaks: set[str], en_vocab: Counter[str], report: dict) -> tuple[Counter[str], list[tuple[int, str]], list[str]]:
    print("\n=== [2/2] 한국어 코퍼스 정제 (도메인 균형 + AI Hub 전체) ===")
    t0 = time.time()
    seen: set[str] = set()
    aihub_sents: list[str] = []
    wiki_sents: list[str] = []
    t1_cnt: Counter[str] = Counter()
    mixed_en_sents: list[str] = []
    mixed_en_cnt: Counter[str] = Counter()

    # 1) AI Hub splits/train.jsonl + extracted(TL_spacing, TL_spell) 표준 한국어
    aihub_in = aihub_kept = 0
    raw_err_cnt: Counter[str] = Counter()
    aihub_path = ROOT / "ml/data/splits/train.jsonl"
    with aihub_path.open(encoding="utf-8", errors="ignore") as f:
        for line in f:
            aihub_in += 1
            try:
                d = json.loads(line)
            except Exception:
                continue
            for te in d.get("token_errors", []):
                ew = te.get("err", "").strip()
                if RE_KO_WORD.fullmatch(ew):
                    raw_err_cnt[ew] += 1
            s = clean_ko_line(d.get("cor_sentence", ""))
            if len(s) < 6 or s in leaks or s in seen:
                continue
            seen.add(s)
            aihub_sents.append(s)
            aihub_kept += 1
            for w in RE_KO_WORD.findall(s):
                t1_cnt[w] += 3

    ext_sents = load_aihub_extracted(leaks)
    for raw in ext_sents:
        aihub_in += 1
        s = clean_ko_line(raw)
        if len(s) < 6 or s in leaks or s in seen:
            continue
        seen.add(s)
        aihub_sents.append(s)
        aihub_kept += 1
        for w in RE_KO_WORD.findall(s):
            t1_cnt[w] += 3

    print(f"  AI Hub (train+TL_spacing+TL_spell): in={aihub_in:,} kept={aihub_kept:,} raw_err_types={len(raw_err_cnt):,}")

    # 2) wiki_ko.txt (Tier 1 고유명사/백과사전 — vocab은 전체 반영, LM은 균형 샘플링)
    wiki_in = wiki_kept = wiki_leak = 0
    wiki_path = ROOT / "ml/data/ko_extra/wiki_ko.txt"
    with wiki_path.open(encoding="utf-8", errors="ignore") as f:
        for line in f:
            wiki_in += 1
            raw = norm_key(line)
            if raw in leaks:
                wiki_leak += 1
                continue
            s = clean_ko_line(raw)
            if len(s) < 6 or s in leaks or s in seen:
                continue
            ws = RE_KO_WORD.findall(s)
            if len(ws) < 2:
                continue
            seen.add(s)
            wiki_sents.append(s)
            wiki_kept += 1
            for w in ws:
                t1_cnt[w] += 1
            # 한영 혼합 문장에서 영어 시점 추출 (영문 토큰 + 한글은 #)
            en_ws = RE_EN_WORD.findall(s)
            if en_ws:
                for ew in en_ws:
                    ewl = ew.lower()
                    if 2 <= len(ewl) <= 20:
                        mixed_en_cnt[ewl] += 1
                if len(mixed_en_sents) < 250_000:
                    mixed_en_sents.append(s)

    print(f"  wiki_ko: in={wiki_in:,} kept={wiki_kept:,} leak_blocked={wiki_leak:,} t1_uniq={len(t1_cnt):,}")

    # 순수 오타 블랙리스트: AI Hub 오타 중 Tier 1 표준어에 0회인 단어
    ko_typo_blacklist = {w for w in raw_err_cnt if t1_cnt[w] == 0}
    print(f"  AI Hub pure typo blacklist: {len(ko_typo_blacklist):,}")

    # 3) web_ko/train.txt 기계번역 스팸 필터
    t1_known = {w for w, c in t1_cnt.items() if c >= 2}
    web_in = web_kept = web_spam_drop = 0
    web_spam_samples: list[str] = []
    web_path = ROOT / "ml/data/web_ko/train.txt"
    web_sents: list[str] = []
    web_cnt: Counter[str] = Counter()
    with web_path.open(encoding="utf-8", errors="ignore") as f:
        for line in f:
            web_in += 1
            raw = norm_key(line)
            if raw in leaks:
                continue
            s = clean_ko_line(raw)
            if len(s) < 10 or len(s) > 300 or s in leaks or s in seen:
                continue
            ws = RE_KO_WORD.findall(s)
            if len(ws) < 3:
                continue
            known_ratio = sum(1 for w in ws if w in t1_known) / len(ws)
            one_syl_ratio = sum(1 for w in ws if len(w) == 1) / len(ws)
            # 기계번역 스팸 특징: 어휘 커버리지 낮음(<0.65) 또는 1음절 어절 과다(>0.35) 또는 오타 블랙리스트 2개+
            bl_hits = sum(1 for w in ws if w in ko_typo_blacklist)
            if known_ratio < 0.65 or one_syl_ratio > 0.35 or bl_hits >= 2:
                web_spam_drop += 1
                if len(web_spam_samples) < 20:
                    web_spam_samples.append(f"(cov={known_ratio:.2f}) {s[:80]}")
                continue
            seen.add(s)
            web_sents.append(s)
            web_kept += 1
            for w in ws:
                web_cnt[w] += 2
            en_ws = RE_EN_WORD.findall(s)
            if en_ws:
                for ew in en_ws:
                    ewl = ew.lower()
                    if 2 <= len(ewl) <= 20:
                        mixed_en_cnt[ewl] += 2
                mixed_en_sents.append(s)

    print(f"  web_ko/train: in={web_in:,} kept={web_kept:,} spam_dropped={web_spam_drop:,} ({100*web_spam_drop/max(web_in,1):.1f}%)")
    for sp in web_spam_samples[:5]:
        print(f"    [Spam drop] {sp}")

    # Tier 1 통합 카운트
    std_cnt = Counter(t1_cnt)
    std_cnt.update(web_cnt)

    # 4) Tier 2 구어체 (nsmc, shopping, steam, chatbot) 확률 오타 정제
    col_sources = [
        ("nsmc.txt", "txt"),
        ("shopping.txt", "txt"),
        ("steam.txt", "txt"),
        ("chatbot.csv", "csv"),
    ]
    col_raw: list[str] = []
    col_in = 0
    for fname, fmt in col_sources:
        p = ROOT / "ml/data/colloquial" / fname
        if not p.exists():
            continue
        with p.open(encoding="utf-8", errors="ignore") as f:
            for idx, line in enumerate(f):
                if fmt == "csv" and idx == 0:
                    continue
                col_in += 1
                raw = line.split(",", 2)[0] if fmt == "csv" else line
                raw = norm_key(raw)
                if raw in leaks:
                    continue
                s = clean_ko_line(raw, keep_slang_jamo=True)
                if len(s) < 6 or len(s) > 200 or s in leaks or s in seen:
                    continue
                if len(RE_KO_WORD.findall(s)) < 2:
                    continue
                seen.add(s)
                col_raw.append(s)

    col_cnt: Counter[str] = Counter(w for s in col_raw for w in RE_KO_WORD.findall(s))
    # 구어체 의심 단어(표준어 <2회, 길이 >=2)의 1-edit 오타율 추정 및 판정
    suspects = [w for w, c in col_cnt.items() if std_cnt[w] < 2 and len(w) >= 2]
    nb_map = {w: ko_neighbors_1edit(w) for w in suspects}

    leak_op: Counter[str] = Counter()
    for w in suspects:
        if std_cnt[w] == 0:
            for t, op in nb_map[w]:
                if std_cnt[t] >= 20 and col_cnt[w] < col_cnt[t]:
                    leak_op[op] += col_cnt[w]
    base_op: Counter[str] = Counter()
    for t, c in col_cnt.items():
        if std_cnt[t] >= 20:
            k = text_to_keys(t)
            for ch in k:
                if ch in SHIFT_PAIRS:
                    base_op["S"] += c
            base_op["T"] += c * max(len(k) - 1, 0)
            base_op["D"] += c * len(k)
    eps = {op: min(leak_op[op] / base_op[op], 0.15) for op in ("S", "T", "D") if base_op[op] > 0}
    print(f"  Colloquial typo eps: { {k: round(v, 5) for k, v in eps.items()} } (suspects={len(suspects):,})")

    # 오타 판정: (1) AI Hub 블랙리스트, (2) 빈도비 기반 1-edit 오타 (원본 후보가 최소 20배+ 흔하고 기대치 이내)
    col_fix: dict[str, str] = {}
    for w in suspects:
        if w in ko_typo_blacklist:
            nbs = nb_map[w]
            if nbs:
                best_t = max(nbs, key=lambda x: std_cnt[x[0]] + col_cnt[x[0]])[0]
                col_fix[w] = best_t
            else:
                col_fix[w] = ""
            continue
        nbs = nb_map[w]
        if nbs:
            best_exp, best_t, best_tot = max(
                (((col_cnt[t] + std_cnt[t]) * eps.get(op, 0.0), t, col_cnt[t] + std_cnt[t]) for t, op in nbs),
                key=lambda x: x[0],
            )
            # 고빈도 구어체(글고, 잤어 등) 보호: 상대 후보가 최소 20배 이상 흔할 때만 오타로 판정
            kappa = 2.0 if col_cnt[w] >= 20 else 4.0
            if best_tot >= col_cnt[w] * 20 and col_cnt[w] <= kappa * best_exp:
                col_fix[w] = best_t

    def resolve_ko(w: str) -> str:
        for _ in range(2):
            if w not in col_fix or not col_fix[w]:
                break
            w = col_fix[w]
        return w

    # 구어체 문장 복원 (복원 불가 블랙리스트 오타 포함 문장은 드롭)
    col_clean_sents: list[str] = []
    col_drop_unfixable = 0
    for s in col_raw:
        ws = RE_KO_WORD.findall(s)
        if any(col_fix.get(w) == "" for w in ws):
            col_drop_unfixable += 1
            continue
        fixed = RE_KO_WORD.sub(lambda m: resolve_ko(m.group(0)), s)
        col_clean_sents.append(fixed)

    sample_ko_fixed = [(w, t, col_cnt[w]) for w, t in list(col_fix.items()) if t][:25]
    sample_ko_fixed.sort(key=lambda x: -x[2])
    print(f"  Colloquial: in={col_in:,} dedup={len(col_raw):,} kept={len(col_clean_sents):,} fixed_types={len(col_fix):,}")
    print(f"  [Sample KO fixed typos]: {sample_ko_fixed[:12]}")

    # 5) 최종 한국어 어휘 사전 구축
    # Tier 1 (표준어 2x) + 정제 Tier 2 (1x, count>=5 & not in col_fix & not in blacklist & 1음절 한영 충돌 차단)
    col_clean_cnt: Counter[str] = Counter(w for s in col_clean_sents for w in RE_KO_WORD.findall(s))
    en_tot = sum(en_vocab.values()) or 1
    col_tot = sum(col_clean_cnt.values()) or 1

    ko_vocab: Counter[str] = Counter()
    for w, c in std_cnt.items():
        if c >= 2 and w not in ko_typo_blacklist:
            ko_vocab[w] += c * 2

    blocked_1syl = 0
    for w, c in col_clean_cnt.items():
        if w in ko_typo_blacklist or w in col_fix:
            continue
        if w in ko_vocab:
            ko_vocab[w] += c
            continue
        if c < 5:
            continue
        if len(w) == 1:
            k = text_to_keys(w)
            if k and k.isascii() and k.isalpha():
                en_c = en_vocab.get(k.lower(), 0)
                if en_c > 0 and (c / col_tot) <= (en_c / en_tot) * 0.15:
                    blocked_1syl += 1
                    continue
        ko_vocab[w] += c

    # 도메인 균형 가중치 적용 문장 목록: (weight, sentence)
    # AI Hub 3x + web_ko 2x + 정제 구어체 2x + wiki_ko 1x (45만 줄 균등 추출 → 백과사전 쏠림 방지)
    wiki_stride = max(1, len(wiki_sents) // 450_000)
    wiki_balanced = wiki_sents[::wiki_stride]
    all_ko_weighted: list[tuple[int, str]] = []
    all_ko_weighted.extend((3, s) for s in aihub_sents)
    all_ko_weighted.extend((2, s) for s in web_sents)
    all_ko_weighted.extend((2, s) for s in col_clean_sents)
    all_ko_weighted.extend((1, s) for s in wiki_balanced)

    # 한영 혼합 속 고빈도 영문(약어/브랜드/기술명, 5회+)을 en_vocab 보강용으로 합산
    for w, c in mixed_en_cnt.items():
        if c >= 5 and w not in en_vocab:
            en_vocab[w] += c
        elif w in en_vocab:
            en_vocab[w] += c

    report["ko"] = {
        "aihub_in": aihub_in,
        "aihub_kept": aihub_kept,
        "wiki_in": wiki_in,
        "wiki_kept": wiki_kept,
        "wiki_balanced_for_lm": len(wiki_balanced),
        "wiki_leak_blocked": wiki_leak,
        "web_in": web_in,
        "web_kept": web_kept,
        "web_spam_dropped": web_spam_drop,
        "col_in": col_in,
        "col_kept": len(col_clean_sents),
        "col_fixed_typo_types": len(col_fix),
        "blocked_1syl_en_clash": blocked_1syl,
        "mixed_en_sents_extracted": len(mixed_en_sents),
        "vocab_size": len(ko_vocab),
        "sample_spam_dropped": web_spam_samples[:10],
        "sample_ko_fixed": sample_ko_fixed[:15],
        "elapsed_sec": round(time.time() - t0, 1),
    }
    return ko_vocab, all_ko_weighted, mixed_en_sents


def write_vocab_tsv(path: Path, vocab: Counter[str], max_words: int) -> int:
    top = vocab.most_common(max_words)
    tot = sum(c for _, c in top) + len(top)
    with path.open("w", encoding="utf-8", newline="\n") as f:
        for w, c in top:
            lp = math.log((c + 1.0) / tot)
            f.write(f"{w}\t{c}\t{lp:.6f}\n")
    return len(top)


def main() -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    t_all = time.time()
    leaks = load_benchmark_leak_set()
    print(f"Benchmark leakage guard loaded: {len(leaks):,} unique eval sentences")

    report: dict = {"leak_guard_sentences": len(leaks)}
    en_vocab, en_sents = curate_english(leaks, report)
    ko_vocab, ko_weighted, mixed_en_sents = curate_korean(leaks, en_vocab, report)

    # 파일 저장 (ko_clean.txt는 "weight\tsentence" 형식, en_clean.txt는 순수 영어 + 혼합 문장)
    with (OUT_DIR / "ko_clean.txt").open("w", encoding="utf-8", newline="\n") as f:
        for w, s in ko_weighted:
            f.write(f"{w}\t{s}\n")
    with (OUT_DIR / "en_clean.txt").open("w", encoding="utf-8", newline="\n") as f:
        for s in en_sents:
            f.write(f"1\t{s}\n")
        for s in mixed_en_sents:
            f.write(f"1\t{s}\n")
    n_en_v = write_vocab_tsv(OUT_DIR / "en_vocab.tsv", en_vocab, max_words=80000)
    n_ko_v = write_vocab_tsv(OUT_DIR / "ko_vocab.tsv", ko_vocab, max_words=220000)

    # 최종 누수 0건 사후 검증
    ko_leak_check = sum(1 for _, s in ko_weighted if s in leaks)
    en_leak_check = sum(1 for s in en_sents if s in leaks) + sum(1 for s in mixed_en_sents if s in leaks)
    report["output"] = {
        "ko_clean_lines": len(ko_weighted),
        "ko_vocab_written": n_ko_v,
        "en_clean_lines": len(en_sents) + len(mixed_en_sents),
        "en_vocab_written": n_en_v,
        "post_verify_ko_leaks": ko_leak_check,
        "post_verify_en_leaks": en_leak_check,
        "total_elapsed_sec": round(time.time() - t_all, 1),
    }
    (OUT_DIR / "audit_report.json").write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")

    print("\n=== 정제 완료 ===")
    print(json.dumps(report["output"], ensure_ascii=False, indent=2))
    assert ko_leak_check == 0 and en_leak_check == 0, "LEAKAGE DETECTED!"


if __name__ == "__main__":
    main()
