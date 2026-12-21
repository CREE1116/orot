#!/usr/bin/env python3
"""문제 A 시제품: 키 시퀀스(공백 포함)를 한/영 구간으로 나누는 Viterbi.

- 팩마다 자기 단일 언어 문장만으로 키 문자 n-gram(Witten-Bell)을 센다.
  남의 언어 토큰은 `#`(⟨X⟩) 하나로 바꿔 센다 → 한영 혼합 데이터 없이 경계 지식을 배운다.
- 디코딩: 각 키에 KO/EN 라벨을 붙인다. 각 팩은 자기 라벨 키만 보고, 그 사이 남의 구간은 `#` 하나로 본다.
  점수 = Σ_팩 log P_팩(자기 시점의 시퀀스). 공백은 다른 키와 똑같은 기호다.

사용: python3 ml/proto/seg_proto.py [--n 100000]
"""
from __future__ import annotations

import argparse
import json
import math
import pickle
import random
import re
import sys
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))
sys.path.insert(0, str(ROOT / "ml/scripts"))

from orot_ml.hangul import ADJACENT_KEYS, SHIFT_PAIRS, keys_to_hangul, text_to_keys  # noqa: E402
from train_model import load_colloquial_sentences  # noqa: E402

ORDER = 5
FOREIGN = "#"
RUN_RE = re.compile(r"[가-힣ㄱ-ㅣ]+|[A-Za-z]+|[^\sA-Za-z가-힣ㄱ-ㅣ]+")
KO_SHIFT = set("QWERTOP")


def ko_view(sentence: str) -> str:
    """한국어 팩 시점: 한글은 두벌식 키, 라틴 토큰은 #, 숫자·문장부호는 버림."""
    out = []
    for tok in sentence.split():
        parts = []
        for run in RUN_RE.findall(tok):
            if re.match(r"[가-힣ㄱ-ㅣ]", run):
                parts.append(text_to_keys(run))
            elif run[0].isascii() and run[0].isalpha():
                if not parts or parts[-1] != FOREIGN:
                    parts.append(FOREIGN)
        if parts:
            out.append("".join(parts))
    return " ".join(out)


def en_view(sentence: str) -> str:
    """영어 팩 시점: 라틴은 소문자, 비라틴 글자 토큰은 #, 숫자·문장부호는 버림."""
    out = []
    for tok in sentence.split():
        parts = []
        for run in RUN_RE.findall(tok):
            if run[0].isascii() and run[0].isalpha():
                parts.append(run.lower())
            elif run[0].isalpha():
                if not parts or parts[-1] != FOREIGN:
                    parts.append(FOREIGN)
        if parts:
            out.append("".join(parts))
    return " ".join(out)


def inject_foreign(view: str, rate: float, rng: random.Random) -> str:
    """팩 안에서만 하는 증강: 단어 일부를 ⟨X⟩로 바꿔 '단어 자리엔 외래 토큰도 올 수 있다'를 배운다.
    어느 언어가 오는지는 모르므로 언어 쌍에 묶이지 않는다."""
    if rate <= 0:
        return view
    return " ".join(FOREIGN if rng.random() < rate else w for w in view.split(" "))


class WBLM:
    """보간 Witten-Bell 문자 n-gram. 문맥은 '^'로 채운다."""

    def __init__(self, order: int | None = None):
        self.order = order or ORDER
        self.counts: dict[str, Counter] = defaultdict(Counter)
        self.vocab: set[str] = set()

    def add(self, seq: str) -> None:
        s = "^" * (self.order - 1) + seq + "$"
        for i in range(self.order - 1, len(s)):
            c = s[i]
            self.vocab.add(c)
            for k in range(self.order):
                self.counts[s[i - k:i]][c] += 1

    def finish(self) -> None:
        self.tot = {h: sum(c.values()) for h, c in self.counts.items()}
        self.types = {h: len(c) for h, c in self.counts.items()}
        self.V = len(self.vocab) + 1

    def logp(self, c: str, h: str) -> float:
        h = h[-(self.order - 1):] if self.order > 1 else ""
        p = 1.0 / self.V
        for k in range(0, len(h) + 1):
            ctx = h[len(h) - k:]
            n = self.tot.get(ctx)
            if not n:
                break
            t = self.types[ctx]
            p = (self.counts[ctx][c] + t * p) / (n + t)
        return math.log(p)


