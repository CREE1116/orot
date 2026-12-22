#!/usr/bin/env python3
"""일반화 평가: AI Hub dev/test 전량 + 영어 홀드아웃. 학습에서 한 번도 못 본 단어(unseen)를 따로 잰다.

사용: python3 ml/scripts/eval_general.py --split dev models/a.orot [models/b.orot ...]
  dev = 튜닝용, test = 최종 비교용. AI Hub 정답문·영어 문장은 is_holdout()으로 학습에서 반드시 뺀다.
"""
from __future__ import annotations

import argparse
import json
import random
import re
import sys
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
for p in ("ml", "ml/scripts", "ml/proto"):
    sys.path.insert(0, str(ROOT / p))

import run_bench  # noqa: E402
import seg_proto as sp  # noqa: E402
from build_bench_v1 import is_pure3_reachable  # noqa: E402
from orot_ml.hangul import keys_to_hangul, text_to_keys  # noqa: E402
from train_model import load_aihub_clean_sentences, load_colloquial_sentences, load_forbidden_sentences  # noqa: E402

HANGUL = re.compile(r"[가-힣]+")
CACHE = ROOT / "ml/data/general_eval.json"
N_MAX = 4000


def bucket(s: str) -> int:
    return zlib.crc32(s.strip().lower().encode()) % 50


def is_holdout(s: str) -> bool:
    """문장 해시 4%를 평가용으로 영구 격리 (0=dev, 1=test)."""
    return bucket(s) < 2


def corrupt(k: str, rng: random.Random) -> str | None:
    """범위 내 오타 하나를 넣는다. 종류 비율은 AI Hub dev의 실측 (Shift 70 : 도치 16 : 중복 14)."""
    op = rng.choices("STD", (70, 16, 14))[0]
    idx = [i for i in range(len(k)) if (op == "S" and k[i] in "QWERTOP") or (op == "T" and i + 1 < len(k) and k[i] != k[i + 1])
           or (op == "D" and k[i] not in "zgb")]
    if not idx:
        return None
    i = rng.choice(idx)
    return {"S": k[:i] + k[i].lower() + k[i + 1:], "T": k[:i] + k[i:i + 2][::-1] + k[i + 2:], "D": k[:i] + k[i] + k[i:]}[op]


def build() -> dict:
    forbidden = load_forbidden_sentences()
    std = load_aihub_clean_sentences(forbidden)
    seen_ko = {t for s in [s for s in std if not is_holdout(s)] + load_colloquial_sentences(forbidden)
               for t in HANGUL.findall(s)}
    std_words = {t for s in std for t in HANGUL.findall(s)}
    en = sp.load_en(10**9, random.Random(0))
    seen_en = {w.lower() for s in en if not is_holdout(s) for w in re.findall(r"[A-Za-z]+", s)}
    out = {}
    for b, split in enumerate(("dev", "test")):
        rng = random.Random(b)
        rows = [json.loads(l) for l in (ROOT / f"ml/data/splits/{split}.jsonl").open(encoding="utf-8")]
        cases: list[tuple[str, str, str, str]] = []  # (mode, keys, gold, category)

        words = sorted({t for s in [r["cor_sentence"] for r in rows] + [s for s in std if bucket(s) == b] for t in s.split() if HANGUL.fullmatch(t) and 2 <= len(t) <= 9})
        for name, ws in (("seen", [w for w in words if w in seen_ko]), ("unseen", [w for w in words if w not in seen_ko])):
            rng.shuffle(ws)
            for w in ws[:N_MAX]:
                k = text_to_keys(w)
                cases.append(("KO", k + " ", w + " ", f"guard_ko/{name}"))
                cases.append(("EN", k + " ", w + " ", f"en2ko/{name}"))
                # 결과가 다른 정상 단어가 되면 문맥 없이는 못 푸는 문제라 뺀다
                if (e := corrupt(k, rng)) and keys_to_hangul(e)[0] not in std_words:
                    cases.append(("KO", e + " ", w + " ", f"syn/{name}"))

        ens = sorted({w for s in en if bucket(s) == b for w in re.findall(r"(?<!\S)[A-Za-z]{3,16}(?!\S)", s)
                      if w.islower() or w.istitle()})
        for name, ws in (("seen", [w for w in ens if w.lower() in seen_en]), ("unseen", [w for w in ens if w.lower() not in seen_en])):
            rng.shuffle(ws)
            for w in ws[:N_MAX]:
                cases.append(("EN", w + " ", w + " ", f"guard_en/{name}"))
                cases.append(("KO", w + " ", w + " ", f"ko2en/{name}"))

        seen_pair = set()
        for r in rows:
            for te in r["token_errors"]:
                err, cor = te["err"], te["cor"]
                if (err, cor) in seen_pair or " " in err or " " in cor or not HANGUL.fullmatch(cor):
                    continue
                seen_pair.add((err, cor))
                k = text_to_keys(err)
                if not k or not k.isascii() or not k.isalpha() or not 3 <= len(k) <= 20:
                    continue
                if is_pure3_reachable(k, cor):
                    cat = "typo/" + ("seen" if cor in seen_ko else "unseen")
                    cases.append(("KO", k + " ", cor + " ", cat))
                else:  # 범위 밖 오타: 그대로 두거나 정답이면 OK, 다른 말로 바꾸면 훼손
                    cases.append(("KO", k + " ", keys_to_hangul(k)[0] + " \t" + cor + " ", "oos_typo"))
        for line in (ROOT / "ml/data/mixed_eval.tsv").open(encoding="utf-8"):
            sp_, k, mode, gold, _ = line.rstrip("\n").split("\t")[:5]
            if sp_ == split:
                cases.append((mode, k + " ", gold + " ", "mixed"))
        out[split] = cases
    return out


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("models", nargs="+")
    ap.add_argument("--split", default="dev", choices=("dev", "test"))
    ap.add_argument("--dump", help="오답을 TSV로 저장")
    a = ap.parse_args()
    if not CACHE.exists():  # 조건을 바꾸면 이 파일을 지우고 다시 만든다
        CACHE.write_text(json.dumps(build(), ensure_ascii=False), encoding="utf-8")
    cases = json.loads(CACHE.read_text(encoding="utf-8"))[a.split]
    cats = sorted({c[3] for c in cases})
    print(f"{'(' + a.split + ')':28s}" + "".join(f"{c.replace('unseen', 'UNS'):>15s}" for c in cats) + "   typo_wrong")
    for m in a.models:
        preds, _ = run_bench.run_orot_v6(cases, ROOT / m)
        n = dict.fromkeys(cats, 0)
        ok = dict.fromkeys(cats, 0)
        wrong = 0
        dump = []
        for (mode, k, g, c), p in zip(cases, preds):
            n[c] += 1
            hit = p in g.split("\t")
            ok[c] += hit
            if c.startswith("typo") and not hit and p.strip() != keys_to_hangul(k.strip())[0]:
                wrong += 1
            if not hit:
                dump.append("\t".join((c, mode, k.strip(), g.replace("\t", "|"), p)))
        nt = sum(v for c, v in n.items() if c.startswith("typo"))
        print(f"{Path(m).name:28s}" + "".join(f"{100 * ok[c] / n[c]:15.2f}" for c in cats) + f"{100 * wrong / nt:10.2f}")
        if a.dump:
            Path(a.dump).write_text("\n".join(dump), encoding="utf-8")
    print(f"{'n':28s}" + "".join(f"{n[c]:15d}" for c in cats))


if __name__ == "__main__":
    main()
