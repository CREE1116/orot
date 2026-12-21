#!/usr/bin/env python3
"""v6 모델 학습 및 `.orot` (`orot/2`) 내보내기 스크립트.

사용:
  python3 ml/scripts/export_v6.py --src ml/models/orot_v2_full.json --out models/model_v6_eval.orot
  python3 ml/scripts/export_v6.py --src ml/models/orot_v2_deploy.json --out models/model_v6.orot
"""
from __future__ import annotations

import argparse
import json
import math
import random
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))
sys.path.insert(0, str(ROOT / "ml/proto"))
sys.path.insert(0, str(ROOT / "ml/scripts"))

import seg_proto as sp  # noqa: E402
from v6_pure3 import FEATS, V6Pure3  # noqa: E402


def encode_gram(g: str) -> str:
    """TSV 안전 인코딩: 공백 ' ' -> '_'."""
    return g.replace(" ", "_")


def write_key5_section(f, header: str, lm: sp.WBLM, min_cnt_45: int = 2) -> int:
    f.write(f"[{header}]\n")
    written = 0
    for ctx, counter in lm.counts.items():
        clen = len(ctx)
        for ch, cnt in counter.items():
            # 1~3-gram은 전부 유지, 4~5-gram은 min_cnt_45 이상만 저장해 파일 크기와 RAM 절감
            if clen >= 3 and cnt < min_cnt_45:
                continue
            gram = ctx + ch
            if not gram:
                continue
            f.write(f"{encode_gram(gram)}\t{cnt}\n")
            written += 1
    return written


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", default="ml/models/orot_v2_full.json", help="사전·음절 통계 원본 JSON")
    ap.add_argument("--out", default="models/model_v6_eval.orot", help="출력 .orot 경로")
    ap.add_argument("--n", type=int, default=120000, help="팩별 키 5-gram 학습 문장 수")
    ap.add_argument("--min-cnt", type=int, default=2, help="4~5-gram 최소 빈도 컷")
    ap.add_argument("--version", default="v6.0")
    args = ap.parse_args()

    t0 = time.time()
    rng = random.Random(0)
    ko_all = sp.load_ko(10**9, rng)
    en_all = sp.load_en(10**9, rng)
    # 평가 보호셋 격리 (앞 1,500문장은 학습에 절대 쓰지 않음)
    ko_all = ko_all[1500:]
    en_all = en_all[1500:]
    ko_norm_train = ko_all[args.n : args.n + 15000]
    ko_norm_dev = ko_all[args.n + 15000 : args.n + 17000]
    ko_train = ko_all[: args.n]
    en_train = en_all[: args.n]

    lms = {"KO": sp.WBLM(), "EN": sp.WBLM()}
    for s in ko_train:
        v = sp.inject_foreign(sp.ko_view(s), 0.02, rng)
        if v:
            lms["KO"].add(v)
    for s in en_train:
        v = sp.inject_foreign(sp.en_view(s), 0.02, rng)
        if v:
            lms["EN"].add(v)
    for lm in lms.values():
        lm.finish()

    src_path = ROOT / args.src
    full_json = json.loads(src_path.read_text(encoding="utf-8"))
    eng = V6Pure3(lms, full_json)
    eng.train_and_fit(
        ROOT / "ml/data/splits/train.jsonl",
        ROOT / "ml/data/splits/dev.jsonl",
        ko_norm_train,
        ko_norm_dev,
    )

    out_path = ROOT / args.out
    out_path.parent.mkdir(parents=True, exist_ok=True)
    with out_path.open("w", encoding="utf-8", newline="\n") as f:
        f.write("[META]\n")
        f.write("format\torot/2\n")
        f.write("name\torot\n")
        f.write(f"version\t{args.version}\n")
        f.write("tau_switch\t0.70\n")
        f.write(f"tau_typo\t{eng.tau_typo:.3f}\n")
        f.write("beta\t-2.50\n")
        f.write("mode_bias\t0.25\n")

        f.write("[WEIGHTS_S2]\n")
        for name, val in zip(FEATS, eng.w):
            f.write(f"{name}\t{val:.6f}\n")

        n_ko5 = write_key5_section(f, "KO_KEY5", lms["KO"], args.min_cnt)
        n_en5 = write_key5_section(f, "EN_KEY5", lms["EN"], args.min_cnt)

        f.write("[SYLL_UNI]\n")
        for s, c in full_json["syll_uni"].items():
            f.write(f"{s}\t{c}\n")

        f.write("[SYLL_BI]\n")
        for bg, c in full_json["syll_bi"].items():
            f.write(f"{bg}\t{c}\n")

        f.write("[SYLL_TRI]\n")
        for tg, c in full_json["syll_tri"].items():
            f.write(f"{tg}\t{c}\n")

        f.write("[KO_WORD]\n")
        for w, lp in full_json["ko_word_logp"].items():
            f.write(f"{w}\t{lp:.5f}\n")

        f.write("[EN_WORD]\n")
        en_word_logp: dict[str, float] = dict(full_json["en_word_logp"])
        # 현대 개발/IT 핵심 어휘 도메인 보강 (일반 뉴스/위키 코퍼스 편향 완화, 모델 크기 증가 0)
        dev_terms = (
            "git", "github", "gitlab", "json", "yaml", "toml", "npm", "pnpm", "yarn", "npx",
            "pip", "cargo", "rust", "wasm", "tsx", "jsx", "llm", "gpt", "claude", "docker",
            "kubectl", "cli", "sdk", "api", "sql", "http", "https", "ssh", "tcp", "udp",
            "dns", "cdn", "jwt", "oauth", "regex", "vim", "tmux", "zsh", "bash", "linux",
            "macos", "windows", "python", "swift", "kotlin", "typescript", "javascript",
            "react", "nextjs", "astro", "vite", "webpack", "eslint", "prettier", "postgres",
            "redis", "mongo", "nginx", "aws", "gcp", "vercel", "cloudflare", "notion", "slack",
        )
        for dt in dev_terms:
            prev = en_word_logp.get(dt)
            if prev is None or prev < -9.5:
                en_word_logp[dt] = -9.5
        for w, lp in en_word_logp.items():
            f.write(f"{w}\t{lp:.5f}\n")

        f.write("[KO_SUFFIX]\n")
        for suf in full_json.get("ko_suffixes", []):
            f.write(f"{suf}\n")

        f.write("[CHOSEONG]\n")
        raw_slang = full_json.get("choseong_slang", [])
        if isinstance(raw_slang, dict):
            for k, v in raw_slang.items():
                f.write(f"{v}\n")
        else:
            for s in raw_slang:
                f.write(f"{s}\n")

    size_mb = out_path.stat().st_size / (1024 * 1024)
    print(
        f"내보내기 완료 ({time.time() - t0:.1f}s): {out_path} ({size_mb:.2f} MB) | "
        f"KO_KEY5={n_ko5:,}, EN_KEY5={n_en5:,}, KO_WORD={len(full_json['ko_word_logp']):,}"
    )


if __name__ == "__main__":
    main()