def pack_sym(label: str, key: str) -> str:
    if key == " ":
        return " "
    if label == "KO":
        # Shift는 QWERTOP(쌍자음·ㅒㅖ)에만 뜻이 있다. 다른 대문자는 한국어 팩이 본 적 없는 기호로 둔다.
        return key
    return key.lower()


def foreign_logp(lm: WBLM, ctx: str, pend: int, beta: float) -> tuple[float, str]:
    """남의 구간 하나(⟨X⟩)를 이 팩이 점수 매긴다. pend==2: 이 팩의 토큰 도중에 넘어갔음.
    토큰에 붙는 건(PR+을) 받는 언어의 형태론이라 넘겨준 팩은 알 수 없다 → 넘겨준 팩은 '내 단어가 끝났다'만 판단."""
    s = 0.0
    if pend == 2:
        s += lm.logp(" ", ctx)
        ctx += " "
    s += lm.logp(FOREIGN, ctx) - lm.logp(FOREIGN, "") + beta
    return s, ctx + FOREIGN


class Channel:
    """문제 B: 의도한 키 K*에서 관측 키 K가 나올 확률. 키 하나당 편집 비율은 오타 말뭉치 정렬에서 센 값
    (ml/proto/seg_proto.py estimate_channel). 공백도 다른 키와 같은 기호로 빠뜨리고·끼우고·자리 바꾼다."""

    def __init__(self, rates: dict[str, float], scale: float = 1.0):
        r = {k: v * scale for k, v in rates.items()}  # scale: 이 사람의 오타 빈도 (전역 하나, 나중에 학습)
        self.match = math.log(1 - sum(r.values()))
        self.adj = math.log(r["S_adj"])
        self.shift = math.log(r["S_shift"])
        self.ins = math.log(r["I"])
        self.dele = math.log(r["D"] / len(ALPHABET))
        self.trans = math.log(r["T"])

    def subs(self, x: str) -> list[tuple[str, float]]:
        out = [(y, self.adj - math.log(len(ADJACENT_KEYS[x]))) for y in ADJACENT_KEYS.get(x, [])]
        if x in SHIFT_PAIRS:
            out.append((SHIFT_PAIRS[x], self.shift))
        elif x.isalpha():
            out.append((x.swapcase(), self.shift))
        return out


def align(a: str, b: str) -> list[tuple[str, str, str]]:
    """의도 a ↔ 관측 b의 최소 편집 정렬 (치환·삽입·삭제·인접 전치)."""
    n, m = len(a), len(b)
    D = [[0] * (m + 1) for _ in range(n + 1)]
    for i in range(n + 1):
        D[i][0] = i
    for j in range(m + 1):
        D[0][j] = j
    for i in range(1, n + 1):
        for j in range(1, m + 1):
            D[i][j] = min(D[i - 1][j] + 1, D[i][j - 1] + 1, D[i - 1][j - 1] + (a[i - 1] != b[j - 1]))
            if i > 1 and j > 1 and a[i - 1] == b[j - 2] and a[i - 2] == b[j - 1]:
                D[i][j] = min(D[i][j], D[i - 2][j - 2] + 1)
    ops, i, j = [], n, m
    while i or j:
        if i and j and D[i][j] == D[i - 1][j - 1] + (a[i - 1] != b[j - 1]):
            ops.append(("M" if a[i - 1] == b[j - 1] else "S", a[i - 1], b[j - 1]))
            i, j = i - 1, j - 1
        elif i > 1 and j > 1 and a[i - 1] == b[j - 2] and a[i - 2] == b[j - 1] and D[i][j] == D[i - 2][j - 2] + 1:
            ops.append(("T", a[i - 2:i], b[j - 2:j]))
            i, j = i - 2, j - 2
        elif i and D[i][j] == D[i - 1][j] + 1:
            ops.append(("D", a[i - 1], ""))
            i -= 1
        else:
            ops.append(("I", "", b[j - 1]))
            j -= 1
    return ops[::-1]


