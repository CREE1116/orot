#!/usr/bin/env python3
"""균형 표준 벤치마크(`ml/data/bench_v1/`, 5개 부문 × 500건 = 2,500건) 통합 실행기.

어댑터 인터페이스:
  eval_cases(cases: list[(init_mode, keys, gold, cat)]) -> (preds: list[str], elapsed_s: float)

사용:
  python3 ml/scripts/run_bench.py --adapters noop,orot_v6
"""
from __future__ import annotations

import argparse
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))
from orot_ml.hangul import keys_to_hangul

BENCH_DIR = ROOT / "ml/data/bench_v1"
TRACKS = [
    ("T1 한↔영 전환", "track1_switch.tsv"),
    ("T2 한영 섞어쓰기", "track2_mixed.tsv"),
    ("T3 두벌식 오타", "track3_typo.tsv"),
    ("T4 컴퓨터·개발", "track4_computer.tsv"),
    ("T5 정상어 보존", "track5_guard.tsv"),
]


def load_track(path: Path) -> list[tuple[str, str, str, str]]:
    rows = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line or line.startswith("#"):
            continue
        m, k, g, c = line.split("\t")
        rows.append((m, k, g, c))
    return rows


def run_noop(cases: list[tuple[str, str, str, str]]) -> tuple[list[str], float]:
    """기본 두벌식 입력기 (자동전환·오타교정 없음)."""
    t0 = time.perf_counter()
    preds = []
    for m, keys, _, _ in cases:
        if m == "EN":
            preds.append(keys)
        else:
            out = []
            buf = []
            for ch in keys:
                if ch.isalpha():
                    buf.append(ch)
                else:
                    if buf:
                        out.append(keys_to_hangul("".join(buf))[0])
                        buf.clear()
                    out.append(ch)
            if buf:
                out.append(keys_to_hangul("".join(buf))[0])
            preds.append("".join(out))
    return preds, time.perf_counter() - t0


def run_orot_v6(
    cases: list[tuple[str, str, str, str]], model: Path = ROOT / "models/model_v6.orot",
    daemon: Path = ROOT / "target/release/orot-daemon",
) -> tuple[list[str], float]:
    """Orot v6.2 (OrotEngine + V6Decoder, orot-daemon 단일 프로세스 배치)."""
    lines: list[str] = []
    # 각 케이스마다 독립 session id 사용
    meta: list[tuple[int, str, bool]] = []
    for idx, (m, seq, _, _) in enumerate(cases, 1):
        has_m = (m == "EN")
        if has_m:
            # 영문 모드로 새 입력란에 들어온 상태. 'a '로 직접 전환 표시를 지우고, C로 그 'a' 문맥도 지운다
            lines.append(f"M\t{idx}\t1")
            lines.append(f"K\t{idx}\t0\t97\t0")
            lines.append(f"K\t{idx}\t1\t32\t0")
            lines.append(f"C\t{idx}")
        for ch in seq:
            if ch == " ":
                lines.append(f"K\t{idx}\t1\t32\t0")
            elif ch.isalpha():
                lines.append(f"K\t{idx}\t0\t{ord(ch.lower())}\t{1 if ch.isupper() else 0}")
            else:
                lines.append(f"K\t{idx}\t7\t{ord(ch)}\t0")
        lines.append(f"K\t{idx}\t2\t0\t0")  # 끝에서 Enter: 다음 어절까지 미뤄 둔 글자를 확정시킨다
        meta.append((idx, seq, has_m))

    t0 = time.perf_counter()
    p = subprocess.run(
        [str(daemon), str(model)],
        input="\n".join(lines) + "\n",
        text=True,
        capture_output=True,
        check=True,
    )
    elapsed = time.perf_counter() - t0
    r_lines = [x for x in p.stdout.splitlines() if x.startswith("R\t")]

    preds: list[str] = []
    pos = 0
    for _, seq, has_m in meta:
        if has_m:
            pos += 4
        out = []
        for ch in seq:
            parts = r_lines[pos].split("\t")
            pos += 1
            commit = parts[2]
            consume = parts[5] == "1"
            if commit:
                out.append(commit)
            if not consume:
                out.append(ch)
        out.append(r_lines[pos].split("\t")[2])
        pos += 1
        preds.append("".join(out))
    return preds, elapsed


ADAPTERS = {
    "noop": ("기본 두벌식", run_noop),
    "orot_v6": ("Orot v6.2", run_orot_v6),
}


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--adapters", default="noop,orot_v6")
    args = ap.parse_args()

    selected = [a.strip() for a in args.adapters.split(",") if a.strip()]
    results: dict[str, dict[str, tuple[int, int, float, dict[str, tuple[int, int]]]]] = {
        a: {} for a in selected
    }

    for title, fname in TRACKS:
        cases = load_track(BENCH_DIR / fname)
        for a in selected:
            _, fn = ADAPTERS[a]
            preds, elapsed = fn(cases)
            ok = 0
            by_cat = Counter()
            ok_cat = Counter()
            for (_, _, gold, cat), pr in zip(cases, preds):
                by_cat[cat] += 1
                if pr == gold:
                    ok += 1
                    ok_cat[cat] += 1
            results[a][title] = (
                ok,
                len(cases),
                elapsed,
                {c: (ok_cat[c], by_cat[c]) for c in sorted(by_cat)},
            )

    print("\n## 균형 표준 벤치마크 결과 (5개 부문 × 500건 = 2,500건)\n")
    hdr = "| 부문 (500건) | " + " | ".join(ADAPTERS[a][0] for a in selected) + " |"
    sep = "| :--- | " + " | ".join(":---:" for _ in selected) + " |"
    print(hdr)
    print(sep)
    totals = {a: [0, 0, 0.0] for a in selected}
    for title, _ in TRACKS:
        cells = []
        for a in selected:
            ok, tot, el, _ = results[a][title]
            totals[a][0] += ok
            totals[a][1] += tot
            totals[a][2] += el
            cells.append(f"**{100*ok/tot:.1f}%** ({ok}/{tot})")
        print(f"| {title} | " + " | ".join(cells) + " |")
    tot_cells = []
    for a in selected:
        ok, tot, el = totals[a]
        tot_cells.append(f"**{100*ok/tot:.1f}%** ({ok}/{tot}, {el:.2f}s)")
    print(f"| **종합 (2,500건)** | " + " | ".join(tot_cells) + " |")

    # Orot v6 세부 카테고리 출력
    if "orot_v6" in results:
        print("\n### Orot v6.2 부문별 세부 성적")
        for title, _ in TRACKS:
            _, _, _, cats = results["orot_v6"][title]
            detail = " · ".join(f"{c} {100*o/t:.1f}%({o}/{t})" for c, (o, t) in cats.items())
            print(f"- **{title}**: {detail}")


if __name__ == "__main__":
    main()
