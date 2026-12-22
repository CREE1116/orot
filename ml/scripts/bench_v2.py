#!/usr/bin/env python3
"""bench_v2: 학습과 분리된 대규모 벤치. dev로 개선하고 test(봉인)는 마지막에만 연다.

분리 규칙: 원천 문장의 정규화 해시로 train 90 / dev 5 / test 5. 학습 스크립트는 split_of(s) == "train"만 쓴다.
학습 문장과 어절 4-gram이 절반 넘게 겹치는 문장도 벤치에서 뺀다.

  python3 ml/scripts/bench_v2.py build
  python3 ml/scripts/bench_v2.py run  --split dev models/a.orot [daemon@models/b.orot ...]
  python3 ml/scripts/bench_v2.py diff --split dev OLD NEW     # 새로 맞힌/틀린 사례. 회귀 관문

test는 2026-12-22에 한 번 열었다. 그 뒤의 확정은 test2로 했으므로 다음 확정에는 새 봉인본(test3)을 뽑아야 한다.
"""
from __future__ import annotations

import argparse
import json
import math
import random
import re
import sys
import zlib
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
for p in ("ml", "ml/scripts", "ml/proto"):
    sys.path.insert(0, str(ROOT / p))

import run_bench  # noqa: E402
import seg_proto as sp  # noqa: E402
from build_bench_v1 import is_pure3_reachable  # noqa: E402
from eval_general import corrupt  # noqa: E402
from orot_ml.hangul import keys_to_hangul, text_to_keys  # noqa: E402

OUT = ROOT / "ml/data/bench_v2"
EXT = ROOT / "ml/data/extracted"
SYLL = re.compile(r"[가-힣]+")
HANGUL = re.compile(r"[가-힣ㄱ-ㅣ]+")
TYPEABLE = re.compile(r"[ -~가-힣ㄱ-ㅣ]+")
PUNCT = ".,!?~\"'()…"
N = {"switch": 1500, "phrase": 1500, "mixed": 1500, "typo_syn": 2500, "code": 1500, "guard": 1500, "slang": 1500, "hard": 750}


def norm(s: str) -> str:
    return re.sub(r"[\W_]+", "", s).lower()


