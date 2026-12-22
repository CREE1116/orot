#!/usr/bin/env python3
"""코퍼스 정제·확대(350k) + 합성 pure3_syll + 프루닝 스윕(min_cnt=3,5,8,12) 프로토타입."""
from __future__ import annotations

import json
import math
import random
import re
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "ml"))
sys.path.insert(0, str(ROOT / "ml/proto"))
sys.path.insert(0, str(ROOT / "ml/scripts"))

import seg_proto as sp  # noqa: E402
from orot_ml.hangul import text_to_keys  # noqa: E402
from v6_pure3 import FEATS  # noqa: E402
from export_v6 import write_key5_section  # noqa: E402
from proto_v64 import (  # noqa: E402
    DEV_TERMS,
    ProtoV6Pure3,
    generate_synthetic_pure3_syll,
)
import run_bench  # noqa: E402


def build_refined_en_vocab(
    base_en_logp: dict[str, float],
    en_sents: list[str],
    max_words: int = 75000,
) -> dict[str, float]:
    """web2 사전 + tatoeba/SO 실제 출현 교집합으로 노이즈 0% 정제 EN_WORD 구축."""
    dict_words: set[str] = set()
    web2 = Path("/usr/share/dict/words")
    if web2.exists():
        for line in web2.read_text(encoding="utf-8", errors="ignore").splitlines():
            w = line.strip().lower()
            if 2 <= len(w) <= 20 and w.isascii() and w.isalpha():
                dict_words.add(w)

    # 실제 문장 출현 빈도 (tatoeba + SO)
    corpus_cnt: Counter[str] = Counter()
    for s in en_sents:
        for w in re.findall(r"[A-Za-z]{2,20}", s):
            corpus_cnt[w.lower()] += 1

    # 웹 빈도 중 (사전 등재 OR 코퍼스 3회+ 출현) 교집합만 채택 -> 쓰레기 문자열 0%
    merged: Counter[str] = Counter()
    web_path = ROOT / "ml/data/en_web_count_1w.txt"
    if web_path.exists():
        for line in web_path.open(encoding="utf-8", errors="ignore"):
            parts = line.split("\t")
            if len(parts) != 2:
                continue
            w = parts[0].strip().lower()
            if not (2 <= len(w) <= 20 and w.isascii() and w.isalpha()):
                continue
            try:
                cnt = int(parts[1])
            except ValueError:
                continue
            if cnt < 50000:
                continue
            if w in dict_words or corpus_cnt[w] >= 3:
                # 웹 빈도를 완만하게 압축(log-damp)해 코퍼스 빈도와 균형
                merged[w] += int(math.sqrt(cnt))

    # 실제 코퍼스(tatoeba + SO) 출현 단어 가산
    for w, c in corpus_cnt.items():
        if c >= 2 and (w in dict_words or c >= 5):
            merged[w] += c * 40

    # 기존 base_en_logp 단어도 최소 빈도 유지
    for w in base_en_logp:
        if w not in merged:
            merged[w] = 10

    top = merged.most_common(max_words)
    total = sum(c for _, c in top) + len(top)
    out = {w: math.log((c + 1.0) / total) for w, c in top}
    for dt in DEV_TERMS:
        prev = out.get(dt)
        if prev is None or prev < -9.5:
            out[dt] = -9.5
    return out


