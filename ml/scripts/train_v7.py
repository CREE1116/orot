#!/usr/bin/env python3
"""v6.x 디코더용 모델 학습 (디코더·포맷은 그대로, 코퍼스만 바꿔 비교).

사용: python3 ml/scripts/train_v7.py --corpus raw|ko|clean --out models/x.orot
  raw   = 기존 v6.5 레시피 (AI Hub 오타 목록 차단)
  ko    = clean_corpus.py 한국어 정제 (단어 목록 없음)
  clean = ko + 영어 코드 조각 제거
평가용 문장(bench_v2의 dev/test, bench_v1 원본, AI Hub dev/test)은 학습에서 뺀다. 검증한 모델을 그대로 배포한다.
"""
from __future__ import annotations

import argparse
import json
import math
import random
import re
import sys
import time
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from itertools import combinations
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
for p in ("ml", "ml/scripts", "ml/proto"):
    sys.path.insert(0, str(ROOT / p))

import seg_proto as sp  # noqa: E402
from bench_v2 import load_web, shingles, split_of  # noqa: E402
from clean_corpus import SYLL, clean, en_view_pure  # noqa: E402
from eval_general import corrupt  # noqa: E402
from orot_ml.hangul import keys_to_hangul, text_to_keys  # noqa: E402
from proto_refine_corpus import (  # noqa: E402
    build_two_tier_ko_vocab_and_syll,
    write_orot_refined,
)
from proto_scale_prune import build_refined_en_vocab  # noqa: E402
from proto_v64 import ProtoV6Pure3, generate_synthetic_pure3_syll  # noqa: E402
from train_model import (  # noqa: E402
    load_aihub_clean_sentences,
    load_colloquial_sentences,
    load_forbidden_sentences,
    load_train_typo_noise_set,
)


def _count(args):
    sents, view, seed = args
    rng, lm = random.Random(seed), sp.WBLM()
    for s in sents:
        if v := sp.inject_foreign(view(s), 0.02, rng):
            lm.add(v)
    return dict(lm.counts), lm.vocab


def slip(s: str, rng: random.Random, rate: float) -> str:
    """어절의 rate만큼 키보드 실수를 넣는다 (한국어 팩 안에서만, 종류 비율은 AI Hub 실측)."""
    def one(w: str) -> str:
        if rng.random() < rate and SYLL.fullmatch(w) and (k := corrupt(text_to_keys(w), rng)):
            return keys_to_hangul(k)[0]
        return w
    return " ".join(map(one, s.split())) if rate else s


def key_lm(sents: list[str], view, ex: ProcessPoolExecutor) -> sp.WBLM:
    lm = sp.WBLM()
    n = 3
    for counts, vocab in ex.map(_count, [(sents[i::n], view, i) for i in range(n)]):
        lm.vocab |= vocab
        for h, c in counts.items():
            lm.counts[h].update(c)
    lm.finish()
    return lm


def next_words(en: list[str]) -> dict[str, float]:
    """한 음절 한글과 겹치는 영어 낱말(to/새, did/양) 뒤에 오는 말과의 PMI. 보류한 어절을 되돌릴지 정한다."""
    uni: Counter[str] = Counter()
    bi: Counter[tuple[str, str]] = Counter()
    for s in en:
        w = re.findall(r"[a-z]+", s.lower())
        uni.update(w)
        bi.update(zip(w, w[1:]))
    n = sum(uni.values())
    heads = {w for w, c in uni.items() if 2 <= len(w) <= 3 and c >= 300
             and len((h := keys_to_hangul(w))[0]) == 1 and not h[1]}
    out = {f"{h} ": 0.0 for h in heads}  # "to " = 보류할 수 있는 말
    for (h, w), c in bi.items():
        if h in heads and c >= 3 and (len(w) >= 2 or w in "ai") and (pmi := math.log(c * n / (uni[h] * uni[w]))) > -2:
            out[f"{h} {w}"] = pmi
    return out


