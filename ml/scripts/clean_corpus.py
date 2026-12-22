#!/usr/bin/env python3
"""구어체 코퍼스 정제: 단어 목록 없이 '이 토큰은 다른 말의 키보드 오타인가'를 확률로 판정해 복원한다.

1) 오타율 추정: 표준 코퍼스(AI Hub 정답문)에 흔한 w'와 거기 없는 1-edit 이웃 w의 구어체 빈도비로
   (편집 종류, 의도 키, 관측 키)별 비율 eps를 센다.
2) 빈도 판정: 구어체 빈도 c(w)가 이웃에서 새어 나올 기대치 max c(w')*eps 의 KAPPA배 이하면 오타.
3) 음절 LM 판정: 1~2)로 고친 코퍼스의 음절 3-gram으로 드문 활용형(떠나버렷대)까지 일반화한다.
   오타는 원래 말보다 흔할 수 없다. 고친 말이 원문보다 드물면 고치지 않는다 (히틀러 → 히트러).
표준 코퍼스에 2회 이상 나온 말은 건드리지 않는다.

사용: python3 ml/scripts/clean_corpus.py   # 정제 통계와 표본 출력
"""
from __future__ import annotations

import math
import random
import re
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from multiprocessing import get_context
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
for p in ("ml", "ml/scripts", "ml/proto"):
    sys.path.insert(0, str(ROOT / p))

import seg_proto as sp  # noqa: E402
from orot_ml.hangul import SHIFT_PAIRS, keys_to_hangul, text_to_keys  # noqa: E402

# 음절에 낱자모가 붙은 덩어리. 감정 표현(ㅋㅎㅠㅜㅡ, ㅇㅇ)이 아니면 입력 실수라 통째로 버린다
STRAY = re.compile(r"[가-힣ㄱ-ㅣ]*(?:[가-힣](?!ㅇㅇ)[ㄱ-ㅊㅌㅍㅏ-ㅛㅝ-ㅟㅢㅣㅇ]|(?<!ㅇ)[ㄱ-ㅊㅌㅍㅏ-ㅛㅝ-ㅟㅢㅣ][가-힣])[가-힣ㄱ-ㅣ]*")
SYLL = re.compile(r"[가-힣]+")
REPEAT = re.compile(r"(.{1,3}?)\1{3,}")  # ㅋㅋㅋㅋㅋ, 굿굿굿굿
KAPPA = 5.0       # 단어마다 오타율이 다른 정도 (평균의 5배까지 오타로 설명)
LM_MARGIN = 3.0   # 음절 LM 판정의 로그 여유. 여러 번 나온 말일수록 log(빈도)만큼 더 요구한다
LM_MAX_COUNT = 50
LM_TRUST = 10     # 이만큼 나왔고 빈도 판정도 통과한 말은 음절 LM이 배운다 (레깅스를 알아야 레깅스에도를 지킨다)
MAX_EOJEOL = 12   # 이보다 긴 한글 덩어리는 띄어쓰기를 안 한 문장


def neighbors(w: str) -> list[tuple[str, tuple[str, str, str]]]:
    """관측 w를 만들 수 있는 의도 단어들: Shift 실수, 인접 도치, 중복 입력."""
    k = text_to_keys(w)
    out: dict[str, tuple[str, str, str]] = {}

    def add(nk: str, op: tuple[str, str, str]) -> None:
        t, v = keys_to_hangul(nk)
        if not v and t != w:
            out.setdefault(t, op)

    for i, c in enumerate(k):
        if c in SHIFT_PAIRS:
            add(k[:i] + SHIFT_PAIRS[c] + k[i + 1:], ("S", SHIFT_PAIRS[c], c))
        if i + 1 < len(k):
            if c.lower() == k[i + 1].lower() and c not in "zgb":
                add(k[:i] + k[i + 1:], ("D", "", ""))
                add(k[:i + 1] + k[i + 2:], ("D", "", ""))
            if c != k[i + 1]:
                add(k[:i] + k[i + 1] + c + k[i + 2:], ("T", "", ""))
    return list(out.items())