def eval_bench(model_path: Path) -> tuple[dict[str, tuple[int, int]], tuple[int, int]]:
    daemon = ROOT / "target/release/orot-daemon"
    tracks = [
        ("T1", "track1_switch.tsv"),
        ("T2", "track2_mixed.tsv"),
        ("T3", "track3_typo.tsv"),
        ("T4", "track4_computer.tsv"),
        ("T5", "track5_guard.tsv"),
    ]
    res: dict[str, tuple[int, int]] = {}
    syll_ok = syll_n = 0
    for tname, fn in tracks:
        cases = run_bench.load_track(run_bench.BENCH_DIR / fn)
        lines = []
        meta = []
        for idx, (m, seq, _, _) in enumerate(cases, 1):
            has_m = (m == "EN")
            if has_m:
                lines.append(f"M\t{idx}\t1")
                lines.append(f"K\t{idx}\t0\t97\t0")
                lines.append(f"K\t{idx}\t1\t32\t0")
            for ch in seq:
                if ch == " ":
                    lines.append(f"K\t{idx}\t1\t32\t0")
                elif ch.isalpha():
                    lines.append(f"K\t{idx}\t0\t{ord(ch.lower())}\t{1 if ch.isupper() else 0}")
                else:
                    lines.append(f"K\t{idx}\t7\t{ord(ch)}\t0")
            meta.append((idx, seq, has_m))
        p = subprocess.run(
            [str(daemon), str(model_path)],
            input="\n".join(lines) + "\n",
            text=True,
            capture_output=True,
            check=True,
        )
        r_lines = [x for x in p.stdout.splitlines() if x.startswith("R\t")]
        pos = 0
        ok = 0
        for (_, _, exp, cat), (_, seq, has_m) in zip(cases, meta):
            if has_m:
                pos += 3
            out = []
            for ch in seq:
                parts = r_lines[pos].split("\t")
                pos += 1
                if parts[2]:
                    out.append(parts[2])
                if parts[5] != "1":
                    out.append(ch)
            pred = "".join(out)
            if pred == exp:
                ok += 1
                if cat == "pure3_syll":
                    syll_ok += 1
            if cat == "pure3_syll":
                syll_n += 1
        res[tname] = (ok, len(cases))
    return res, (syll_ok, syll_n)


def eval_holdout_fp(model_path: Path, toks: list[tuple[str, str]]) -> int:
    daemon = ROOT / "target/release/orot-daemon"
    lines = []
    for idx, (_, k) in enumerate(toks, 1):
        for ch in k:
            lines.append(f"K\t{idx}\t0\t{ord(ch.lower())}\t{1 if ch.isupper() else 0}")
        lines.append(f"K\t{idx}\t1\t32\t0")
    p = subprocess.run(
        [str(daemon), str(model_path)],
        input="\n".join(lines) + "\n",
        text=True,
        capture_output=True,
        check=True,
    )
    r_lines = [x for x in p.stdout.splitlines() if x.startswith("R\t")]
    pos = 0
    fp = 0
    for w, k in toks:
        out = []
        for _ in range(len(k) + 1):
            parts = r_lines[pos].split("\t")
            pos += 1
            if parts[2]:
                out.append(parts[2])
        if "".join(out).strip() != w:
            fp += 1
    return fp


def write_orot(out_path: Path, eng: ProtoV6Pure3, lms: dict, full_json: dict, en_word_logp: dict, min_cnt: int) -> tuple[float, int, int]:
    with out_path.open("w", encoding="utf-8", newline="\n") as f:
        f.write("[META]\n")
        f.write("format\torot/2\n")
        f.write("name\torot\n")
        f.write(f"version\tv6.4-p{min_cnt}\n")
        f.write("tau_switch\t0.70\n")
        f.write(f"tau_typo\t{eng.tau_typo:.3f}\n")
        f.write("beta\t-2.50\n")
        f.write("mode_bias\t0.25\n")

        f.write("[WEIGHTS_S2]\n")
        for name, val in zip(FEATS, eng.w):
            f.write(f"{name}\t{val:.6f}\n")

        n_ko5 = write_key5_section(f, "KO_KEY5", lms["KO"], min_cnt)
        n_en5 = write_key5_section(f, "EN_KEY5", lms["EN"], min_cnt)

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
        for w, lp in en_word_logp.items():
            f.write(f"{w}\t{lp:.5f}\n")
        f.write("[KO_SUFFIX]\n")
        for suf in full_json.get("ko_suffixes", []):
            f.write(f"{suf}\n")
        f.write("[CHOSEONG]\n")
        raw_slang = full_json.get("choseong_slang", [])
        if isinstance(raw_slang, dict):
            for _, v in raw_slang.items():
                f.write(f"{v}\n")
        else:
            for s in raw_slang:
                f.write(f"{s}\n")
    return out_path.stat().st_size / (1024 * 1024), n_ko5, n_en5