def ko_stem(w: str, suffixes: list[str]) -> str:
    """조사를 뗀 앞 두 음절 (땅을 → 땅, 찌르는 → 찌르). 디코더 `pair_stem`과 같아야 한다."""
    for n in range(min(4, len(w) - 1), 0, -1):
        if w[-n:] in suffixes:
            w = w[:-n]
            break
    return w[:2]


def ko_pairs(sents: list[str], suffixes: list[str], min_count: int = 3) -> dict[str, float]:
    """앞말과 지금 어간의 PMI. Shift 하나(땅/당)나 이웃한 키 순서(도미/됨)만 달라도 아는 말이 되는 어간만 싣는다.

    앞말은 두 가지로 본다: 어간('서울 땅')과 끝 음절('~될 때'). '때 '는 짝을 세어 둔 어간이라는 표시다."""
    suffixes = set(suffixes)
    uni: Counter[str] = Counter()
    left: Counter[str] = Counter()
    bi: Counter[tuple[str, str]] = Counter()
    memo: dict[str, str] = {}
    for s in sents:
        ws = re.findall(r"[가-힣]+", s)
        st = [memo.get(w) or memo.setdefault(w, ko_stem(w, suffixes)) for w in ws]
        ends = ["~" + w[-1] for w in ws]
        uni.update(st)
        for prev in (st, ends):
            left.update(prev[:-1])
            bi.update(zip(prev, st[1:]))
    n = sum(uni.values())
    # 외래어 바로 뒤에 붙는 한글(PC방, PR을). 외래어는 무엇이든 '#'로만 센다
    stick = Counter(ko_stem(w, suffixes) for s in sents for w in re.findall(r"[A-Za-z]([가-힣]+)", s))
    glued = {f"# {w}": math.log(c * n / (stick.total() * uni[w])) for w, c in stick.items() if c >= min_count and uni[w]}
    by_plain: dict[str, set[str]] = defaultdict(set)
    for w, c in uni.items():
        if c >= min_count:
            by_plain[text_to_keys(w).lower()].add(w)
    clash: set[str] = set()
    for k, ws in by_plain.items():
        rival = ws.union(*(by_plain.get(k[:i] + k[i + 1] + k[i] + k[i + 2:], ()) for i in range(len(k) - 1)))
        # 한쪽만 흔하면 된다. 드문 쪽(도니)을 빼면 '처리 도니'가 이상하다는 것을 못 본다
        if len(rival) > 1 and max(uni[w] for w in rival) >= 20:
            clash |= rival
    out = {f"{w} ": 0.0 for w in clash}
    return out | glued | {f"{a} {b}": math.log(c * n / (left[a] * uni[b])) for (a, b), c in bi.items() if c >= min_count and b in clash}


def with_loans(en_logp: dict[str, float], en: list[str], ko: list[str], min_count: int = 5) -> dict[str, float]:
    """한국어 글에 쓰인 영어 낱말(sns, ktx)도 영어 글의 낱말과 한데 모아 세고, 드문 것은 버린다(키 LM이 맡는다).

    낱말 횟수만 세고 섞인 문장은 배우지 않는다."""
    word = re.compile(r"(?<![A-Za-z0-9])[A-Za-z]{2,12}(?![A-Za-z0-9])")
    loans = Counter(w.lower() for s in ko for w in word.findall(s))
    n_en = sum(len(word.findall(s)) for s in en)
    n = n_en + loans.total()
    cnt = {w: math.exp(en_logp.get(w, -math.inf)) * n_en + loans[w] for w in en_logp.keys() | loans.keys()}
    return {w: math.log(c / n) for w, c in cnt.items() if c >= min_count}