def keyboard_insert(obs: str, j: int) -> bool:
    """obs[j]가 키보드 탓으로 끼어들 수 있나: 이웃 관측 키의 반복이거나 옆 키. 공백은 엄지로 따로 누르는 키라 어디든."""
    y = obs[j]
    if y == " ":
        return True
    nb = [obs[k] for k in (j - 1, j + 1) if 0 <= k < len(obs)]
    return any(y == n or y in ADJACENT_KEYS.get(n, []) for n in nb)


def estimate_channel(path: Path) -> dict[str, float]:
    """오타 말뭉치의 단어 쌍(err/cor)을 키로 정렬해 '의도 키 하나당' 편집 비율을 센다.
    비인접 치환·키보드와 무관한 끼어듦은 키보드 오타가 아니라 맞춤법 오류라 채널에서 뺀다. 띄어쓰기 교정도 키보드 오타가 아니라 안 센다."""
    from collections import Counter as C
    c, total = C(), 0
    for line in path.open(encoding="utf-8"):
        d = json.loads(line)
        total += len(text_to_keys(d["cor_sentence"]))
        for t in d["token_errors"]:
            if " " in t["err"] or " " in t["cor"]:
                continue
            ops = align(text_to_keys(t["cor"]), text_to_keys(t["err"]))
            if sum(o != "M" for o, _, _ in ops) > 2:
                continue
            b, j = text_to_keys(t["err"]), 0
            for o, x, y in ops:
                if o == "S":
                    o = "S_shift" if SHIFT_PAIRS.get(x) == y else ("S_adj" if y in ADJACENT_KEYS.get(x, []) else "S_other")
                elif o == "I" and not keyboard_insert(b, j):
                    o = "I_other"
                c[o] += 1
                j += len(y)
    return {k: c[k] / total for k in ("S_adj", "S_shift", "I", "D", "T")}


ALPHABET = list("abcdefghijklmnopqrstuvwxyz") + list(KO_SHIFT) + [" "]


def decode(keys: str, lms: dict[str, WBLM], beam: int = 64, beta: float = 0.0, chan: Channel | None = None):
    """관측 키 → (점수, 라벨열, 의도 키열, 편집 목록). 언어 분할(A)과 오타(B)를 한 탐색에서 같이 푼다.
    beta: `#` 하나마다 더하는 전역 전환 항. 팩 데이터는 전환의 '모양'(어디서 넘어가나)만 주고,
    '얼마나 자주'는 말뭉치가 아니라 사용자 습관이라 전역 가중치 하나로 뺀다 (나중에 학습)."""
    pad = "^" * (ORDER - 1)
    # 가설: (점수, 현재 라벨, 팩별 (문맥, 쓰였나, 남의 구간 대기), 직전 의도 키, 라벨열, 의도 키열, 편집)
    start = (0.0, None, {"KO": (pad, False, 0), "EN": (pad, False, 0)}, " ", (), "", ())

    def emit(h, lab, key, cost):
        score, cur, views, prev, labels, intended, edits = h
        v = dict(views)
        s = score + cost
        ctx, used, pend = v[lab]
        if pend:
            d, ctx = foreign_logp(lms[lab], ctx, pend, beta)
            s += d
        sym = pack_sym(lab, key)
        s += lms[lab].logp(sym, ctx)
        v[lab] = ((ctx + sym)[-(ORDER - 1):], True, 0)
        other = "EN" if lab == "KO" else "KO"
        o_ctx, o_used, o_pend = v[other]
        if not o_pend:
            o_pend = 2 if (cur == other and prev != " " and key != " ") else 1
        v[other] = (o_ctx, o_used, o_pend)
        return (s, lab, v, key, labels + (lab,), intended + key, edits)

    def note(h, edit):
        return h[:6] + (h[6] + (edit,),)

    buckets: list[dict] = [dict() for _ in range(len(keys) + 1)]

    def push(i, h):
        st = (h[1], h[2]["KO"], h[2]["EN"], h[3])
        if st not in buckets[i] or buckets[i][st][0] < h[0]:
            buckets[i][st] = h

    push(0, start)
    for i in range(len(keys)):
        x = keys[i]
        for h in sorted(buckets[i].values(), key=lambda t: -t[0])[:beam]:
            for lab in ("KO", "EN"):
                push(i + 1, emit(h, lab, x, chan.match if chan else 0.0))
                if not chan:
                    continue
                for y, c in chan.subs(x):
                    push(i + 1, note(emit(h, lab, y, c), f"{x}→{y}"))
                for c in ALPHABET:  # 의도한 키 c를 빠뜨림
                    push(i + 1, note(emit(emit(h, lab, c, chan.dele), lab, x, chan.match), f"+{c!r}"))
                if i + 1 < len(keys) and keys[i + 1] != x:  # 두 키 순서 바뀜
                    y = keys[i + 1]
                    push(i + 2, note(emit(emit(h, lab, y, chan.trans), lab, x, 0.0), f"{x}{y}→{y}{x}"))
            if chan and keyboard_insert(keys, i):  # 관측 키 x가 끼어듦: 의도 쪽엔 아무것도 없음
                push(i + 1, note((h[0] + chan.ins,) + h[1:], f"-{x!r}"))
    best = None
    for h in buckets[len(keys)].values():
        s = h[0]
        for lab, (ctx, used, pend) in h[2].items():
            if not used:
                continue
            if pend:
                d, ctx = foreign_logp(lms[lab], ctx, pend, beta)
                s += d
            s += lms[lab].logp("$", ctx)
        if best is None or s > best[0]:
            best = (s, list(h[4]), h[5], list(h[6]))
    return best


