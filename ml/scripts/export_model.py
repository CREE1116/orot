#!/usr/bin/env python3
"""
ml/models/orot_v1.json + ml/models/orot_v2_weights.json
-> Rust pure-std 로더용 경량 모델(models/orot_v2.dat) 변환기.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "ml" / "models" / "orot_v2_full.json"
WEIGHTS = ROOT / "ml" / "models" / "orot_v5_weights.json"
DST = ROOT / "models" / "orot_v2.dat"


def main() -> None:
    parser = argparse.ArgumentParser(description="Export Orot model (.orot)")
    parser.add_argument("--name", default="orot", help="Model name stored in [META]")
    parser.add_argument("--version", default=None, help="Model version stored in [META] (e.g. v4.0)")
    parser.add_argument("--src", default=None, help="Source model JSON path (default: ml/models/orot_v2_full.json)")
    parser.add_argument("--weights", default=None, help="Weights JSON path (default: ml/models/orot_v5_weights.json)")
    parser.add_argument("--out", default=None, help="Output path (default: models/orot_v2.dat)")
    args = parser.parse_args()

    src_path = Path(args.src) if args.src else SRC
    data = json.loads(src_path.read_text(encoding="utf-8"))
    w_path = Path(args.weights) if args.weights else WEIGHTS
    w_data = json.loads(w_path.read_text(encoding="utf-8"))
    dst = Path(args.out) if args.out else DST
    dst.parent.mkdir(parents=True, exist_ok=True)
    lines: list[str] = []

    meta = data["meta"]
    version = args.version or meta.get("version") or "v2"
    lines.append("[META]")
    lines.append("format\torot/1")
    lines.append(f"name\t{args.name}")
    lines.append(f"version\t{version}")
    if "tau" in w_data:
        lines.append(f"tau\t{w_data['tau']}")
    lines.append(f"beta_key\t{meta['beta_key']}")
    lines.append(f"beta_syll\t{meta['beta_syll']}")
    lines.append(f"beta_syll_tri\t{meta.get('beta_syll_tri', 10.0)}")

    lines.append("[WEIGHTS]")
    for name, val in zip(w_data["feature_names"], w_data["weights"]):
        lines.append(f"{name}\t{val}")

    lines.append("[KO_GRAM]")
    for k, v in data["ko_key_grams"].items():
        lines.append(f"{k}\t{v}")

    lines.append("[EN_GRAM]")
    for k, v in data["en_key_grams"].items():
        lines.append(f"{k}\t{v}")

    lines.append("[SYLL_UNI]")
    for k, v in data["syll_uni"].items():
        lines.append(f"{k}\t{v}")

    lines.append("[SYLL_BI]")
    for k, v in data["syll_bi"].items():
        lines.append(f"{k}\t{v}")

    lines.append("[SYLL_TRI]")
    for k, v in data.get("syll_tri", {}).items():
        lines.append(f"{k}\t{v}")

    lines.append("[WORD_BI]")
    for k, v in data.get("word_bi", {}).items():
        lines.append(f"{k}\t{v}")

    lines.append("[BOUND_BI]")
    for k, v in data.get("bound_syll_bi", {}).items():
        lines.append(f"{k}\t{v}")

    lines.append("[KO_WORD]")
    for k, v in data["ko_word_logp"].items():
        lines.append(f"{k}\t{v}")

    lines.append("[EN_WORD]")
    for k, v in data["en_word_logp"].items():
        lines.append(f"{k}\t{v}")

    lines.append("[KO_SUFFIX]")
    for s in data["ko_suffixes"]:
        lines.append(s)

    lines.append("[CHOSEONG]")
    for s in data["choseong_slang"]:
        lines.append(s)

    lines.append("[OP_LOGP]")
    for k, v in data["channel"]["op_logp"].items():
        lines.append(f"{k}\t{v}")

    lines.append("[ADJ_SUB]")
    for k, v in data["channel"]["adj_sub_logp"].items():
        lines.append(f"{k}\t{v}")

    dst.write_text("\n".join(lines) + "\n", encoding="utf-8")
    size_mb = dst.stat().st_size / (1024 * 1024)
    label = dst.relative_to(ROOT) if dst.is_relative_to(ROOT) else dst
    print(f"Exported {label} ({args.name} {version}, {size_mb:.2f} MB, {len(lines):,} lines)")


if __name__ == "__main__":
    main()