def word_endings(en: list[str]) -> dict[str, float]:
    """'*ek' = ek로 끝나는 영단어 종류 수의 로그. 영어 뒤 꼬리가 조사(다)인지 철자(Temasek)인지 가른다."""
    words = {w for s in en for w in re.findall(r"(?<!\S)[A-Za-z][a-z]{3,}(?!\S)", s)}
    ends = Counter(w[-n:] for w in {w.lower() for w in words} for n in range(2, 7) if len(w) > n + 1)
    return {f"*{e}": math.log(c) for e, c in ends.items() if c >= 2 and not keys_to_hangul(e)[1]}


def missed_shift_habits(std: list[str], col: list[str]) -> set[str]:
    """재밋네요, 왓어, 잇엇으면: 표준문에 없고 받침 ㅅ을 ㅆ으로 되살린 꼴이 더 흔한 말. 버릇이라 오타율 추정으로는 안 걸러진다."""
    s_cnt = Counter(t for s in std for t in re.findall(r"[가-힣]+", s))
    c_cnt = Counter(t for s in col for t in re.findall(r"[가-힣]+", s))
    s_pre, c_pre = Counter(), Counter()  # 앞부분 빈도: 재밋게·재밋슴도 '재밋' 대 '재밌'으로 함께 판단한다
    for cnt, pre in ((s_cnt, s_pre), (c_cnt, c_pre)):
        for w, c in cnt.items():
            for i in range(2, len(w) + 1):
                pre[w[:i]] += c
    out = set()
    for w, c in c_cnt.items():
        at = [i for i, ch in enumerate(w) if (ord(ch) - 0xAC00) % 28 == 19][:4]  # 19 = 받침 ㅅ, 20 = ㅆ
        for n in range(1, len(at) + 1):
            for ix in combinations(at, n):
                r = "".join(chr(ord(ch) + 1) if i in ix else ch for i, ch in enumerate(w))
                a, b = w[: ix[-1] + 1], r[: ix[-1] + 1]
                if s_cnt[w]:
                    continue
                if s_cnt[r] + c_cnt[r] > c or (len(a) > 1 and not s_pre[a] and s_pre[b] + c_pre[b] > c_pre[a]):
                    out.add(w)
    return out


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--corpus", choices=("raw", "ko", "clean"), default="clean")
    ap.add_argument("--out", required=True)
    ap.add_argument("--typos", type=int, default=5000, help="2단계 학습에 쓸 AI Hub 실제 오타 수")
    ap.add_argument("--slip", type=float, default=0.01, help="키 n-gram 학습에 넣을 키보드 실수 비율(어절당)")
    ap.add_argument("--reuse-clean", action="store_true", help="직전 정제 결과(ml/data/clean_col.json) 재사용")
    ap.add_argument("--version", default="v7")
    ap.add_argument("--web", action="store_true", help="FineWeb-2 웹 글(web_corpus.py)을 더한다")
    a = ap.parse_args()
    t0 = time.time()

    def log(m):
        print(f"[{time.time() - t0:5.0f}s] {m}", flush=True)

    bench_ko = set(sp.load_ko(1500, random.Random(0))[:1000])
    en_all = sp.load_en(10**9, random.Random(0))
    bench_en = set(en_all[:1500])
    forbidden = load_forbidden_sentences() | bench_ko
    std = [s for s in load_aihub_clean_sentences(forbidden) if split_of(s) == "train"]
    talk = load_colloquial_sentences(forbidden)
    col = [s for s in talk if split_of(s) == "train"]
    if a.web:  # 벤치에 쓰는 문장이 웹에도 실려 있으면 뺀다
        held = set().union(*(shingles(s) for s in load_aihub_clean_sentences(set()) + talk if split_of(s) != "train"))
        web = [s for s in load_web("train") if not shingles(s) & held]
        log(f"웹 {len(web):,}문장")
        col += web
    # 음절·단어 통계는 '의도한 말'(정제본), 키 n-gram은 '실제로 눌린 키'(실수 포함)를 배운다.
    # 키 n-gram까지 정제하면 '파느ㅡㄴ' 같은 실수를 한국어로 못 알아보고 '판mms'로 쪼갠다.
    typed = list(dict.fromkeys(col))
    casual = [s for s in dict.fromkeys(talk) if split_of(s) == "train"] if a.web else []
    if a.corpus != "raw":
        cache = ROOT / "ml/data/clean_col.json"
        if a.reuse_clean and cache.exists():
            col = json.loads(cache.read_text(encoding="utf-8"))
        else:
            col, _, info = clean(std, col)
            log({k: info[k] for k in ("dup", "by_count", "by_lm")})
            cache.write_text(json.dumps(col, ensure_ascii=False), encoding="utf-8")
    noise = load_train_typo_noise_set() if a.corpus == "raw" else missed_shift_habits(std, col)
    log(f"밀린 Shift 버릇 {len(noise):,}개: {sorted(noise)[::len(noise) // 60 + 1]}")

    rng = random.Random(42)
    en_all = [s for s in en_all if s not in bench_en and split_of(s) == "train"]
    so = set((ROOT / "ml/data/raw/so_questions/titles.txt").read_text(encoding="utf-8").splitlines())
    en = [s for s in en_all if s not in so and len(s) >= 10][:350000] + [s for s in en_all if s in so]
    rng.shuffle(en)
    rng.shuffle(col)
    if a.corpus == "raw":
        norm_train, norm_dev, col = col[:20000], col[20000:22500], col[22500:]
    else:  # '고치면 안 되는 말' 예시는 검증된 표준문에서. 리뷰의 미등재 토큰은 태반이 붙여쓰기·오타다
        rng.shuffle(std)
        norm_train, norm_dev, std = std[:8000], std[8000:10000], std[10000:]
    log(f"std={len(std):,} col={len(col):,} en={len(en):,}")

    base = json.loads((ROOT / "ml/models/orot_v2_deploy.json").read_text(encoding="utf-8"))
    en_logp = build_refined_en_vocab(base["en_word_logp"], en, max_words=75000)
    ko_logp, s_uni, s_bi, s_tri = build_two_tier_ko_vocab_and_syll(std, col, noise, en_logp, max_words=180000)
    with ProcessPoolExecutor(3) as ex:
        # 표준문과 구어체의 무게를 맞춘다. 웹은 교정된 글이 많아 표준 쪽을 채우므로, 그때는 구어체를 두 번 센다
        ko_keys = std + (casual and [slip(s, rng, a.slip) for s in casual] or std) + (col if a.corpus == "raw" else [slip(s, rng, a.slip) for s in typed])
        lms = {"KO": key_lm(ko_keys, sp.ko_view, ex), "EN": key_lm(en, en_view_pure if a.corpus == "clean" else sp.en_view, ex)}
    log("KEY5 완료")
    en_logp = with_loans(en_logp, en, col)

    en_logp |= next_words(en) | word_endings(en)

    d = {"syll_uni": s_uni, "syll_bi": s_bi, "syll_tri": s_tri, "ko_word_logp": ko_logp, "en_word_logp": en_logp,
         "ko_suffixes": base["ko_suffixes"], "choseong_slang": base["choseong_slang"]}
    eng = ProtoV6Pure3(lms, d)
    synth = generate_synthetic_pure3_syll(std + col[:80000], ko_logp, max_trans=1300, max_shift=900)
    splits = ROOT / "ml/data/splits"
    eng.train_and_fit_proto(splits / "train.jsonl", splits / "dev.jsonl", norm_train, norm_dev, synth,
                            max_train_typos=a.typos)
    eng.tau_typo = 0.650  # v6.5와 같은 문턱에서 비교
    mb, nk, ne = write_orot_refined(ROOT / a.out, eng, lms, ko_logp | ko_pairs(std + col, d["ko_suffixes"]), en_logp, s_uni, s_bi, s_tri,
                                    d["ko_suffixes"], d["choseong_slang"], 4, 0.0, a.version)
    log(f"{a.out} {mb:.2f}MB w={[round(x, 2) for x in eng.w]}")


if __name__ == "__main__":
    main()