def pretty(s: str) -> str:
    """HTML 찌꺼기·과도한 반복·띄어쓰기 없는 덩어리를 정리한다."""
    s = re.sub(r"<[^>]+>|&[a-z]+;|https?://\S+", " ", s)
    s = STRAY.sub(" ", REPEAT.sub(lambda m: m.group(1) * 2, s))
    return " ".join(t for t in s.split() if max(map(len, SYLL.findall(t)), default=0) <= MAX_EOJEOL)


EN_TOKEN = re.compile(r"[A-Za-z]+(?:['’-][A-Za-z]+)*")


def en_view_pure(s: str) -> str:
    """영어 팩 시점: 자연어 단어만 남긴다. 숫자·점·밑줄·camelCase가 섞인 코드 조각은 버린다.
    `#`(외래 토큰)은 실제 다른 문자에만 쓴다. 약어를 #로 바꾸면 언어 전환이 흔하다고 잘못 배운다."""
    out = []
    for t in s.split():
        t = t.strip(".,!?;:()[]{}\"'“”‘’…/")
        if EN_TOKEN.fullmatch(t):
            if not re.search(r"[a-z][A-Z]", t):
                out.append(sp.en_view(t))
        elif m := re.fullmatch(r"\d+([a-z]+)", t):  # 7th: 엔진은 숫자에서 끊고 'th'만 받는다
            out.append(m.group(1))
        elif not re.search(r"[A-Za-z]", t) and any(c.isalpha() for c in t):
            out.append(sp.FOREIGN)
    return " ".join(out)


class SyllLM:
    """음절 3-gram (Witten-Bell). 학습은 WBLM 그대로."""

    def __init__(self, counts: Counter):
        self.lm = sp.WBLM(3)
        for w, c in counts.items():
            s = "^^" + w + "$"
            for i in range(2, len(s)):
                self.lm.vocab.add(s[i])
                for k in range(3):
                    self.lm.counts[s[i - k:i]][s[i]] += c
        self.lm.finish()

    def logp(self, w: str) -> float:
        s = "^^" + w + "$"
        return sum(self.lm.logp(s[i], s[i - 2:i]) for i in range(2, len(s)))


_G: dict = {}


def _nb(w: str):
    return w, neighbors(w)


def _lm_fix(item):
    """음절 LM이 '고친 말 + 오타 비용'을 원문보다 확실히 그럴듯하게 보면 복원. 재밋엇음처럼 두 번 틀린 말까지."""
    w, c = item
    lm, eps = _G["lm"], _G["eps"]
    cur, base = w, lm.logp(w)
    for _ in range(3):
        best = max(((lm.logp(t) + math.log(eps[op]), t) for t, op in neighbors(cur) if op in eps), default=None)
        if not best or best[0] <= base + LM_MARGIN + math.log(c):
            break
        cur, base = best[1], lm.logp(best[1])
    return (w, cur) if cur != w else None


