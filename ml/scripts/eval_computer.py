#!/usr/bin/env python3
"""부문 4: 컴퓨터·개발 실사용 다상황 벤치마크 실행기 (OrotEngine + V6 End-to-End).

사용:
  cargo build --release -p orot-tsf --bin orot-daemon
  python3 ml/scripts/eval_computer.py
"""
from __future__ import annotations

import argparse
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def eval_engine(daemon: Path, model: Path, init_mode: str, seq: str) -> str:
    lines: list[str] = []
    if init_mode == "EN":
        lines.append("M\t1\t1")
    for ch in seq:
        if ch == " ":
            lines.append("K\t1\t1\t32\t0")
        elif ch.isalpha():
            lines.append(f"K\t1\t0\t{ord(ch.lower())}\t{1 if ch.isupper() else 0}")
        else:
            lines.append(f"K\t1\t7\t{ord(ch)}\t0")
    p = subprocess.run(
        [str(daemon), str(model)],
        input="\n".join(lines) + "\n",
        text=True,
        capture_output=True,
        check=True,
    )
    r_lines = [x for x in p.stdout.splitlines() if x.startswith("R\t")]
    if init_mode == "EN":
        r_lines = r_lines[1:]
    out: list[str] = []
    for ch, l in zip(seq, r_lines):
        parts = l.split("\t")
        commit = parts[2]
        consume = parts[5] == "1"
        if commit:
            out.append(commit)
        if not consume:
            out.append(ch)
    return "".join(out)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--cases", default="ark/eval/computer_cases.tsv")
    ap.add_argument("--daemon", default="target/release/orot-daemon")
    ap.add_argument("--model", default="models/model_v6.orot")
    args = ap.parse_args()

    daemon = ROOT / args.daemon
    model = ROOT / args.model
    cases_path = ROOT / args.cases
    if not daemon.exists():
        sys.exit(f"orot-daemon 없음: {daemon} (먼저 `cargo build --release -p orot-tsf --bin orot-daemon` 실행)")

    by_cat: Counter[str] = Counter()
    ok_cat: Counter[str] = Counter()
    fails: list[tuple[str, str, str, str, str]] = []
    for line in cases_path.read_text(encoding="utf-8").splitlines():
        if not line or line.startswith("#"):
            continue
        m, keys, gold, cat = line.split("\t")
        got = eval_engine(daemon, model, m, keys)
        by_cat[cat] += 1
        if got == gold:
            ok_cat[cat] += 1
        else:
            fails.append((cat, m, keys.strip(), gold.strip(), got.strip()))

    tot = sum(by_cat.values())
    ok = sum(ok_cat.values())
    print(f"=== Computer Usage Bench: {ok}/{tot} ({100 * ok / max(tot, 1):.1f}%) ===")
    for c in sorted(by_cat):
        print(f"  {c:16s}: {ok_cat[c]:2d}/{by_cat[c]:2d} ({100 * ok_cat[c] / by_cat[c]:5.1f}%)")
    if fails:
        print("\nFailures:")
        for cat, m, k, g, got in fails:
            print(f"  [{cat:14s}] ({m}) {k:28s} -> {got!r:28s} (gold={g!r})")


if __name__ == "__main__":
    main()
