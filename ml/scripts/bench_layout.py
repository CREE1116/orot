#!/usr/bin/env python3
"""자판별 한/영 판단 벤치: bench_v2의 정답 글을 그 자판의 글쇠로 쳐서 엔진에 넣는다. 오타 트랙은 두벌식 실수라 뺀다.

  python3 ml/scripts/bench_layout.py models/model.orot --split x3 [--show 30]
"""
import argparse
import json
import subprocess
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ap = argparse.ArgumentParser()
ap.add_argument("model")
ap.add_argument("--split", default="x3")
ap.add_argument("--data", default=str(ROOT / "ml/data/bench_v2"))
ap.add_argument("--show", type=int, default=0)
a = ap.parse_args()

rows = json.load(open(f"{a.data}/{a.split}.json", encoding="utf-8"))
SKIP = ("typo", "두 번 실수", "문장속 오타", "모드착각+오타")
tsv = "".join(f"{t} {c}\t{mode}\t{want}\n" for t, mode, _, want, c in rows if t not in SKIP and c not in SKIP)
subprocess.run(["cargo", "build", "-q", "--release", "-p", "orot-advisor", "--example", "type_tsv"], cwd=ROOT, check=True)
exe = ROOT / "target/release/examples/type_tsv"


def run(layout):
    r = subprocess.run([exe, a.model, layout, str(a.show)], input=tsv, capture_output=True, text=True, check=True)
    return {k: tuple(map(int, v)) for k, *v in (l.split("\t") for l in r.stdout.splitlines())}, r.stderr


with ThreadPoolExecutor() as pool:
    (du, _), (se, wrong) = pool.map(run, ["dubeol", "sebeol"])
tot = defaultdict(lambda: [0, 0])
print(f"{'':32}{'두벌식':>8}{'세벌식':>8}{'문항':>7}")
for k in du:
    print(f"{k:32}{du[k][0] / du[k][1]:8.1%}{se[k][0] / max(se[k][1], 1):8.1%}{se[k][1]:7}" + (f"  뺀 것 {se[k][2]}" if se[k][2] else ""))
    for name, d in (("두벌식", du), ("세벌식", se)):
        tot[name][0] += d[k][0]
        tot[name][1] += d[k][1]
print("전체  " + "  ".join(f"{n} {ok / m:.2%}" for n, (ok, m) in tot.items()))
print(wrong, end="")
