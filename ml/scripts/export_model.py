#!/usr/bin/env python3
"""
ml/models/orot_v1.json + ml/models/orot_v2_weights.json
-> Rust pure-std 로더용 경량 모델(models/orot_v2.dat) 변환기.
"""
from __future__ import annotations

import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "ml" / "models" / "orot_v2_full.json"
WEIGHTS = ROOT / "ml" / "models" / "orot_v2_weights.json"
DST = ROOT / "models" / "orot_v2.dat"


def main() -> None:
    data = json.loads(SRC.read_text(encoding="utf-8"))
    w_data = json.loads(WEIGHTS.read_text(encoding="utf-8"))
    DST.parent.mkdir(parents=True, exist_ok=True)
    lines: list[str] = []

    meta = data["meta"]
    lines.append("[META]")
    lines.append(f"beta_key\t{meta['beta_key']}")
    lines.append(f"beta_syll\t{meta['beta_syll']}")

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

    DST.write_text("\n".join(lines) + "\n", encoding="utf-8")
    size_mb = DST.stat().st_size / (1024 * 1024)
    print(f"Exported {DST.relative_to(ROOT)} ({size_mb:.2f} MB, {len(lines):,} lines)")


if __name__ == "__main__":
    main()