def main() -> None:
    t0 = time.time()
    rng = random.Random(0)
    ko_raw = sp.load_ko(10**9, rng)
    en_raw = sp.load_en(10**9, rng)
    ko_holdout = ko_raw[:1000]
    ko_all = ko_raw[1500:]
    en_all = en_raw[1500:]

    # 35만 문장으로 확대 (기존 12만 대비 ~3x)
    n_ko = min(350000, len(ko_all) - 25000)
    n_en = min(350000, len(en_all))
    ko_train = ko_all[:n_ko]
    en_train = en_all[:n_en]
    ko_norm_train = ko_all[n_ko : n_ko + 20000]
    ko_norm_dev = ko_all[n_ko + 20000 : n_ko + 22500]
    print(f"[코퍼스 확대] KO={len(ko_train):,}, EN={len(en_train):,} ({time.time()-t0:.1f}s)")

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
    print(f"[KEY5 학습 완료] ({time.time()-t0:.1f}s)")

    full_json = json.loads((ROOT / "ml/models/orot_v2_deploy.json").read_text(encoding="utf-8"))
    en_word_logp = build_refined_en_vocab(full_json["en_word_logp"], en_train, max_words=75000)
    print(f"[EN_WORD 정제 완료] {len(en_word_logp):,} 단어 ({time.time()-t0:.1f}s)")

    # KO_WORD 위험 삭제 없이 안전한 합성 pure3_syll 학습
    synth_pairs = generate_synthetic_pure3_syll(ko_train[:150000], full_json["ko_word_logp"], max_trans=1200, max_shift=800)
    eng = ProtoV6Pure3(lms, full_json)
    eng.train_and_fit_proto(
        ROOT / "ml/data/splits/train.jsonl",
        ROOT / "ml/data/splits/dev.jsonl",
        ko_norm_train,
        ko_norm_dev,
        synth_pairs,
    )

    # Holdout 3,000단어 준비
    holdout_toks = []
    for s in ko_holdout:
        for w in s.split():
            if re.match(r"^[가-힣]{2,8}$", w):
                k = text_to_keys(w)
                if k and k.isascii() and k.isalpha():
                    holdout_toks.append((w, k))
    holdout_toks = holdout_toks[:3000]

    print("\n=== 프루닝 스윕 (350k 코퍼스 + 정제 EN_WORD + 합성 pure3_syll) ===")
    print(f"{'모델':14s} {'크기':>7s} {'KO5/EN5':>15s} {'T1':>6s} {'T2':>6s} {'T3(syll)':>13s} {'T4':>6s} {'T5':>6s} {'종합':>7s} {'FP(3k)':>8s}")
    for min_cnt in (3, 5, 8, 12):
        out_p = ROOT / f"models/proto_c{min_cnt}.orot"
        sz, nk, ne = write_orot(out_p, eng, lms, full_json, en_word_logp, min_cnt)
        res, (sok, sn) = eval_bench(out_p)
        fp = eval_holdout_fp(out_p, holdout_toks)
        tok = sum(v[0] for v in res.values())
        tn = sum(v[1] for v in res.values())
        print(
            f"proto_c{min_cnt:<7d} {sz:6.2f}M {nk//1000:4d}k/{ne//1000:<4d}k     "
            f"{res['T1'][0]/res['T1'][1]*100:5.1f}% {res['T2'][0]/res['T2'][1]*100:5.1f}% "
            f"{res['T3'][0]/res['T3'][1]*100:5.1f}%({sok/sn*100:4.1f}%) "
            f"{res['T4'][0]/res['T4'][1]*100:5.1f}% {res['T5'][0]/res['T5'][1]*100:5.1f}% "
            f"{tok/tn*100:6.2f}% {fp:2d}/3000"
        )


if __name__ == "__main__":
    main()