def build_fix_map(std: list[str], col: list[str]) -> tuple[dict[str, str], dict]:
    c_std = Counter(t for s in std for t in SYLL.findall(s))
    c_col = Counter(t for s in col for t in SYLL.findall(s))
    suspects = [w for w in c_col if c_std[w] < 2 and len(w) >= 2]
    with ProcessPoolExecutor(4) as ex:
        nb = dict(ex.map(_nb, suspects, chunksize=5000))

    # 1) 오타율: 표준에 흔한 의도 단어(20회+)의 구어체 출현 대비 표준에 없는 이웃의 출현
    leak: Counter = Counter()
    for w in suspects:
        if c_std[w] == 0:
            for t, op in nb[w]:
                if c_std[t] >= 20 and c_col[w] < c_col[t]:
                    leak[op] += c_col[w]
    base: Counter = Counter()
    for t, c in c_col.items():
        if c_std[t] >= 20:
            k = text_to_keys(t)
            for i, ch in enumerate(k):
                if ch in SHIFT_PAIRS:
                    base["S", ch, SHIFT_PAIRS[ch]] += c
            base["T", "", ""] += c * (len(k) - 1)
            base["D", "", ""] += c * len(k)
    eps = {op: min(leak[op] / base[op], 0.2) for op in leak if base[op] and leak[op] >= 5}

    # 2) 빈도 판정
    fix: dict[str, str] = {}
    for w in suspects:
        cand = max(((c_col[t] + c_std[t]) * eps.get(op, 0.0), t) for t, op in nb[w]) if nb[w] else (0.0, "")
        if c_col[w] <= KAPPA * cand[0]:
            fix[w] = cand[1]

    # 3) 음절 LM 판정: 2)를 통과한 저빈도 토큰. 자기 자신을 정당화하지 못하게 LM 학습에서는 뺀다
    rest = [(w, c_col[w]) for w in suspects if w not in fix and c_col[w] < LM_MAX_COUNT]
    unsure = {w for w, c in rest if c < LM_TRUST}
    merged = Counter(c_std)
    for w, c in c_col.items():
        if w not in unsure:
            merged[resolve(w, fix)] += c
    _G.update(lm=SyllLM(merged), eps=eps)
    n2 = len(fix)
    with ProcessPoolExecutor(4, mp_context=get_context("fork")) as ex:  # LM을 복사 없이 물려준다
        fix.update((w, t) for w, t in filter(None, ex.map(_lm_fix, rest, chunksize=5000)) if c_col[t] + c_std[t] >= c_col[w] - 1)
    return fix, {"eps": eps, "suspects": len(suspects), "by_count": n2, "by_lm": len(fix) - n2, "c_col": c_col}


def resolve(w: str, fix: dict[str, str]) -> str:
    """잇엇어 -> 있엇어 -> 있었어 처럼 두 번까지 따라간다."""
    for _ in range(2):
        if w not in fix:
            break
        w = fix[w]
    return w


def clean(std: list[str], col: list[str]) -> tuple[list[str], dict[str, str], dict]:
    seen: set[str] = set()
    uniq = []
    for s in map(pretty, col):
        key = re.sub(r"\W+", "", s)
        if len(key) >= 2 and key not in seen:
            seen.add(key)
            uniq.append(s)
    fix, info = build_fix_map(std, uniq)
    info["dup"] = len(col) - len(uniq)
    return [SYLL.sub(lambda m: resolve(m.group(), fix), s) for s in uniq], fix, info


if __name__ == "__main__":
    from train_model import load_aihub_clean_sentences, load_colloquial_sentences, load_forbidden_sentences

    assert dict(neighbors("잇는"))["있는"] == ("S", "T", "t")
    assert pretty("ㅋㅋㅋㅋㅋㅋ <br>굿") == "ㅋㅋ 굿"
    assert pretty("좋아요ㅎㅎ 좋앙ㅛ ㅂ가볍게 ㄹㅇ 네ㅇㅇ") == "좋아요ㅎㅎ ㄹㅇ 네ㅇㅇ"
    assert en_view_pure("Don't use IPv4, gapi.client or getUser with SQL! 한글") == "dont use or with sql #"
    fb = load_forbidden_sentences()
    std_, col_ = load_aihub_clean_sentences(fb), load_colloquial_sentences(fb)
    _, fx, inf = clean(std_, col_)
    cc = inf.pop("c_col")
    print({k: v for k, v in inf.items() if k != "eps"})
    for op, e in sorted(inf["eps"].items(), key=lambda t: -t[1]):
        print("  ", op, f"{e:.5f}")
    top = sorted(fx, key=lambda w: -cc[w])
    print("고빈도:", ", ".join(f"{w}({cc[w]})→{fx[w]}" for w in top[:120]))
    r = random.Random(0)
    print("무작위:", ", ".join(f"{w}({cc[w]})→{fx[w]}" for w in r.sample(top, 120)))
    print("미수정 저빈도:", ", ".join(r.sample([w for w in cc if w not in fx and cc[w] < 5], 80)))