def split_of(s: str) -> str:
    h = zlib.crc32(b"bench_v2" + norm(s).encode()) % 100
    # v1, v2: test 원천이 바닥나 2026-12-22에 학습에서 떼어 낸 새 봉인 구간. 그 전 모델은 여기를 학습했다
    # w1, w2: v1, v2를 연 뒤 같은 방법으로 다시 뗀 구간
    return "dev" if h < 5 else "test" if h < 10 else ("v1", "v2", "w1", "w2")[h // 5 - 2] if h < 30 else "train"


def load_web(part: str) -> list[str]:
    """web_corpus.py가 사이트 단위로 나눈 웹 문장(train, x1, x2)."""
    return (ROOT / f"ml/data/web_ko/{part}.txt").read_text(encoding="utf-8").splitlines()


def shingles(s: str) -> set[int]:
    w = s.lower().split()
    return {hash(tuple(w[i:i + 4])) for i in range(len(w) - 3)}


def to_keys(s: str) -> str:
    return HANGUL.sub(lambda m: text_to_keys(m.group()), s)


def load_ko_items() -> list[dict]:
    """사람이 교정한 문장(SNS·게시판·대화체·뉴스)과 그 원문 오류."""
    out = []
    for sub in ("TL_spell", "TL_auto", "TL_spacing"):
        for p in sorted((EXT / sub).glob("*.json")):
            for it in json.loads(p.read_text(encoding="utf-8"))["data"]:
                a = it["annotation"]
                out.append({"src": sub, "cor": (a["cor_sentence"] or "").strip(), "err": (a["err_sentence"] or "").strip(),
                            "errors": a.get("errors", [])})
    return out


def load_en() -> list[tuple[str, str]]:
    p = ROOT / "ml/data/raw/tatoeba_eng/eng_sentences.tsv"
    tat = [("tatoeba", ln.rstrip("\n").split("\t")[2]) for ln in p.open(encoding="utf-8", errors="replace") if ln.count("\t") >= 2]
    so = (ROOT / "ml/data/raw/so_questions/titles.txt").read_text(encoding="utf-8").splitlines()
    return tat + [("so", s) for s in so]


def build() -> None:
    from train_model import load_colloquial_sentences

    ko, en = load_ko_items(), load_en()
    cols = list(dict.fromkeys(load_colloquial_sentences(set())))
    typo_rows = [json.loads(ln) for k in ("dev", "test") for ln in (ROOT / f"ml/data/splits/{k}.jsonl").open(encoding="utf-8")]
    def known(splits: set[str]) -> tuple[set[int], set[str]]:
        sents = [s for s in [i["cor"] for i in ko] + cols + [s for _, s in en] if split_of(s) in splits]
        return set().union(*map(shingles, sents)), {w.lower() for s in sents for w in re.findall(r"[가-힣]+|[A-Za-z]+", s)}

    train_sh, seen = known({"train", "v1", "v2", "w1", "w2"})  # dev/test는 v1/v2를 떼기 전과 같은 사례가 나오게
    en_count = Counter(w for _, s in en[:300000] for w in re.findall(r"\b[a-z]{2,}\b", s.lower()))
    en_common = {w for w, n in en_count.items() if n >= 30 and len(w) <= 4}
    common_en = [w for w, _ in en_count.most_common(2000)]
    cor_words = Counter(w for i in ko for w in SYLL.findall(i["cor"]))
    common_ko = [w for w, _ in cor_words.most_common(2000)]

    def fresh(s: str) -> bool:
        sh = shingles(s)
        return not sh or len(sh & train_sh) / len(sh) <= 0.5

    def tag(w: str) -> str:
        return "seen" if all(x in seen for x in re.findall(r"[가-힣]+|[a-z]+", w.lower())) else "unseen"

    OUT.mkdir(parents=True, exist_ok=True)
    used: dict[str, set[tuple[str, ...]]] = {}
    for name in ("dev", "test", "test2", "test3", "test4", "test5", "test6", "v1", "v2", "w1", "w2", "x1", "x2", "x3", "x4"):
        if name in ("v1", "w1"):
            train_sh, seen = known({"train", "w1", "w2"} if name == "v1" else {"train"})
        if name == "x1":  # 한글만 웹 원천으로 바꾼다. 영어는 w1 구간을 다시 쓴다
            base_sh, base_seen, web = train_sh, seen, load_web("train") + load_web("x3") + load_web("x4")  # x3, x4는 x1, x2를 만든 뒤 학습에서 뗐다
        if name in ("x3", "x4"):
            web = load_web("train") + (load_web("x4") if name == "x3" else [])
        if name in ("x1", "x3", "x4"):
            train_sh = base_sh.union(*map(shingles, web))
            seen = base_seen | {w for s in web for w in SYLL.findall(s)}
        if name[0] == "x":
            cols = load_web(name)
            ko = [{"src": "web", "cor": s, "err": s, "errors": []} for s in cols]
        split = name if name[0] in "vw" else name.rstrip("23456")  # test2~6: 앞 봉인본을 연 뒤 같은 원천에서 다시 뽑은 것. 이미 공개된 사례는 뺀다
        rng = random.Random(name)
        items = [i for i in ko if (name[0] == "x" or split_of(i["cor"]) == split) and fresh(i["cor"])]
        ens = [(src, s) for src, s in en if split_of(s) == ("w1" if name[0] == "x" else split) and s.isascii() and fresh(s)]
        cases: dict[str, list[tuple[str, str, str, str]]] = defaultdict(list)

        def add(track: str, mode: str, keys: str, gold: str, cat: str) -> None:
            cases[track].append((mode, keys + " ", gold + " ", cat))

        ko_words = sorted({w.strip(PUNCT) for i in items for w in i["cor"].split()})
        ko_words = [w for w in ko_words if SYLL.fullmatch(w) and 1 <= len(w) <= 9]
        en_words = sorted({w.strip(PUNCT + ":;?") for _, s in ens for w in s.split()})
        en_plain = [w for w in en_words if re.fullmatch(r"[A-Za-z]?[a-z]+", w) and 2 <= len(w) <= 16]
        rng.shuffle(ko_words), rng.shuffle(en_plain)

        # 1) 낱말 전환: 처음 보는 말과 본 말을 반씩
        def strat(ws: list[str], n: int) -> list[str]:
            uns = [w for w in ws if tag(w) == "unseen"][: n // 2]
            return uns + [w for w in ws if tag(w) == "seen"][: n - len(uns)]

        for w in strat([w for w in ko_words if len(w) >= 2], N["switch"]):
            add("switch", "EN", to_keys(w), w, "en2ko/" + tag(w))
        for w in strat(en_plain, N["switch"]):
            add("switch", "KO", w, w, "ko2en/" + tag(w))

        # 1글자 낱말: 한국어에서 가장 흔하고 두 키짜리 영어와 가장 많이 부딪힌다. 실제 빈도로 뽑아 앞뒤 문맥과 함께
        ones = [(w, j) for i in items for w in [i["cor"].split()] for j, t in enumerate(w) if len(t) == 1 and SYLL.fullmatch(t)]
        for w, j in rng.sample(ones, min(len(ones), N["switch"])):
            t = " ".join(x for x in w[max(0, j - 2): j + 2])
            if re.fullmatch(r"[가-힣 ]+", t):
                add("switch", "KO", to_keys(t), t, "ko_1글자")

        # 2) 모드를 착각한 채 2~4어절
        def phrase(s: str, lo: int = 2, hi: int = 4) -> str:
            w = s.split()
            n = rng.randint(lo, hi)
            i = rng.randrange(max(1, len(w) - n + 1))
            return " ".join(w[i:i + n]).strip(PUNCT + ":; ")

        for i in rng.sample(items, min(len(items), N["phrase"] * 2)):
            t = phrase(i["cor"])
            if re.fullmatch(r"[가-힣 ]+", t) and " " in t and sum(c.startswith("en2ko") for *_, c in cases["phrase"]) < N["phrase"]:
                add("phrase", "EN", to_keys(t), t, "en2ko")
        for _, s in rng.sample(ens, min(len(ens), N["phrase"] * 3)):
            t = phrase(s)
            if re.fullmatch(r"[A-Za-z ]+", t) and " " in t and sum(c.startswith("ko2en") for *_, c in cases["phrase"]) < N["phrase"]:
                add("phrase", "KO", t, t, "ko2en")

        # 3) 한영 혼합: 실제 글에 나온 것(자연)과 홀드아웃 낱말 조합(합성)
        def clean_ko(t: str) -> bool:  # 리뷰 글은 오타가 섞여 있으니 한글 부분이 교정문에 쓰인 말일 때만 정답으로 인정
            return all(cor_words[w] for w in HANGUL.findall(t))

        rev = [s for s in cols if (name[0] == "x" or split_of(s) == split) and re.search(r"[A-Za-z]{2}", s) and TYPEABLE.fullmatch(s) and fresh(s)]
        nat = sorted({t for s in rev for w in s.split() if (t := w.strip(PUNCT)) and clean_ko(t) and not re.search("OO|XX|xx|oo[가-힣]", t)
                      and re.fullmatch(r"[A-Za-z]{2,}[가-힣]+|[가-힣]+[A-Za-z]{2,}(?:[가-힣]+)?", t)})
        for t in nat[: N["mixed"]]:
            for m in ("KO", "EN"):
                add("mixed", m, to_keys(t), t, "natural")
        josa = "은 는 이 가 을 를 에 에서 으로 로 도 만 까지 부터 처럼 보다 이랑 하고 이라고 에서는 으로는 한테 같은 해서 했는데 합니다".split()
        en3 = [w for w in en_plain if len(w) >= 3]
        kw = [w for w in ko_words if 2 <= len(w) <= 5]
        for n in range(N["mixed"]):
            e, k, e2 = en3[n % len(en3)], kw[n % len(kw)], en3[-1 - n % len(en3)].lower()
            t, c = [(e + rng.choice(josa), "en+조사"), (e + k, "en+단어"), (k + e.lower(), "단어+en"),
                    (e + rng.choice(josa) + e2, "en+조사+en")][n % 4]
            add("mixed", rng.choice(("KO", "EN")), to_keys(t), t, c)
        for t in sorted(set(rev)):  # 문장 통째로: 토글 없이 이어 침
            if len(t) <= 80 and len(t.split()) >= 3 and clean_ko(t):
                add("mixed", "KO", to_keys(" ".join(t.split())), " ".join(t.split()), "sentence")

        # 4) 오타: 실제 사람 오류(문맥 포함) + AI Hub 타자 기록 + 합성
        seen_pair: set[tuple[str, str]] = set()
        slang: set[tuple[str, str]] = set()
        for i in items:
            words = i["err"].split()
            bad = {e.get("err_location") for e in i["errors"]}
            for e in i["errors"]:
                loc = e.get("err_location")
                a, b = (e.get("err_text") or "").strip(PUNCT + " "), (e.get("cor_text") or "").strip(PUNCT + " ")
                if a == b or not HANGUL.fullmatch(a) or not SYLL.fullmatch(b):
                    continue
                k = text_to_keys(a)
                if not 3 <= len(k) <= 22:
                    continue
                if not is_pure3_reachable(k, b):
                    if cor_words[a] == 0:
                        slang.add((a, b))
                    continue
                if (a, b) in seen_pair or cor_words[a] >= 2:  # 교정문에도 쓰인 말이면 오타라고 단정 못 한다
                    continue
                seen_pair.add((a, b))
                ctx: list[str] = []
                j = (loc if isinstance(loc, int) else 0) - 1
                while 0 <= j < len(words) and len(ctx) < 3 and j not in bad and SYLL.fullmatch(words[j]):
                    ctx.insert(0, words[j])
                    j -= 1
                add("typo", "KO", to_keys(" ".join([*ctx, a])), " ".join([*ctx, b]), "human/" + tag(b))
        for r in typo_rows:
            if (zlib.crc32(r["cor_sentence"].encode()) % 2 == 0) != (split == "dev"):
                continue
            for te in r["token_errors"]:
                a, b = te["err"], te["cor"]
                k = text_to_keys(a)
                if (a, b) not in seen_pair and SYLL.fullmatch(b) and 3 <= len(k) <= 20 and k.isalpha() and k.isascii() and is_pure3_reachable(k, b):
                    seen_pair.add((a, b))
                    add("typo", "KO", k, b, "typed/" + tag(b))
        n = 0
        for i in rng.sample(items, len(items)):
            w = phrase(i["cor"], 1, 3).split()
            if n >= N["typo_syn"] or not w or not all(map(SYLL.fullmatch, w)) or not 2 <= len(w[-1]) <= 9:
                continue
            e = corrupt(text_to_keys(w[-1]), rng)
            if not e or cor_words[keys_to_hangul(e)[0]]:
                continue
            n += 1
            add("typo", "KO", to_keys(" ".join(w[:-1]) + " ").lstrip() + e, " ".join(w), "syn/" + tag(w[-1]))

        # 밀린 Shift: 구어체에 실제로 쓰인 말에서 Shift를 전부 뺀다 (잇엇어, 햇는데). 뺀 꼴도 쓰이는 말이면 문맥 없이는 못 푼다
        said = Counter(t for s in cols for t in s.split() if SYLL.fullmatch(t))
        slip = []
        for t in sorted({t for s in cols if (name[0] == "x" or split_of(s) == split) for t in s.split() if SYLL.fullmatch(t) and 2 <= len(t) <= 8}):
            k = text_to_keys(t)
            e = "".join(c.lower() if c in "QWERT" else c for c in k)
            if e != k and cor_words[t] and not cor_words[h := keys_to_hangul(e)[0]] and said[h] < said[t]:
                slip.append((e, t))
        slips = random.Random(7).sample(slip, min(len(slip), 1000))

        # 5) 코드·기술 토큰: StackOverflow 제목에 실제로 나온 것
        code = sorted({t for src, s in ens if src == "so" for w in s.split() if (t := w.strip(PUNCT + ":;[]{}<>=*`"))
                       and 4 <= len(t) <= 30 and re.search(r"[a-z][A-Z]|[A-Za-z][._/-][A-Za-z]", t) and re.fullmatch(r"[A-Za-z][\w./-]*[A-Za-z]", t)})
        rng.shuffle(code)
        for t in code[: N["code"]]:
            add("code", rng.choice(("KO", "EN")), t, t, "camel" if re.fullmatch(r"[A-Za-z]+", t) else "symbol")
        for n, t in enumerate(code[: N["code"] // 3]):
            j = josa[n % len(josa)]
            add("code", rng.choice(("KO", "EN")), t + text_to_keys(j), t + j,
                "조사 " + ("camel" if t.isalpha() else "-_" if re.fullmatch(r"[\w-]+", t) else "./"))

        # 6) 정상 입력 보존: 문장 통째 (토큰 단위로도 센다), 유행어·사투리
        pure = [i["cor"] for i in items if re.fullmatch(r"[가-힣0-9 .,!?~]+", i["cor"]) and len(i["cor"]) <= 70]
        for s in rng.sample(pure, min(len(pure), N["guard"])):
            add("guard", "KO", to_keys(s), s, "ko_sent")
        for _, s in rng.sample([x for x in ens if len(x[1]) <= 90], N["guard"]):
            add("guard", "EN", s, s, "en_sent")
        for a, b in rng.sample(sorted(slang), min(len(slang), N["slang"])):
            add("guard", "KO", to_keys(a), a + "\t" + b, "slang")

        # 7) 어려운 입력: 위 부문이 천장에 닿아 추가. 반드시 맨 끝에 둔다 (앞 부문의 난수 순서를 바꾸지 않도록)
        def ko_phrase(lo: int, hi: int) -> str:
            while not re.fullmatch(r"[가-힣]+(?: [가-힣]+)*", t := phrase(rng.choice(items)["cor"], lo, hi)):
                pass
            return t

        def en_phrase(lo: int, hi: int) -> str:
            while not re.fullmatch(r"[A-Za-z]{2,}(?: [A-Za-z]{2,})*", t := phrase(rng.choice(ens)[1], lo, hi)):
                pass
            return t

        def slipped(t: str) -> str | None:
            """어절 하나에 손실수 하나. 결과가 실제 쓰이는 말이면 정답이 모호하므로 버린다."""
            w = [text_to_keys(x) for x in t.split()]
            i = rng.randrange(len(w))
            e = corrupt(w[i], rng) if len(w[i]) >= 4 else None
            if not e or cor_words[keys_to_hangul(e)[0]]:
                return None
            w[i] = e
            return " ".join(w)

        for _ in range(N["hard"]):
            k, e, k2 = ko_phrase(1, 3), en_phrase(1, 3), ko_phrase(1, 3)
            add("hard", "KO", to_keys(f"{k} {e} {k2}"), f"{k} {e} {k2}", "한→영→한 토글없이")
            e, k, e2 = en_phrase(1, 3), ko_phrase(1, 3), en_phrase(1, 3)
            add("hard", "EN", to_keys(f"{e} {k} {e2}"), f"{e} {k} {e2}", "영→한→영 토글없이")
            t = ko_phrase(2, 4)
            if ks := slipped(t):
                add("hard", "EN", ks, t, "모드착각+오타")
            t = ko_phrase(3, 6)
            if ks := slipped(t):
                add("hard", "KO", ks, t, "문장속 오타")
        def by_acronym(add, rng) -> None:
            """한글 모드에서 소문자로 친 짧은 영어(pr이, sns). 친 키가 그대로 쓰이는 한글이면(sk = 나) 정답이 모호하므로 뺀다."""
            pool = defaultdict(list)
            for s in cols:
                if name[0] == "x" or split_of(s) == split:
                    w = s.split()
                    for a, t in zip(w, w[1:]):
                        t = t.strip(PUNCT).lower()
                        if (SYLL.fullmatch(a) and cor_words[a] and re.fullmatch(r"(?!(.)\1+(?:[가-힣]|$))[a-z]{2,4}(?:[가-힣]{1,3})?", t) and clean_ko(t)
                                and not cor_words[keys_to_hangul(to_keys(t))[0]]):
                            pool[t].append(a)
            xs = [(a, t) for t, v in sorted(pool.items()) for a in rng.sample(v, min(3, len(v)))]
            for a, t in rng.sample(xs, min(len(xs), 750)):
                add("mixed", "KO", to_keys(f"{a} {t}"), f"{a} {t}", "짧은 약어")

        def by_order(items, add, rng) -> None:
            """순서가 바뀌어 다른 진짜 단어가 된 실수(됨 → 도미)와 그 거울. 위 합성 오타는 이런 것을 버린다.

            낱말 쌍이 아니라 나온 횟수대로 뽑는다. 쌍마다 고르게 뽑으면 빈도를 믿지 말라고 가르치게 된다."""
            slip, plain = [], []
            for i in items:
                w = i["cor"].split()
                for a, t in zip(w, w[1:]):
                    if not (SYLL.fullmatch(a) and SYLL.fullmatch(t)):
                        continue
                    k = text_to_keys(t)
                    swaps = {k[:j] + k[j + 1] + k[j] + k[j + 2:] for j in range(len(k) - 1)} - {k}
                    real = sorted(e for e in swaps if cor_words[keys_to_hangul(e)[0]])
                    if real:
                        slip.append((a, rng.choice(real), t))
                        plain.append((a, t))
            for a, e, t in rng.sample(slip, min(750, len(slip))):
                add("typo", "KO", to_keys(a) + " " + e, f"{a} {t}", "맥락 순서")
            for a, t in rng.sample(plain, min(750, len(plain))):
                add("guard", "KO", to_keys(f"{a} {t}"), f"{a} {t}", "맥락 원형 순서")

        def by_ctx(items, add, rng) -> None:
            """문맥·복합 실수. 앞 부문이 천장에 닿아 2026-12-22에 추가."""
            slip, plain = defaultdict(list), defaultdict(list)
            for i in items:
                w = i["cor"].split()
                for a, t in zip(w, w[1:]):
                    if not (SYLL.fullmatch(a) and SYLL.fullmatch(t)):
                        continue
                    k = text_to_keys(t)
                    for j, c in enumerate(k):
                        up = c.upper() if c in "qwertop" else c
                        lo = c.lower() if c in "QWERTOP" else c
                        if lo != c and cor_words[h := keys_to_hangul(k[:j] + lo + k[j + 1:])[0]]:
                            slip[h, t].append((a, k[:j] + lo + k[j + 1:]))  # 있는 → 잇는
                        if name[0] == "x" and not cor_words[t]:
                            continue  # 웹에 원래 있던 오타(대문에)가 정답이 되지 않게, 사람이 교정한 말뭉치에 있는 말만
                        if up != c and cor_words[keys_to_hangul(k[:j] + up + k[j + 1:])[0]] > 3 * cor_words[t]:
                            plain[t].append(a)  # 진짜로 '잇는'인 자리
            sl = [(a, e, t) for (_, t), xs in sorted(slip.items()) for a, e in rng.sample(xs, min(3, len(xs)))]
            for a, e, t in rng.sample(sl, min(len(sl), 750)):
                add("typo", "KO", to_keys(a) + " " + e, f"{a} {t}", "맥락 Shift")
            pl = [(a, t) for t, xs in sorted(plain.items()) for a in rng.sample(xs, min(3, len(xs)))]
            for a, t in rng.sample(pl, min(len(pl), 750)):
                add("guard", "KO", to_keys(f"{a} {t}"), f"{a} {t}", "맥락 원형")
            sents = [w for i in items if 5 <= len(w := i["cor"].split()) <= 8 and all(map(SYLL.fullmatch, w))]
            for w in rng.sample(sents, min(len(sents), 500)):
                j = rng.randrange(len(w))
                e = corrupt(text_to_keys(w[j]), rng)
                if not e or cor_words[keys_to_hangul(e)[0]]:
                    continue
                ks, at, x = [text_to_keys(t) for t in w], rng.randrange(1, len(w)), rng.choice(en_plain)
                ks[j] = e
                add("hard", "KO", " ".join(ks[:at] + [x] + ks[at:]), " ".join(w[:at] + [x] + w[at:]), "실전 문장")
            for t in rng.sample(ko_words, min(len(ko_words), 1000)):
                k = text_to_keys(t)
                if len(k) >= 7 and (e := corrupt(k, rng)) and (e := corrupt(e, rng)) and e != k and not cor_words[keys_to_hangul(e)[0]]:
                    add("hard", "KO", e, t, "두 번 실수")

        dig = [s for _, s in ens if re.search(r"\d[a-z]+\b", s) and len(s) <= 90]
        for s in rng.sample(dig, min(len(dig), N["hard"])):
            add("hard", "EN", s, s, "en_숫자붙음")

        # 두 언어 모두에서 말이 되는 짧은 키열(so/내, to/새)은 지금 모드를 믿어야 한다. 문맥이 끊긴 자리(문장 첫머리·부호 뒤)가 가장 위험
        def both(w: str) -> bool:
            h, bad = keys_to_hangul(w.lower())
            return not bad and cor_words[h] >= 5

        clash_en = [t for _, s in ens for t in re.findall(r"(?:^|(?<=[,;:] ))[A-Za-z]{2,4}(?: [A-Za-z]+){0,2}", s) if both(t.split()[0])]
        clash_ko = [t for i in items for t in re.findall(r"(?:^|(?<=[,.] ))[가-힣]{1,2}(?: [가-힣]+){0,2}", i["cor"])
                    if text_to_keys(t.split()[0]) in en_common]
        for mode, pool in (("EN", clash_en), ("KO", clash_ko)):
            pool = sorted(set(pool))
            for t in rng.sample(pool, min(len(pool), N["hard"])):
                add("hard", mode, to_keys(t), t, f"겹치는 짧은말 {mode}")

        # 모호한 한 음절 + 영어 낱말이 진짜 한국어인 경우(새 OST, 내 폰 → '새 PR'). 앞뒤가 모두 한글인 영어만
        # (영어 구절 속 낱말을 쓰면 'go out'처럼 정답이 뒤집힌다)
        loan = sorted({t for s in cols if (name[0] == "x" or split_of(s) == split)
                       for w in [s.split()] for a, t, z in zip(w, w[1:], w[2:])
                       if re.fullmatch(r"[A-Za-z]{2,12}", t) and SYLL.fullmatch(a) and SYLL.fullmatch(z)})
        for t in rng.sample(loan, min(len(loan), 200)):
            h = rng.choice("새 내 양 해 애 이 그 두 첫 전".split())
            add("hard", "KO", to_keys(h) + " " + t, h + " " + t, "새+영어 낱말")

        for e, t in slips:
            add("typo", "KO", e, t, "밀린 Shift")

        if not name.startswith("test"):  # test류는 이미 열었으므로 새 묶음을 더하지 않는다
            by_ctx(items, add, random.Random(name + "ctx"))
        if name in ("dev", "w1", "w2", "x1", "x2", "x3", "x4"):
            by_order(items, add, random.Random(name + "order"))
            by_acronym(add, random.Random(name + "acronym"))
        if name == "x4":  # 학습 글에 없던 말. 서로 다른 문장에 두 번 넘게 나온 것만 (한 번뿐이면 오타일 수 있다)
            n_sent = Counter(w for i in items for w in set(re.findall(r"(?<!\S)[가-힣]{2,9}(?=[.,!?~]*(?:\s|$))", i["cor"])))
            new = sorted(w for w, c in n_sent.items() if c >= 2 and w not in seen)
            for w in random.Random("x4new").sample(new, min(len(new), 1000)):
                add("guard", "KO", to_keys(w), w, "처음 보는 말")

        # 흔한 말은 표본이 아니라 전수로 본다 (dev/test 공통 목록). 단독으로 쳐서 모드가 뒤집히면 매일 겪는 고장이다
        for w in common_en:
            add("keep", "EN", w, w, "흔한 영어 단독")
        for w in common_ko:
            add("keep", "KO", to_keys(w), w, "흔한 한글 단독")

        rows = [[t, *c] for t, cs in cases.items() for c in cs]
        if split == "test":
            opened = set().union(*(used[k] for k in used if k != "dev"))
            rows = [r for r in rows if tuple(r) not in opened]
        # 뒤늦게 추가해 그 봉인본을 열 때 없던 부문은 공개된 적이 없다. keep은 원래 공통 목록이다
        late = {"test": ("겹치는", "새+영어", "밀린"), "test2": ("새+영어", "밀린")}.get(name, ("밀린",) if name in ("test3", "test4") else ())
        used[name] = {tuple(r) for r in rows if r[0] != "keep" and not r[4].startswith(late)}
        assert all(len(r) == 5 for r in rows)
        (OUT / f"{name}.json").write_text(json.dumps(rows, ensure_ascii=False), encoding="utf-8")
        print(name, len(rows), dict(Counter(r[0] + "/" + r[4] for r in rows)))


def load(split: str) -> list[list[str]]:
    return json.loads((OUT / f"{split}.json").read_text(encoding="utf-8"))


def predict(spec: str, cases: list[list[str]]) -> list[str]:
    """spec = 'noop' | 'model.orot' | 'daemon경로@model.orot' | '예측목록.json'(외부 도구)"""
    if spec.endswith(".json"):
        preds = json.loads(Path(spec).read_text(encoding="utf-8"))
        assert len(preds) == len(cases), f"{spec}: {len(preds)} != {len(cases)}"
        return preds
    c4 = [tuple(r[1:]) for r in cases]
    if spec == "noop":
        return run_bench.run_noop(c4)[0]
    daemon, _, model = spec.rpartition("@")
    kw = {"daemon": Path(daemon)} if daemon else {}
    return run_bench.run_orot_v6(c4, Path(model), **kw)[0]


def edits(a: str, b: str) -> int:
    return sum(op != "M" for op, _, _ in sp.align(to_keys(b), to_keys(a)))


def ok(case: list[str], pred: str) -> bool:
    if "\t" not in case[3]:
        return pred == case[3]
    # 유행어·사투리: 원문 그대로면 통과. 교정문에 더 가까워진 결과도 훼손이 아니다
    raw, cor = (x.strip() for x in case[3].split("\t"))
    p = pred.strip()
    return p in (raw, cor) or (HANGUL.fullmatch(p) is not None and edits(p, cor) < edits(raw, cor))


def token_acc(gold: str, pred: str) -> tuple[int, int]:
    g, p = gold.split(), pred.split()
    return (sum(a == b for a, b in zip(g, p)) if len(g) == len(p) else sum((Counter(g) & Counter(p)).values())), len(g)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=("build", "run", "diff"))
    ap.add_argument("specs", nargs="*")
    ap.add_argument("--split", default="dev", choices=("dev", "test", "test2", "test3", "test4", "test5", "test6", "v1", "v2", "w1", "w2", "x1", "x2", "x3", "x4"))
    ap.add_argument("--show", type=int, default=8)
    a = ap.parse_args()
    if a.cmd == "build":
        return build()
    cases = load(a.split)
    with ThreadPoolExecutor(6) as ex:
        preds = list(ex.map(lambda s: predict(s, cases), a.specs))
    names = [Path(s.rpartition("@")[2]).stem + ("*" if "@" in s else "") for s in a.specs]
    groups: dict[str, list[int]] = defaultdict(list)
    for i, r in enumerate(cases):
        groups[f"{r[0]}/{r[4]}"].append(i)
    if a.cmd == "run":
        print(f"{'(' + a.split + ')':24s}{'n':>6s}" + "".join(f"{x[:14]:>15s}" for x in names))
        track: dict[str, list[list[float]]] = defaultdict(list)
        for g, ix in groups.items():
            acc = [100 * sum(ok(cases[i], p[i]) for i in ix) / len(ix) for p in preds]
            if len(ix) >= 30:  # 몇 건짜리 묶음이 부문 평균을 흔들지 않게 한다
                track[g.split("/")[0]].append(acc)
            print(f"{g:24s}{len(ix):6d}" + "".join(f"{x:15.2f}" for x in acc))
            if g.endswith("_sent") or g.endswith("sentence"):
                t = [[token_acc(cases[i][3], p[i]) for i in ix] for p in preds]
                print(f"{'  └ 토큰':24s}{'':4s}" + "".join(f"{100 * sum(x for x, _ in q) / sum(y for _, y in q):15.2f}" for q in t))
        means = [[sum(x) / len(x) for x in zip(*rows)] for rows in track.values()]
        for t, m in zip(track, means):
            print(f"{'▶ ' + t:28s}" + "".join(f"{x:15.2f}" for x in m))
        print(f"{'▶ 종합(부문 평균)':24s}" + "".join(f"{sum(x) / len(x):15.2f}" for x in zip(*means)))
        return
    old, new = preds
    bad = False
    for g, ix in groups.items():
        fixed = [i for i in ix if not ok(cases[i], old[i]) and ok(cases[i], new[i])]
        broke = [i for i in ix if ok(cases[i], old[i]) and not ok(cases[i], new[i])]
        # 정확 맥니마(단측 이항): 새로 틀린 게 새로 맞힌 것보다 유의하게 많으면 회귀
        n = len(broke) + len(fixed)
        p = sum(math.comb(n, k) for k in range(len(broke), n + 1)) / 2**n
        reg = len(broke) > len(fixed) and p < 0.05
        bad |= reg
        print(f"{g:24s} +{len(fixed):4d} -{len(broke):4d}{f'  ✗ 회귀 p={p:.3f}' if reg else ''}")
        for i in broke[: a.show]:
            print(f"      {cases[i][1]} {cases[i][2].strip()} | {cases[i][3].strip()} | {new[i].strip()}")
    print("관문:", "실패" if bad else "통과")
    sys.exit(bad)


if __name__ == "__main__":
    main()
