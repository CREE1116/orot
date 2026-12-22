#!/usr/bin/env python3
"""언어 분할 결합 파라미터를 bench_v2 dev에서 맞춘다 (좌표 탐색, test는 보지 않는다).

목적함수 = 부문 평균 정확도 - REG * (기준 모델보다 나빠진 묶음의 하락폭 합/묶음 수). 되던 것이 깨지면 손해다.

  python3 ml/scripts/tune_params.py models/a.orot --base OLD_DAEMON@models/old.orot --out models/b.orot
"""
from __future__ import annotations

import argparse
import re
import sys
import tempfile
import time
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml/scripts"))
import bench_v2 as bench  # noqa: E402

REG = 3.0
META = {"beta": 1.0, "mode_bias": 0.15, "tau_switch": 0.1, "tau_typo": 0.1}  # 이름: 첫 보폭


def with_meta(text: str, vals: dict[str, float]) -> str:
    end = text.index("\n[", 1)
    kept = [ln for ln in text[:end].split("\n") if ln.split("\t")[0] not in vals]
    return "\n".join(kept + [f"{k}\t{v:.4f}" for k, v in vals.items()]) + text[end:]


def group_acc(preds: list[str], cases: list[list[str]]) -> dict[str, float]:
    g = defaultdict(list)
    for c, p in zip(cases, preds):
        g[f"{c[0]}/{c[4]}"].append(bench.ok(c, p))
    return {k: 100 * sum(v) / len(v) for k, v in g.items() if len(v) >= 30}


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("model")
    ap.add_argument("--base", nargs="+", required=True, help="이보다 나빠지면 벌점 (여러 개면 묶음별 최고)")
    ap.add_argument("--out", required=True)
    ap.add_argument("--rounds", type=int, default=2)
    ap.add_argument("--step", type=float, default=1.0, help="첫 보폭 배율. 이미 맞춘 모델을 다듬을 땐 0.5")
    a = ap.parse_args()
    text = Path(a.model).read_text(encoding="utf-8")
    src = (ROOT / "crates/orot-ml/src/v6.rs").read_text(encoding="utf-8")
    block = src[src.index("params! {"):]
    cur = {f"p.{n}": float(v) for n, v in re.findall(r"^    ([A-Z_]+) = ([-\d.]+),", block[: block.index("\n}")], re.M)}
    head = dict(ln.split("\t") for ln in text[: text.index("\n[", 1)].split("\n")[1:])
    cur |= {k: float(v) for k, v in head.items() if k in META or k in cur}
    step = {k: META.get(k, 0.08 if "SLOPE" in k and "RARE" not in k else 1.0) for k in cur}
    step = {k: v * a.step for k, v in step.items()}
    cases = bench.load("dev")
    floor: dict[str, float] = {}
    for b in a.base:
        for k, v in group_acc(bench.predict(b, cases), cases).items():
            floor[k] = max(v, floor.get(k, 0.0))

    tmp = tempfile.TemporaryDirectory()

    def score(vals: dict[str, float]) -> float:
        with tempfile.NamedTemporaryFile("w", dir=tmp.name, suffix=".orot", encoding="utf-8", delete=False) as f:
            f.write(with_meta(text, vals))
        acc = group_acc(bench.predict(f.name, cases), cases)
        Path(f.name).unlink()
        tr = defaultdict(list)
        for k, v in acc.items():
            tr[k.split("/")[0]].append(v)
        mean = sum(sum(v) / len(v) for v in tr.values()) / len(tr)
        return mean - REG * sum(max(0.0, floor[k] - v) for k, v in acc.items()) / len(acc)

    t0 = time.time()
    best = score(cur)
    print(f"시작 {best:.3f}", flush=True)
    with ThreadPoolExecutor(8) as ex:
        for r in range(a.rounds):
            names = list(cur)
            for i in range(0, len(names), 4):  # 4개씩 ±보폭을 동시에 재고, 오른 것들을 하나씩 합쳐 본다
                trials = [(k, cur[k] + sg * step[k]) for k in names[i:i + 4] for sg in (1, -1)]
                res = sorted(zip(ex.map(lambda t: score(cur | {t[0]: t[1]}), trials), trials), reverse=True)
                for sc, (k, v) in res:
                    if sc <= best:
                        break
                    new = score(cur | {k: v})
                    if new > best + 0.002:
                        best = new
                        cur[k] = v
            step = {k: v / 2 for k, v in step.items()}
            print(f"[{time.time() - t0:4.0f}s] {r + 1}회차 {best:.3f}", flush=True)
    Path(a.out).write_text(with_meta(text, cur), encoding="utf-8")
    print({k: round(v, 3) for k, v in cur.items()})


if __name__ == "__main__":
    main()