def segment(keys: str, lms: dict[str, WBLM], beam: int = 64, beta: float = 0.0) -> tuple[float, list[str]]:
    s, labels, _, _ = decode(keys, lms, beam, beta)
    return s, labels


def render(keys: str, labels: list[str]) -> str:
    out, i = [], 0
    while i < len(keys):
        j = i
        while j < len(keys) and labels[j] == labels[i]:
            j += 1
        span = keys[i:j]
        if labels[i] == "KO":
            out.append(" ".join(keys_to_hangul(w)[0] if w else "" for w in span.split(" ")))
        else:
            out.append(span)
        i = j
    return "".join(out)


def load_ko(n: int, rng: random.Random) -> list[str]:
    sents = [json.loads(l)["cor_sentence"] for l in (ROOT / "ml/data/splits/train.jsonl").open(encoding="utf-8")]
    sents += load_colloquial_sentences(set())
    rng.shuffle(sents)
    return sents[:n]


def load_en(n: int, rng: random.Random) -> list[str]:
    p = ROOT / "ml/data/raw/tatoeba_eng/eng_sentences.tsv"
    sents = [l.rstrip("\n").split("\t")[2] for l in p.open(encoding="utf-8", errors="replace") if l.count("\t") >= 2]
    so = ROOT / "ml/data/raw/so_questions/titles.txt"  # 개발 어휘(pr, db, ui...)용 StackOverflow 질문 제목
    if so.exists():
        sents += so.read_text(encoding="utf-8").splitlines()
    rng.shuffle(sents)
    return sents[:n]


CASES = [
    ("dkssudgktpdy", "안녕하세요"),
    ("dkssudgktpdy qksrkqtmqslek", "안녕하세요 반갑습니다"),
    ("hello world", "hello world"),
    ("nice to meet you", "nice to meet you"),
    ("prdmf dhffuTek", "pr을 올렸다"),
    ("prdhffuTsmsep ghkrdls qnxkremfudy", "pr올렸는데 확인 부탁드려요"),
    ("git commit goTek", "git commit 했다"),
    ("APIfmf ckwdkTek", "API를 찾았다"),
    ("rmsep githubdptj qhkTdj", "근데 github에서 봤어"),
    ("ok dkfdkTdj", "ok 알았어"),
    ("dlrjs test dlqslek", "이건 test 입니다"),
    ("i love you", "i love you"),
    ("rkskek", "가나다"),
    ("serverrk wnrdjTek", "server가 죽었다"),
]


# 정답을 정해 두지 않은 추가 확인용 입력 (사람이 눈으로 본다)
EXTRA = [
    "wjrj", "anj", "pr", "PRdmf", "shiftrk", "commitgoTek", "ipfmf", "dlrjgit", "hello dkssud",
    "gkwlaks", "codereview gkrh merge goTek", "rmsid python dmfh wkrtjdgkaus ehldy",
    "dlrjs dkfrhflwmadl answpdi", "slack dp dhffuwnj", "dockerfile tnwjdgoTdj", "aws lambda gkatn",
    "ui rkdhkdlstmxkf", "db cjfl", "ai ahepf", "rmfjsep vs code ruswksk",
]


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--n", type=int, default=100000, help="팩별 학습 문장 수")
    ap.add_argument("--betas", default="-4")
    ap.add_argument("--inject", type=float, default=0.02, help="팩 안 ⟨X⟩ 증강 비율")
    ap.add_argument("--held", type=int, default=200, help="언어별 보호 문장 수")
    ap.add_argument("--save", help="학습한 LM을 피클로 저장")
    ap.add_argument("--verbose", action="store_true")
    args = ap.parse_args()
    rng = random.Random(0)
    ko_all = load_ko(10**9, rng)
    en_all = load_en(10**9, rng)
    # 보호 문장은 맨 앞에서 떼고(학습에 절대 안 씀), 나머지에서 n개 학습. n<=0이면 전부.
    ko_held, ko_all = ko_all[:args.held * 3], ko_all[args.held * 3:]
    en_held, en_all = en_all[:args.held * 3], en_all[args.held * 3:]
    if args.n > 0:
        ko_all, en_all = ko_all[:args.n], en_all[:args.n]
    print(f"학습 문장: KO {len(ko_all)}, EN {len(en_all)}")
    lms = {"KO": WBLM(), "EN": WBLM()}
    for s in ko_all:
        v = inject_foreign(ko_view(s), args.inject, rng)
        if v:
            lms["KO"].add(v)
    for s in en_all:
        v = inject_foreign(en_view(s), args.inject, rng)
        if v:
            lms["EN"].add(v)
    for lm in lms.values():
        lm.finish()
    if args.save:
        pickle.dump(lms, open(args.save, "wb"))
    print(f"KO 문맥 {len(lms['KO'].counts)}, EN 문맥 {len(lms['EN'].counts)}, KO에서 # 비율 {lms['KO'].counts[''][FOREIGN] / lms['KO'].tot['']:.4f}")
    # 보호 확인: 학습에 안 쓴 단일 언어 문장을 키로 쳤을 때 엉뚱한 구간이 생기면 안 된다
    guard = [(ko_view(x), "KO") for x in ko_held if ko_view(x) and FOREIGN not in ko_view(x)][:args.held]
    guard += [(en_view(x), "EN") for x in en_held if en_view(x) and FOREIGN not in en_view(x)][:args.held]
    for beta in [float(b) for b in args.betas.split(",")]:
        ok, lines = 0, []
        for keys, want in CASES:
            score, labels = segment(keys, lms, beta=beta)
            got = render(keys, labels)
            ok += got == want
            lines.append(f"  {'O' if got == want else 'X'} {keys:36s} → {got:28s} (기대: {want})")
        bad = []
        for keys, lang in guard:
            _, labels = segment(keys, lms, beta=beta)
            if any(l != lang for l, k in zip(labels, keys) if k != " "):
                bad.append((keys, render(keys, labels)))
        bad_ko = sum(1 for k, _ in bad if any(g == k and l == "KO" for g, l in guard))
        print(f"β={beta:+.0f}: 의도 사례 {ok}/{len(CASES)}, 단일 언어 문장 오분할 {len(bad)}/{len(guard)} (KO {bad_ko}, EN {len(bad) - bad_ko})")
        if args.verbose:
            print("\n".join(lines))
            for k, r in bad[:12]:
                print("   오분할:", k, "→", r)
            for k in EXTRA:
                _, labels = segment(k, lms, beta=beta)
                print(f"   + {k:36s} → {render(k, labels)}")

if __name__ == "__main__":
    assert ko_view("PR을 올렸다") == "#dmf dhffuTek", ko_view("PR을 올렸다")
    assert en_view("I love 김치!") == "i love #", en_view("I love 김치!")
    main()
